//! Request state and cancellation belong to the document, not JS properties.
use super::super::{FetchJob, FetchRequest, Mode};
use super::*;

// A fresh task id on each send prevents a late reply from an aborted
// operation changing the state of a reopened XMLHttpRequest.
pub(super) struct Xhr {
    request: FetchRequest,
    asynchronous: bool,
    pending: Option<u32>,
    result: Option<u32>,
}

impl Dom {
    fn reset_xhr(&mut self, id: u32, state: f64) {
        self.node_mut(id).values.extend([
            ("readyState".into(), Number(state)),
            ("status".into(), Number(0.)),
            ("responseText".into(), Text(String::new())),
            ("response".into(), Text(String::new())),
        ]);
    }

    fn cancel_xhr(&mut self, id: u32) -> bool {
        let Some(xhr) = self.xhr.remove(&id) else {
            return false;
        };
        if xhr.pending.is_none() {
            return false;
        }
        self.xhr_steps.retain(|(owner, _, _)| *owner != id);
        self.abort_signal(
            xhr.request.signal,
            Text("AbortError: operation aborted".into()),
        );
        true
    }

    pub(super) fn xhr_result(&mut self, task: u32, failed: bool, value: Js) {
        let id = self.node(task).parent;
        let Some(xhr) = self.xhr.get_mut(&id).filter(|x| x.pending == Some(task)) else {
            return;
        };
        if let Host(response) = value {
            if !failed {
                xhr.result = Some(response);
                self.xhr_steps
                    .extend((2..=4).map(|state| (id, task, state)));
                return;
            }
        }
        self.xhr_steps.push_back((id, task, 4));
    }

    // Expose each state to the page before advancing again. Async events run
    // on a later document turn. Explicit synchronous send drains inline.
    pub fn advance_xhr(&mut self, immediate: bool) {
        while let Some(index) = self.xhr_steps.iter().position(|(id, _, _)| {
            self.xhr
                .get(id)
                .is_some_and(|x| x.asynchronous != immediate)
        }) {
            let (id, task, state) = self.xhr_steps.remove(index).unwrap();
            let xhr = self.xhr.get_mut(&id).unwrap();
            if xhr.pending != Some(task) {
                continue;
            }
            let response = xhr.result;
            if state == 4 {
                xhr.pending = None
            }
            if let Some(key) = response {
                if state == 2 {
                    let status = self.node(key).values["status"].clone();
                    self.node_mut(id).values.insert("status".into(), status);
                }
                if state == 4 {
                    let text = Text(self.response_text(key));
                    self.node_mut(id).values.extend([
                        ("response".into(), text.clone()),
                        ("responseText".into(), text),
                    ]);
                }
            }
            self.node_mut(id)
                .values
                .insert("readyState".into(), Number(state as f64));
            let mut events = vec!["readystatechange"];
            if state == 4 {
                events.push(if response.is_some() { "load" } else { "error" });
                events.push("loadend");
            }
            for event in events {
                if immediate {
                    self.immediate_event(id, event)
                } else {
                    self.event(id, event, false)
                }
            }
            if immediate && !self.urgent.is_empty() || !immediate && !self.jobs.is_empty() {
                break;
            }
        }
    }

    pub(super) fn xhr_operation(&mut self, id: u32, name: &str, args: &[Js]) -> Result<Js> {
        if name == "XMLHttpRequest" {
            let id = self.create("#xhr", "")?;
            self.reset_xhr(id, 0.);
            return Ok(Host(id));
        }
        if self.node(id).tag != "#xhr" {
            return Err("TypeError: expected XMLHttpRequest".into());
        }
        match name {
            "xhrOpen" => {
                let mut request = self.request_spec(&[Text(arg(args, 1)?), Text(arg(args, 0)?)])?;
                request.signal = self.new_signal()?;
                self.cancel_xhr(id);
                self.xhr.insert(
                    id,
                    Xhr {
                        request,
                        asynchronous: args.get(2).is_none_or(|a| *a == Undefined || a.truth()),
                        pending: None,
                        result: None,
                    },
                );
                self.reset_xhr(id, 1.);
                self.immediate_event(id, "readystatechange");
            }
            "xhrAbort" => {
                let sent = self.cancel_xhr(id);
                self.reset_xhr(id, 0.);
                if sent {
                    self.immediate_event(id, "abort");
                    self.immediate_event(id, "loadend");
                }
            }
            "xhrResponseHeader" => {
                let Some(response) = self.xhr.get(&id).and_then(|x| x.result) else {
                    return Ok(Null);
                };
                let Host(headers) = self.node(response).values["headers"] else {
                    return Ok(Null);
                };
                return Ok(self
                    .attr(headers, &arg(args, 0)?.to_ascii_lowercase())
                    .map_or(Null, |s| Text(s.into())));
            }
            "xhrHeader" | "xhrSend" => {
                let xhr = self
                    .xhr
                    .get_mut(&id)
                    .filter(|x| x.pending.is_none() && x.result.is_none())
                    .ok_or("TypeError: expected open request")?;
                if name == "xhrHeader" {
                    if xhr.request.fields.len() >= 64 {
                        return Err("header limit".into());
                    }
                    xhr.request.fields.push((arg(args, 0)?, arg(args, 1)?));
                    return Ok(Undefined);
                }
                let req = xhr.request.clone();
                let asynchronous = xhr.asynchronous;
                let body = if req.method == "POST" {
                    args.first().cloned().unwrap_or(Undefined)
                } else {
                    Undefined
                };
                let req = self.request_spec(&[
                    Text(req.path),
                    Text(req.method),
                    body,
                    Host(req.signal),
                    Undefined,
                    Undefined,
                    Text(serde_json::to_string(&req.fields).map_err(|e| e.to_string())?),
                ])?;
                let task = self.create("#xhrTask", "")?;
                self.node_mut(task).parent = id;
                self.xhr.get_mut(&id).unwrap().pending = Some(task);
                if asynchronous {
                    if self.receive_request(req, task).is_err() {
                        self.xhr_result(task, true, Undefined)
                    }
                } else {
                    let url = Url::parse(&req.path).map_err(|e| e.to_string())?;
                    if url.origin() != self.url.origin()
                        || NET.with_borrow(|n| n.as_ref().is_none_or(|net| net.static_only))
                    {
                        self.xhr.remove(&id);
                        return Err("NetworkError: request denied".into());
                    }
                    let result = super::super::transfer(
                        &req.path,
                        &req.method,
                        &req.body,
                        super::super::Resource::Fetch,
                        req.mode,
                        &req.fields,
                    )
                    .and_then(|(status, bytes, headers)| self.response(status, bytes, headers));
                    match result {
                        Ok(v) => self.xhr_result(task, false, v),
                        Err(_) => {
                            self.xhr.remove(&id);
                            return Err("NetworkError: request failed".into());
                        }
                    }
                }
            }
            _ => return Err("unknown request operation".into()),
        }
        Ok(Undefined)
    }

    pub(super) fn receive_fetches(&mut self) {
        while let Some(index) = self
            .requests
            .iter()
            .position(|(_, job)| job.thread.is_finished())
        {
            let (id, job) = self.requests.swap_remove(index);
            let result = (|| -> Result<Js> {
                let (response, mut logs) =
                    job.thread.join().map_err(|_| "network worker failed")?;
                self.logs.append(&mut logs);
                let (status, bytes, headers) = response?;
                if self.node(id).tag == "#moduleTask" {
                    if status != 200 {
                        return Err(format!("module HTTP {status}"));
                    }
                    let mime = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                        .map(|(_, v)| {
                            v.split(';')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_ascii_lowercase()
                        })
                        .unwrap_or_default();
                    if !matches!(
                        mime.as_str(),
                        "text/javascript"
                            | "application/javascript"
                            | "text/ecmascript"
                            | "application/ecmascript"
                            | "application/x-javascript"
                    ) {
                        return Err("invalid module MIME type".into());
                    }
                    return String::from_utf8(bytes)
                        .map(Text)
                        .map_err(|_| "invalid module UTF-8".into());
                }
                let answer = self.response(status, bytes, headers)?;
                if let Host(node) = answer {
                    let url = self.node(id).data.clone();
                    self.node_mut(node).values.insert("url".into(), Text(url));
                }
                Ok(answer)
            })();
            if job.callback != 0 {
                let _ = self.resolve(id, result);
            }
        }
        self.start_fetches();
    }
    fn start_fetches(&mut self) {
        let width = super::super::parallelism().clamp(2, 4);
        while self.requests.len() < width {
            // Leave overflow in the document queue until the next event-loop turn.
            if NET.with_borrow(|n| n.as_ref().is_none_or(|net| net.left == 0)) {
                break;
            }
            let Some((id, req)) = self.waiting_fetch.pop_front() else {
                break;
            };
            match FetchJob::spawn(id, req) {
                Ok(job) => self.requests.push((id, job)),
                Err(e) => self
                    .settlements
                    .push_back((id, true, Text(format!("TypeError: {e}")))),
            }
        }
    }

    fn new_signal(&mut self) -> Result<u32> {
        let id = self.create("#signal", "")?;
        self.node_mut(id).values.extend([
            ("aborted".into(), Bool(false)),
            ("reason".into(), Undefined),
        ]);
        Ok(id)
    }
    pub(super) fn aborted(&self, signal: u32) -> Option<Js> {
        let values = &self.node(signal).values;
        (values.get("aborted") == Some(&Bool(true))).then(|| values["reason"].clone())
    }
    pub(super) fn abort_signal(&mut self, signal: u32, reason: Js) {
        let mut todo = vec![signal];
        while let Some(id) = todo.pop() {
            if self.aborted(id).is_some() {
                continue;
            }
            self.node_mut(id).values.extend([
                ("aborted".into(), Bool(true)),
                ("reason".into(), reason.clone()),
            ]);
            if let Some(children) = self.linked_signals.remove(&id) {
                todo.extend(children)
            }
            for (key, listener) in self.observers.remove(&id).unwrap_or_default() {
                if let Some(items) = self.events.get_mut(&key) {
                    items.retain(|(v, _)| v != &listener)
                }
            }
            self.waiting_fetch.retain(|(target, req)| {
                if req.signal != id {
                    return true;
                }
                self.settlements.push_back((*target, true, reason.clone()));
                false
            });
            for (_, job) in &mut self.requests {
                if job.signal == id && job.callback != 0 {
                    job.abort();
                    self.settlements
                        .push_back((job.callback, true, reason.clone()));
                    job.callback = 0
                }
            }
            self.immediate_event(id, "abort");
        }
    }
    pub(super) fn request_property(&self, id: u32, key: &str) -> Option<Js> {
        let req = self.request_data.get(&id)?;
        Some(match key {
            "url" => Text(req.path.clone()),
            "method" => Text(req.method.clone()),
            "body" => self.node(id).values.get("body").cloned().unwrap_or(Null),
            "bodyUsed" => self
                .node(id)
                .values
                .get("used")
                .cloned()
                .unwrap_or(Bool(false)),
            "mode" => Text(
                if req.mode == Mode::SameOrigin {
                    "same-origin"
                } else {
                    "cors"
                }
                .into(),
            ),
            "signal" => Host(req.signal),
            "headers" => self
                .node(id)
                .values
                .get("headers")
                .cloned()
                .unwrap_or(Undefined),
            _ => return None,
        })
    }
    fn request_spec(&mut self, args: &[Js]) -> Result<FetchRequest> {
        let mut req = if let Some(&Host(i)) = args.first() {
            if self.node(i).tag == "#request" {
                if self.node(i).values.get("used") == Some(&Bool(true)) {
                    return Err("TypeError: request used".into());
                }
                self.request_data.get(&i).ok_or("invalid request")?.clone()
            } else if self.node(i).tag == "#url" {
                FetchRequest::get(self.link(i).ok_or("invalid URL")?.to_string())
            } else {
                return Err("invalid resource".into());
            }
        } else {
            let url = self.url.join(&arg(args, 0)?).map_err(|e| e.to_string())?;
            if !url.username().is_empty() || url.password().is_some() {
                return Err("credentials in URL".into());
            }
            FetchRequest::get(url.to_string())
        };
        let option = |index: usize| args.get(index).filter(|v| !matches!(v, Undefined | Null));
        if let Some(method) = option(1) {
            req.method = method.text()?.to_ascii_uppercase()
        }
        if !matches!(req.method.as_str(), "GET" | "HEAD" | "POST") {
            return Err("unsupported HTTP method".into());
        }
        if let Some(mode) = option(4) {
            req.mode = match mode.text()?.as_str() {
                "same-origin" => Mode::SameOrigin,
                "cors" => Mode::Anonymous,
                _ => return Err("unsupported request mode".into()),
            };
        }
        if let Some(credentials) = option(5) {
            match credentials.text()?.as_str() {
                "include" if req.mode != Mode::SameOrigin => req.mode = Mode::Include,
                "include" | "same-origin" => {}
                _ => return Err("unsupported credentials mode".into()),
            }
        }
        if let Some(value) = option(3) {
            let Host(signal) = value else {
                return Err("invalid signal".into());
            };
            if *signal >= STYLE || self.node(*signal).tag != "#signal" {
                return Err("invalid signal".into());
            }
            req.signal = *signal;
        }
        if let Some(Text(fields)) = option(6) {
            let list: Vec<(String, String)> =
                serde_json::from_str(fields).map_err(|e| e.to_string())?;
            if !list.is_empty() {
                req.fields = list
            }
        }
        if let Some(body) = option(2) {
            if req.method != "POST" {
                return Err("GET and HEAD cannot have a body".into());
            }
            req.body = if let Host(key) = body {
                let bytes = self.bytes(*key).ok_or("invalid request body")?;
                if self.node(*key).tag == "#blob"
                    && !self.node(*key).data.is_empty()
                    && !req
                        .fields
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                {
                    req.fields
                        .push(("content-type".into(), self.node(*key).data.clone()))
                }
                if bytes.len() > 65536 {
                    return Err("request size limit".into());
                }
                bytes.to_vec()
            } else {
                if !req
                    .fields
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                {
                    req.fields
                        .push(("content-type".into(), "text/plain;charset=UTF-8".into()))
                }
                body.text()?.into_bytes()
            };
        }
        if req.fields.len() > 64
            || req
                .fields
                .iter()
                .any(|(k, v)| k.len() > 128 || v.len() > 4096)
            || req.body.len() > 65536
            || req.path.len() > 2 * 1024 * 1024
        {
            return Err("request limit".into());
        }
        Ok(req)
    }
    fn store_request(&mut self, mut req: FetchRequest) -> Result<Js> {
        if self.request_data.len() >= 256 {
            return Err("Request quota".into());
        }
        let id = self.create("#request", "")?;
        let headers = self.create("#headers", "")?;
        for (k, v) in &req.fields {
            self.node_mut(headers)
                .attrs
                .insert(k.to_lowercase(), json!(v));
        }
        self.node_mut(id)
            .values
            .insert("headers".into(), Host(headers));
        if !req.body.is_empty() {
            let stream = self.create("#body", "")?;
            self.node_mut(stream).parent = id;
            self.node_mut(stream)
                .values
                .insert("locked".into(), Bool(false));
            self.node_mut(id).values.insert("body".into(), Host(stream));
            self.store_bytes(id, req.body.clone())?;
        }
        if req.signal == 0 {
            req.signal = self.new_signal()?
        }
        self.request_data.insert(id, req);
        Ok(Host(id))
    }
    pub(super) fn load_module(&mut self, url: String) -> Result<Js> {
        let target = super::super::modules::resolve(&self.url, &url)?;
        let mut req = FetchRequest::get(target.to_string());
        req.module = true;
        req.mode = Mode::SameOrigin;
        let token = self.create("#moduleTask", "")?;
        self.receive_request(req, token)?;
        Ok(Host(token))
    }
    fn receive_request(&mut self, req: FetchRequest, promise: u32) -> Result<()> {
        if req.signal != 0 {
            if let Some(reason) = self.aborted(req.signal) {
                self.settlements.push_back((promise, true, reason));
                return Ok(());
            }
        }
        if req.path.starts_with("data:") {
            if !matches!(req.method.as_str(), "GET" | "HEAD") {
                return Err("data URL method".into());
            }
            let data = data_url::DataUrl::process(&req.path).map_err(|_| "invalid data URL")?;
            let ty = data.mime_type().to_string();
            let (mut bytes, _) = data
                .decode_to_vec()
                .map_err(|_| "invalid data URL payload")?;
            if bytes.len() > 1024 * 1024 {
                return Err("data URL limit".into());
            }
            if req.method == "HEAD" {
                bytes.clear()
            }
            let response = self.response(200, bytes, vec![("content-type".into(), ty)])?;
            return self.resolve(promise, Ok(response));
        }
        let url = Url::parse(&req.path).map_err(|_| "invalid request URL")?;
        if !matches!(url.scheme(), "http" | "https")
            || (self.url.origin() != url.origin() && !req.mode.permits_request(&self.url, &url))
        {
            return Err("fetch origin denied".into());
        }
        if self.waiting_fetch.len() >= 64 {
            return Err("fetch queue limit".into());
        }
        self.node_mut(promise).data = req.path.clone();
        self.waiting_fetch.push_back((promise, req));
        self.start_fetches();
        Ok(())
    }
    pub(super) fn request_operation(&mut self, id: u32, op: &str, args: &[Js]) -> Result<Js> {
        match op {
            "AbortController" => {
                let signal = self.new_signal()?;
                let controller = self.create("#controller", "")?;
                self.node_mut(controller)
                    .values
                    .insert("signal".into(), Host(signal));
                Ok(Host(controller))
            }
            "signalAny" => {
                let target = self.new_signal()?;
                for value in args {
                    let Host(source) = value else {
                        return Err("expected signal".into());
                    };
                    if *source >= STYLE || self.node(*source).tag != "#signal" {
                        return Err("expected signal".into());
                    }
                    if let Some(reason) = self.aborted(*source) {
                        self.abort_signal(target, reason);
                        break;
                    }
                    let observers = self.linked_signals.entry(*source).or_default();
                    if observers.len() >= 256 {
                        return Err("signal limit".into());
                    }
                    if !observers.contains(&target) {
                        observers.push(target)
                    }
                }
                Ok(Host(target))
            }
            "signalTimeout" => {
                let delay = arg(args, 0)?
                    .parse::<u32>()
                    .map_err(|_| "invalid timeout")?;
                if self.abort_timers.len() >= 256 {
                    return Err("signal timer limit".into());
                }
                let signal = self.new_signal()?;
                self.abort_timers
                    .push((Instant::now() + Duration::from_millis(delay as u64), signal));
                Ok(Host(signal))
            }
            "signalAbort" | "abort" => {
                let target = if op == "abort" {
                    let Some(&Host(key)) = self.node(id).values.get("signal") else {
                        return Err("expected AbortController".into());
                    };
                    key
                } else {
                    self.new_signal()?
                };
                let reason = args
                    .first()
                    .filter(|v| **v != Undefined)
                    .cloned()
                    .unwrap_or(Text("AbortError: operation aborted".into()));
                self.abort_signal(target, reason);
                Ok(if op == "abort" {
                    Undefined
                } else {
                    Host(target)
                })
            }
            "Request" => {
                let req = self.request_spec(args)?;
                self.store_request(req)
            }
            "requestClone" => {
                if self.node(id).values.get("used") == Some(&Bool(true)) {
                    return Err("TypeError: request used".into());
                }
                let req = self.request_data.get(&id).ok_or("not a Request")?.clone();
                self.store_request(req)
            }
            "fetch" => {
                let promise = self.create("#promise", "")?;
                let result = self.request_spec(args).and_then(|req| {
                    if let Some(&Host(input)) = args.first() {
                        if self.request_data.contains_key(&input) && !req.body.is_empty() {
                            self.node_mut(input)
                                .values
                                .insert("used".into(), Bool(true));
                        }
                    }
                    self.receive_request(req, promise)
                });
                if let Err(e) = result {
                    self.resolve(promise, Err(e))?
                }
                Ok(Host(promise))
            }
            _ => Err("invalid request operation".into()),
        }
    }
}
impl Drop for Dom {
    fn drop(&mut self) {
        for (_, job) in &self.requests {
            job.abort()
        }
    }
}
