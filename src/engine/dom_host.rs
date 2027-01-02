use super::*;

fn global(name: &str) -> Option<Js> {
    Some(match name {
        "this" | "window" | "globalThis" | "self" => Host(WINDOW),
        "NodeFilter" => Host(NODE_FILTER),
        "document" => Host(DOCUMENT),
        "console" => Host(CONSOLE),
        "location" => Host(LOCATION),
        "navigator" => Host(NAVIGATOR),
        "getComputedStyle" => Builtin("web:getComputedStyle"),
        "matchMedia" => Builtin("web:matchMedia"),
        "performance" => Host(PERFORMANCE),
        "setTimeout" => Builtin("web:setTimeout"),
        "setInterval" => Builtin("web:setInterval"),
        "clearTimeout" | "clearInterval" => Builtin("web:clearTimeout"),
        "requestAnimationFrame" => Builtin("web:requestAnimationFrame"),
        "cancelAnimationFrame" => Builtin("web:clearTimeout"),
        "dispatchEvent" => Builtin("web:dispatchEvent"),
        "addEventListener" => Builtin("web:addEventListener"),
        "removeEventListener" => Builtin("web:removeEventListener"),
        "Image" => Builtin("new:Image"),
        "WebSocket" => Builtin("new:WebSocket"),
        "EventSource" => Builtin("new:EventSource"),
        "Event" => Builtin("new:Event"),
        "PromiseRejectionEvent" => Builtin("new:PromiseRejectionEvent"),
        "MediaSource" => Builtin("new:MediaSource"),
        "URL" => Builtin("new:URL"),
        "AbortController" => Builtin("new:AbortController"),
        "AbortSignal" => Builtin("new:AbortSignal"),
        "Request" => Builtin("new:Request"),
        "fetch" => Builtin("web:fetch"),
        "MessageChannel" => Builtin("new:MessageChannel"),
        "XMLHttpRequest" => Builtin("new:XMLHttpRequest"),
        "Response" => Builtin("new:Response"),
        "DataView" => Builtin("new:DataView"),
        "ArrayBuffer" => Builtin("new:ArrayBuffer"),
        "Int8Array" => Builtin("new:Int8Array"),
        "Int16Array" => Builtin("new:Int16Array"),
        "Int32Array" => Builtin("new:Int32Array"),
        "Uint8ClampedArray" => Builtin("new:Uint8ClampedArray"),
        "Uint16Array" => Builtin("new:Uint16Array"),
        "Uint32Array" => Builtin("new:Uint32Array"),
        "Float32Array" => Builtin("new:Float32Array"),
        "Float64Array" => Builtin("new:Float64Array"),
        "Uint8Array" => Builtin("new:Uint8Array"),
        "Blob" => Builtin("new:Blob"),
        "btoa" => Builtin("web:btoa"),
        "atob" => Builtin("web:atob"),
        "TextEncoder" => Builtin("new:TextEncoder"),
        "TextDecoder" => Builtin("new:TextDecoder"),
        "TextEncoderStream" => Builtin("new:TextEncoderStream"),
        "TextDecoderStream" => Builtin("new:TextDecoderStream"),
        "ReadableStream" => Builtin("new:ReadableStream"),
        _ => return None,
    })
}

// This is the current native thread, not the parser pool. The Linux
// stack grows down. Fall back to the portable frame cap if querying fails.
#[cfg(target_os = "linux")]
fn stack_bottom() -> Option<usize> {
    let mut attr = std::mem::MaybeUninit::uninit();
    let mut base = std::ptr::null_mut();
    let mut size = 0;
    // SAFETY: pthread_getattr_np initializes attr on success. getstack
    // returns the lower bound without dereferencing any stack contents.
    unsafe {
        if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
            return None;
        }
        let result = libc::pthread_attr_getstack(attr.as_ptr(), &mut base, &mut size);
        libc::pthread_attr_destroy(attr.as_mut_ptr());
        (result == 0 && !base.is_null()).then_some(base as usize)
    }
}
impl Host for Dom {
    #[cfg(target_os = "linux")]
    fn stack_headroom(&self) -> Option<usize> {
        thread_local! {static BASE:Option<usize>=stack_bottom();}
        let marker = 0u8;
        BASE.with(|bottom| bottom.map(|p| (&marker as *const u8 as usize).saturating_sub(p)))
    }
    fn window_handle(&self) -> Option<u32> {
        Some(WINDOW)
    }
    fn next_immediate(&mut self) -> Option<(Js, Js, Vec<Js>)> {
        if self.urgent.is_empty() {
            self.advance_xhr(true)
        }
        self.urgent
            .pop_front()
            .map(|job| (job.callback, job.receiver, job.args))
    }
    fn host_instance(&self, id: u32, kind: &str) -> bool {
        if id < STYLE && self.node(id).tag == "#bytes" {
            return kind == "ArrayBufferView"
                || kind.strip_prefix("new:") == Some(&self.node(id).data);
        }
        id < STYLE
            && matches!(
                (self.node(id).tag.as_str(), kind),
                ("#rejection", "new:PromiseRejectionEvent" | "new:Event")
                    | ("#event", "new:Event")
                    | ("img", "new:Image")
                    | ("#xhr", "new:XMLHttpRequest")
                    | ("#response", "new:Response")
                    | ("#dataview", "new:DataView" | "ArrayBufferView")
                    | ("#arraybuffer", "new:ArrayBuffer")
                    | ("#media", "new:MediaSource")
            )
    }
    fn report_error(&mut self, stage: &str, kind: &str, identifier: Option<&str>) {
        if self.trace_left == 0 {
            return;
        }
        self.trace_left -= 1;
        if let Some(name) = identifier {
            eprintln!("Glacier JS + {stage} {kind} {name} is not defined")
        } else {
            eprintln!("Glacier JS + {stage} {kind}")
        }
    }
    fn unhandled(&mut self, promise: Js, reason: Js, detail: &str) {
        if let Ok(event) = self.create("#rejection", detail) {
            self.node_mut(event).values.extend([
                ("reason".into(), reason),
                ("promise".into(), promise),
                ("cancelable".into(), Bool(true)),
            ]);
            self.emit(WINDOW, "unhandledrejection", false, event);
            self.rejections.push(event);
        }
    }

    fn is_promise(&self, id: u32) -> bool {
        id < STYLE && self.node(id).tag == "#promise"
    }
    fn settled(&mut self) -> Option<(u32, bool, Js)> {
        while let Some((id, failed, value)) = self.settlements.pop_front() {
            if self.node(id).tag != "#xhrTask" {
                return Some((id, failed, value));
            }
            self.xhr_result(id, failed, value);
        }
        None
    }
    fn global(&mut self, key: &str) -> Option<Js> {
        if matches!(
            key,
            "innerWidth" | "innerHeight" | "localStorage" | "sessionStorage"
        ) {
            return self.get(WINDOW, key).ok();
        }
        self.node(WINDOW)
            .values
            .get(key)
            .cloned()
            .or_else(|| global(key))
    }

    fn get(&mut self, id: u32, key: &str) -> Result<Js> {
        let i = id % STYLE;
        if id >= CLASS {
            return Ok(match key {
                "add" => Builtin("web:add"),
                "remove" => Builtin("web:discard"),
                "toggle" => Builtin("web:toggle"),
                "contains" => Builtin("web:contains"),
                "value" => Text(self.attr(i, "class").unwrap_or("").into()),
                _ => Undefined,
            });
        }
        if id >= DATA {
            return Ok(self
                .attr(i, &data_key(key))
                .map_or(Undefined, |s| Text(s.into())));
        }
        if id >= STYLE {
            return Ok(match key {
                "setProperty" => Builtin("web:setProperty"),
                "getPropertyValue" => Builtin("web:getPropertyValue"),
                "removeProperty" => Builtin("web:removeProperty"),
                "cssText" => Text(self.attr(i, "style").unwrap_or("").into()),
                _ => Text(self.style(i, &css_key(key))),
            });
        }
        let tag = self.node(i).tag.as_str();
        if tag == "#storage" {
            return Ok(match key {
                "length" => Number(self.node(i).attrs.len() as f64),
                "getItem" => Builtin("web:getItem"),
                "setItem" => Builtin("web:setItem"),
                "removeItem" => Builtin("web:removeItem"),
                "clear" => Builtin("web:storageClear"),
                "key" => Builtin("web:storageKey"),
                _ => self.attr(i, key).map_or(Undefined, |s| Text(s.to_owned())),
            });
        }
        if tag == "#match" {
            match key {
                "addListener" => return Ok(Builtin("web:mediaListen")),
                "removeListener" => return Ok(Builtin("web:mediaUnlisten")),
                _ => {}
            }
        }
        if tag == "#port" {
            match key {
                "postMessage" => return Ok(Builtin("web:portPost")),
                "close" => return Ok(Builtin("web:portClose")),
                "start" => return Ok(Builtin("web:portStart")),
                _ => {}
            }
        }
        if tag == "#xhr" {
            match key {
                "open" => return Ok(Builtin("web:xhrOpen")),
                "send" => return Ok(Builtin("web:xhrSend")),
                "abort" => return Ok(Builtin("web:xhrAbort")),
                "setRequestHeader" => return Ok(Builtin("web:xhrHeader")),
                "getResponseHeader" => return Ok(Builtin("web:xhrResponseHeader")),
                "UNSENT" => return Ok(Number(0.)),
                "OPENED" => return Ok(Number(1.)),
                "HEADERS_RECEIVED" => return Ok(Number(2.)),
                "LOADING" => return Ok(Number(3.)),
                "DONE" => return Ok(Number(4.)),
                _ => {}
            }
        }
        if tag == "#request" {
            if key == "clone" {
                return Ok(Builtin("web:requestClone"));
            }
            if let Some(value) = self.request_property(i, key) {
                return Ok(value);
            }
        }
        if tag == "#signal" && key == "throwIfAborted" {
            return Ok(Builtin("web:checkAbort"));
        }
        if tag == "#controller" && key == "abort" {
            return Ok(Builtin("web:abort"));
        }
        if tag == "#search" {
            return Ok(match key {
                "get" => Builtin("web:paramsGet"),
                "getAll" => Builtin("web:paramsAll"),
                "set" => Builtin("web:paramsSet"),
                "append" => Builtin("web:paramsAppend"),
                "delete" => Builtin("web:paramsDelete"),
                "has" => Builtin("web:paramsHas"),
                "toString" => Builtin("web:paramsString"),
                _ => Undefined,
            });
        }
        if matches!(tag, "#url" | "a" | "area") {
            if key == "searchParams" && tag == "#url" {
                if let Some(value) = self.node(i).values.get(key) {
                    return Ok(value.clone());
                }
                let list = self.create("#search", "")?;
                self.node_mut(list).parent = i;
                self.node_mut(i).values.insert(key.into(), Host(list));
                return Ok(Host(list));
            }
            if let Some(url) = self.link(i) {
                let field = match key {
                    "protocol" => format!("{}:", url.scheme()),
                    "origin" => url.origin().ascii_serialization(),
                    "hostname" => url.host_str().unwrap_or_default().into(),
                    "host" => url[url::Position::BeforeHost..url::Position::AfterPort].into(),
                    "port" => url.port().map(|n| n.to_string()).unwrap_or_default(),
                    "pathname" => url.path().into(),
                    "search" => url[url::Position::AfterPath..url::Position::AfterQuery].into(),
                    "hash" => url[url::Position::AfterQuery..].into(),
                    "href" => url.to_string(),
                    "toString" => return Ok(Builtin("web:urlString")),
                    _ => String::new(),
                };
                if matches!(
                    key,
                    "href"
                        | "origin"
                        | "host"
                        | "hostname"
                        | "pathname"
                        | "protocol"
                        | "port"
                        | "hash"
                        | "search"
                ) {
                    return Ok(Text(field));
                }
            }
        }
        if let Some(value) = self.binary_member(i, key) {
            return Ok(value);
        }
        if tag == "#bytes" {
            if let Ok(index) = key.parse::<usize>() {
                return Ok(self.element(i, index));
            }
        }
        if tag == "form" {
            let child = self.find(i, |n| {
                self.attr(n, "name") == Some(key)
                    && matches!(
                        self.node(n).tag.as_str(),
                        "input" | "textarea" | "select" | "button"
                    )
            });
            if child != 0 {
                return Ok(Host(child));
            }
        }
        if let Some(value) = self.media_property(i, key) {
            return Ok(value);
        }
        if let Some(v) = self.node(i).values.get(key) {
            return Ok(v.clone());
        }
        match i {
            WINDOW => {
                if matches!(key, "localStorage" | "sessionStorage") {
                    if !matches!(self.url.scheme(), "http" | "https") {
                        return Err("storage needs an origin".into());
                    }
                    let id = self.create("#storage", "")?;
                    self.node_mut(WINDOW).values.insert(key.into(), Host(id));
                    return Ok(Host(id));
                }
                return Ok(match key {
                    "innerWidth" => Number(NET.with_borrow(|n| n.as_ref().unwrap().media.1 as f64)),
                    "innerHeight" => Number(NET.with_borrow(|n| n.as_ref().unwrap().height as f64)),
                    _ => global(key).unwrap_or(Undefined),
                });
            }
            CONSOLE => {
                return Ok(match key {
                    "log" | "debug" | "info" | "warn" | "error" => Builtin("web:log"),
                    _ => Undefined,
                })
            }
            NODE_FILTER => {
                return Ok(match key {
                    "SHOW_ALL" => Number(u32::MAX as f64),
                    "SHOW_ELEMENT" => Number(1.),
                    "SHOW_ATTRIBUTE" => Number(2.),
                    "SHOW_TEXT" => Number(4.),
                    "SHOW_COMMENT" => Number(128.),
                    "SHOW_DOCUMENT" => Number(256.),
                    "SHOW_DOCUMENT_FRAGMENT" => Number(1024.),
                    "FILTER_ACCEPT" => Number(1.),
                    "FILTER_REJECT" => Number(2.),
                    "FILTER_SKIP" => Number(3.),
                    _ => Undefined,
                })
            }
            PERFORMANCE => {
                return Ok(if key == "now" {
                    Builtin("web:now")
                } else {
                    Undefined
                })
            }
            NAVIGATOR => {
                return Ok(match key {
                    "languages" => Builtin("web:languageList"),
                    "language" => Text("ru-RU".into()),
                    "onLine" => Bool(self.online),
                    "hardwareConcurrency" => Number(super::super::parallelism() as f64),
                    _ => Undefined,
                })
            }
            LOCATION => {
                return Ok(match key {
                    "origin" => Text(self.url.origin().ascii_serialization()),
                    "href" => Text(self.url.to_string()),
                    "protocol" => Text(format!("{}:", self.url.scheme())),
                    "host" => {
                        Text(self.url[url::Position::BeforeHost..url::Position::AfterPort].into())
                    }
                    "hostname" => Text(self.url.host_str().unwrap_or("").into()),
                    "port" => Text(self.url.port().map(|p| p.to_string()).unwrap_or_default()),
                    "search" => {
                        Text(self.url[url::Position::AfterPath..url::Position::AfterQuery].into())
                    }
                    "hash" => Text(self.url[url::Position::AfterQuery..].into()),
                    "pathname" => Text(self.url.path().into()),
                    _ => Undefined,
                })
            }
            DOCUMENT => match key {
                "documentElement" => return Ok(js_node(self.tag("html"))),
                "head" | "body" => return Ok(js_node(self.tag(key))),
                "title" => return Ok(Text(self.text(self.tag("title"))?)),
                "URL" | "baseURI" => return Ok(Text(self.url.to_string())),
                "location" => return Ok(Host(LOCATION)),
                "defaultView" => return Ok(Host(WINDOW)),
                "scripts" | "images" | "forms" | "links" => {
                    let mut nodes = Vec::new();
                    self.find(DOCUMENT, |id| {
                        let tag = self.node(id).tag.as_str();
                        if match key {
                            "scripts" => tag == "script",
                            "images" => tag == "img",
                            "forms" => tag == "form",
                            _ => matches!(tag, "a" | "area") && self.attr(id, "href").is_some(),
                        } {
                            nodes.push(id);
                        }
                        false
                    });
                    return self.collection(nodes);
                }
                "currentScript" => return Ok(self.current.clone()),
                "readyState" => return Ok(Text(self.ready.into())),
                "cookie" => {
                    return Ok(Text(NET.with_borrow_mut(|n| {
                        let n = n.as_mut().unwrap();
                        crate::profile::document(&n.base, &mut n.http, None)
                    })))
                }
                "getElementById" => return Ok(Builtin("web:getElementById")),
                "createElementNS" => return Ok(Builtin("web:createElementNS")),
                "createEvent" => return Ok(Builtin("web:createEvent")),
                "createTreeWalker" => return Ok(Builtin("web:createTreeWalker")),
                "createElement" => return Ok(Builtin("web:createElement")),
                "createTextNode" => return Ok(Builtin("web:createTextNode")),
                _ => {}
            },
            _ => {}
        }
        let node = self.node(i);
        Ok(match key {
            "nextNode" if node.tag == "#walker" => Builtin("web:nextNode"),
            "nodeType" => Number(match node.tag.as_str() {
                "#document" => 9.,
                "#text" => 3.,
                "#comment" => 8.,
                _ => 1.,
            }),
            "namespaceURI" if !node.tag.starts_with('#') => {
                Text("http://www.w3.org/1999/xhtml".into())
            }
            "tag" | "localName" if !node.tag.starts_with('#') => Text(node.tag.clone()),
            "tagName" | "nodeName" => Text(node.tag.to_ascii_uppercase()),
            "getBoundingClientRect" => Builtin("web:getBoundingClientRect"),
            "clientWidth" | "offsetWidth" | "clientHeight" | "offsetHeight" => {
                let (_, r) = self.computed(i)?;
                Number(r[if key.ends_with("Width") { 2 } else { 3 }].round() as f64)
            }
            "getPropertyValue" if node.tag == "#computed" => Builtin("web:readRule"),
            "text" if matches!(node.tag.as_str(), "script" | "option" | "a" | "title") => {
                Text(self.text(i)?)
            }
            "innerText" => Text(self.rendered_text(i)?),
            "textContent" => Text(self.text(i)?),
            "ownerDocument" => {
                if i == DOCUMENT {
                    Null
                } else {
                    Host(DOCUMENT)
                }
            }
            "parentNode" | "parentElement" => js_node(node.parent),
            "nextSibling" | "previousSibling" | "nextElementSibling" | "previousElementSibling" => {
                let siblings = &self.node(node.parent).children;
                let Some(pos) = siblings.iter().position(|&n| n == i) else {
                    return Ok(Null);
                };
                let valid =
                    |&&n: &&u32| !key.contains("Element") || !self.node(n).tag.starts_with('#');
                let entry = if key.starts_with("next") {
                    siblings[pos + 1..].iter().find(valid)
                } else {
                    siblings[..pos].iter().rev().find(valid)
                };
                js_node(entry.copied().unwrap_or(0))
            }
            "firstChild" => js_node(node.children.first().copied().unwrap_or(0)),
            "lastChild" => js_node(node.children.last().copied().unwrap_or(0)),
            "firstElementChild" => js_node(
                node.children
                    .iter()
                    .copied()
                    .find(|&n| !self.node(n).tag.starts_with('#'))
                    .unwrap_or(0),
            ),
            "childElementCount" => Number(
                node.children
                    .iter()
                    .filter(|&&n| !self.node(n).tag.starts_with('#'))
                    .count() as f64,
            ),
            "dataset" => Host(DATA + i),
            "style" => Host(STYLE + i),
            "classList" => Host(CLASS + i),
            "className" => Text(self.attr(i, "class").unwrap_or("").into()),
            "id" | "value" | "name" | "title" | "type" => {
                Text(self.attr(i, key).unwrap_or("").into())
            }
            "width" | "height" if node.tag == "img" => Number(
                self.attr(i, key)
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or_default() as f64,
            ),
            "href" | "src" | "action" => Text(
                self.attr(i, key)
                    .and_then(|s| self.url.join(s).ok())
                    .map(String::from)
                    .unwrap_or_default(),
            ),
            "hidden" | "disabled" | "checked" => Bool(node.attrs.contains_key(key)),
            "querySelectorAll" => Builtin("web:querySelectorAll"),
            "children" | "childNodes" => {
                let vec = node
                    .children
                    .iter()
                    .filter(|&&id| key == "childNodes" || !self.node(id).tag.starts_with("#"))
                    .copied()
                    .collect();
                return self.collection(vec);
            }
            "querySelector" => Builtin("web:querySelector"),
            "matches" => Builtin("web:matches"),
            "closest" => Builtin("web:closest"),
            "getAttribute" => Builtin("web:getAttribute"),
            "hasAttribute" => Builtin("web:hasAttribute"),
            "setAttribute" => Builtin("web:setAttribute"),
            "removeAttribute" => Builtin("web:removeAttribute"),
            "insertBefore" => Builtin("web:insertBefore"),
            "appendChild" => Builtin("web:appendChild"),
            "removeChild" => Builtin("web:removeChild"),
            "remove" => Builtin("web:remove"),
            "append" => Builtin("web:append"),
            "replaceChildren" => Builtin("web:replaceChildren"),
            "addEventListener" => Builtin("web:addEventListener"),
            "removeEventListener" => Builtin("web:removeEventListener"),
            "item" if node.tag == "#list" => Builtin("web:item"),
            "dispatchEvent" => Builtin("web:dispatchEvent"),
            "send" if node.tag == "#socket" => Builtin("web:send"),
            "close" if matches!(node.tag.as_str(), "#socket" | "#stream") => Builtin("web:close"),
            "click" => Builtin("web:click"),
            "initEvent" if node.tag == "#event" => Builtin("web:initEvent"),
            "initCustomEvent" if node.tag == "#event" => Builtin("web:initCustomEvent"),
            "preventDefault" if matches!(node.tag.as_str(), "#event" | "#rejection") => {
                Builtin("web:preventDefault")
            }
            "get" if node.tag == "#headers" => Builtin("web:headerGet"),
            "clone" if node.tag == "#response" => Builtin("web:responseClone"),
            "getReader" if node.tag == "#body" => Builtin("web:getReader"),
            "read" if node.tag == "#reader" => Builtin("web:read"),
            "releaseLock" if node.tag == "#reader" => Builtin("web:releaseLock"),

            "set" if node.tag == "#bytes" => Builtin("web:setElements"),
            "fill" if node.tag == "#bytes" => Builtin("web:fillBytes"),
            "json" if node.tag == "#response" => Builtin("web:responseJson"),
            "text" if node.tag == "#response" => Builtin("web:responseText"),
            _ if node.tag == "form" => js_node(self.find(i, |n| self.attr(n, "name") == Some(key))),
            _ => Undefined,
        })
    }

    fn set(&mut self, id: u32, key: &str, value: Js) -> Result<()> {
        let i = id % STYLE;
        self.dirty = true;
        if id < STYLE
            && matches!(self.node(i).tag.as_str(), "#url" | "a" | "area")
            && matches!(key, "hash" | "search" | "pathname" | "hostname" | "port")
        {
            let mut url = self.link(i).ok_or("invalid URL")?;
            let text = value.text()?;
            match key {
                "pathname" => url.set_path(&text),
                "hash" => url.set_fragment(
                    (!text.is_empty()).then_some(text.strip_prefix('#').unwrap_or(&text)),
                ),
                "search" => url.set_query(
                    (!text.is_empty()).then_some(text.strip_prefix('?').unwrap_or(&text)),
                ),
                "port" => url
                    .set_port(if text.is_empty() {
                        None
                    } else {
                        Some(text.parse().map_err(|_| "invalid port")?)
                    })
                    .map_err(|_| "invalid port")?,
                _ => url.set_host(Some(&text)).map_err(|e| e.to_string())?,
            }
            self.node_mut(i)
                .attrs
                .insert("href".into(), json!(url.to_string()));
            return Ok(());
        }
        if id < STYLE && self.node(i).tag == "#bytes" {
            if let Ok(index) = key.parse::<usize>() {
                self.put_element(i, index, value.number()?)?;
                return Ok(());
            }
        }
        if id < STYLE && self.node(i).tag == "#storage" {
            self.store_item(i, key, value.text()?)?;
            return Ok(());
        }
        if id < STYLE && self.media_set(i, key, &value)? {
            return Ok(());
        }
        if id >= CLASS && key == "value" {
            return self.set(i, "className", value);
        }
        if id >= DATA {
            if key
                .as_bytes()
                .windows(2)
                .any(|p| p[0] == b'-' && p[1].is_ascii_lowercase())
            {
                return Err("invalid dataset key".into());
            }
            self.node_mut(i)
                .attrs
                .insert(data_key(key), json!(value.text()?));
            return Ok(());
        }
        if id >= STYLE {
            if key == "cssText" {
                return self.set(i, "style", value);
            }
            let property = css_key(key);
            let mut style = self
                .attr(i, "style")
                .unwrap_or("")
                .split(';')
                .filter(|s| {
                    !s.trim().is_empty()
                        && !s.split_once(':').is_some_and(|(k, _)| k.trim() == property)
                })
                .collect::<Vec<_>>()
                .join(";");
            let text = value.text()?;
            if !text.is_empty() {
                style.push_str(&format!(";{property}:{text};"));
            }
            self.node_mut(i)
                .attrs
                .insert("style".into(), json!(style.trim_start_matches(';')));
            return Ok(());
        }
        match (i, key) {
            (DOCUMENT, "cookie") => {
                let text = value.text()?;
                NET.with_borrow_mut(|n| {
                    let n = n.as_mut().unwrap();
                    crate::profile::document(&n.base, &mut n.http, Some(text));
                });
            }
            (DOCUMENT, "title") => self.set_title(value.text()?)?,
            (_, "text")
                if matches!(
                    self.node(i).tag.as_str(),
                    "script" | "option" | "a" | "title"
                ) =>
            {
                self.set_text(i, value.text()?)?
            }
            (_, "innerText") => {
                let text = value.text()?.replace("\r\n", "\n").replace('\r', "\n");
                self.clear(i);
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        let br = self.create("br", "")?;
                        self.append(i, br)?;
                    }
                    if !line.is_empty() {
                        let child = self.create("#text", line)?;
                        self.append(i, child)?;
                    }
                }
            }
            (_, "textContent") => self.set_text(
                i,
                if value == Null {
                    String::new()
                } else {
                    value.text()?
                },
            )?,
            (_, "innerHTML") => {
                let html = value.text()?;
                let doc = Html::parse_fragment(&html);
                let mut rows = vec![];
                for n in doc.root_element().children() {
                    if let Some(t) = n.value().as_text() {
                        rows.push((0, "#text", Default::default(), &**t))
                    } else if let Some(e) = scraper::ElementRef::wrap(n) {
                        super::super::tree(e, 0, &mut rows, 0)
                    }
                }
                self.clear(i);
                self.import(i, &rows);
            }
            (_, "hidden" | "disabled" | "checked") => {
                if value.truth() {
                    self.node_mut(i).attrs.insert(key.into(), json!(""));
                } else {
                    self.node_mut(i).attrs.remove(key);
                }
            }
            (LOCATION, "href") | (WINDOW, "location") => {
                let u = self.url.join(&value.text()?).map_err(|e| e.to_string())?;
                if u.origin() != self.url.origin()
                    || !matches!(u.scheme(), "http" | "https")
                    || !u.username().is_empty()
                    || u.password().is_some()
                {
                    return Err("navigation denied".into());
                }
                self.navigation = Some(u.to_string())
            }
            (_, "width" | "height") if self.node(i).tag == "img" => {
                self.node_mut(i).attrs.insert(
                    key.into(),
                    json!((value.number()? as i64 as u32).to_string()),
                );
            }
            (
                _,
                "id" | "className" | "value" | "name" | "href" | "src" | "action" | "type"
                | "title" | "rel" | "style",
            ) => {
                let key = if key == "className" { "class" } else { key };
                self.node_mut(i)
                    .attrs
                    .insert(key.into(), json!(value.text()?));
            }
            _ => {
                self.node_mut(i).values.insert(key.into(), value);
            }
        }
        Ok(())
    }

    fn invoke(&mut self, receiver: Option<u32>, name: &str, args: &[Js]) -> Result<Js> {
        let id = receiver.unwrap_or(WINDOW);
        let i = id % STYLE;
        let first = args.first().cloned().unwrap_or(Undefined);
        if name == "DataView" {
            return self.data_view(args);
        }
        if let Some(method) = name.strip_prefix("dataView.") {
            return self.data_access(i, method, args);
        }
        if name == "resolveModule" {
            let base = match args.get(1) {
                Some(Text(url)) => Url::parse(url).map_err(|e| e.to_string())?,
                _ => self.url.clone(),
            };
            let url = super::super::modules::resolve(&base, &arg(args, 0)?)?;
            if self.url.origin() != url.origin() {
                return Err("module URL denied".into());
            }
            return Ok(Text(url.to_string()));
        }
        if name == "loadModule" {
            return self.load_module(arg(args, 0)?);
        }
        if matches!(
            name,
            "setItem" | "removeItem" | "getItem" | "storageKey" | "storageClear"
        ) {
            if self.node(i).tag != "#storage" {
                return Err("invalid Storage receiver".into());
            }
            return Ok(match name {
                "getItem" => self
                    .attr(i, &first.text()?)
                    .map_or(Null, |v| Text(v.into())),
                "removeItem" => {
                    self.node_mut(i).attrs.remove(&first.text()?);
                    Undefined
                }
                "setItem" => {
                    self.store_item(i, &first.text()?, arg(args, 1)?)?;
                    Undefined
                }
                "storageKey" => self
                    .node(i)
                    .attrs
                    .keys()
                    .nth(first.number()? as i64 as u32 as usize)
                    .map_or(Null, |v| Text(v.clone())),
                _ => {
                    self.node_mut(i).attrs.clear();
                    Undefined
                }
            });
        }
        Ok(match name {
            "MediaSource" | "supports" | "createObjectURL" | "revokeObjectURL"
            | "addSourceBuffer" | "appendBuffer" | "endOfStream" | "play" | "pause"
            | "arrayBuffer" => return self.media_call(i, name, args),
            "item" => self
                .node(i)
                .values
                .get(&arg(args, 0)?)
                .cloned()
                .unwrap_or(Null),
            "getComputedStyle" => {
                let Host(element) = first else {
                    return Err("expected element".into());
                };
                if element < 7 || element >= STYLE {
                    return Err("expected element".into());
                }
                let (decls, _) = self.computed(element)?;
                let result = self.create("#computed", "")?;
                for part in decls.split(';') {
                    if let Some((key, value)) = part.split_once(':') {
                        let key = key.trim();
                        let mut camel = String::new();
                        let mut up = false;
                        for c in key.chars() {
                            if c == '-' {
                                up = true
                            } else {
                                camel.push(if up { c.to_ascii_uppercase() } else { c });
                                up = false
                            }
                        }
                        let v = Text(value.trim().into());
                        self.node_mut(result).values.insert(key.into(), v.clone());
                        self.node_mut(result).values.insert(camel, v);
                    }
                }
                for axis in ["padding", "margin"] {
                    let shorthand = self
                        .node(result)
                        .values
                        .get(axis)
                        .cloned()
                        .unwrap_or_else(|| Text("0px".into()))
                        .text()?;
                    let tokens: Vec<_> = shorthand.split_ascii_whitespace().collect();
                    if tokens.is_empty() {
                        continue;
                    }
                    for (n, part) in ["Top", "Right", "Bottom", "Left"].iter().enumerate() {
                        let side = format!("{axis}{part}");
                        let fallback = tokens
                            .get(n)
                            .or_else(|| tokens.get(n % 2))
                            .unwrap_or(&tokens[0]);
                        self.node_mut(result).values.entry(side).or_insert_with(|| {
                            Text(if *fallback == "0" {
                                "0px".into()
                            } else {
                                fallback.to_string()
                            })
                        });
                    }
                }
                Host(result)
            }
            "readRule" => self
                .node(i)
                .values
                .get(&arg(args, 0)?)
                .cloned()
                .unwrap_or_else(|| Text(String::new())),
            "getBoundingClientRect" => {
                let (_, [x, y, w, h]) = self.computed(i)?;
                let result = self.create("#rect", "")?;
                for (k, v) in [
                    ("x", x),
                    ("left", x),
                    ("y", y),
                    ("top", y),
                    ("width", w),
                    ("height", h),
                    ("right", x + w),
                    ("bottom", y + h),
                ] {
                    self.node_mut(result)
                        .values
                        .insert(k.into(), Number(v as f64));
                }
                Host(result)
            }
            "createTreeWalker" => {
                let Host(root) = first else {
                    return Err("TypeError: expected root".into());
                };
                if root < DOCUMENT || root >= STYLE {
                    return Err("invalid walker root".into());
                }
                let mask = match args.get(1) {
                    None | Some(Undefined) => u32::MAX,
                    Some(mask) => mask.number()? as i64 as u32,
                };
                let walker = self.create("#walker", "")?;
                self.node_mut(walker).values.extend([
                    ("root".into(), Host(root)),
                    ("currentNode".into(), Host(root)),
                    ("whatToShow".into(), Number(mask as f64)),
                    ("filter".into(), args.get(2).cloned().unwrap_or(Null)),
                ]);
                Host(walker)
            }
            "matchMedia" => {
                let q = arg(args, 0)?;
                let matcher = self.create("#match", "")?;
                self.node_mut(matcher)
                    .values
                    .insert("matches".into(), Bool(super::super::media_matches(&q)));
                self.node_mut(matcher)
                    .values
                    .insert("media".into(), Text(q));
                Host(matcher)
            }
            "getElementById" => {
                let key = arg(args, 0)?;
                js_node(self.find(i, |n| self.attr(n, "id") == Some(&key)))
            }
            "querySelector" => {
                let q = arg(args, 0)?;
                js_node(self.find(i, |n| q.split(',').any(|s| self.matches(n, s))))
            }
            "querySelectorAll" => {
                let q = arg(args, 0)?;
                let mut found = vec![];
                self.find(i, |node| {
                    if q.split(',').any(|s| self.matches(node, s)) {
                        found.push(node)
                    }
                    false
                });
                self.collection(found)?
            }
            "closest" => {
                let selector = arg(args, 0)?;
                let mut n = i;
                while n != 0 && !self.matches(n, &selector) {
                    n = self.node(n).parent
                }
                js_node(n)
            }
            "matches" => Bool(self.matches(i, &arg(args, 0)?)),
            "Image" => {
                let image = self.create("img", "")?;
                for (key, value) in ["width", "height"].into_iter().zip(args) {
                    let size = value.number()? as i64 as u32;
                    self.node_mut(image)
                        .attrs
                        .insert(key.into(), json!(size.to_string()));
                }
                Host(image)
            }
            "createElementNS" => {
                let qualified = arg(args, 1)?;
                let (prefix, local) = qualified
                    .split_once(':')
                    .map_or((None, qualified.as_str()), |(p, n)| (Some(p), n));
                let ns = if matches!(first, Null | Undefined) || first == Text(String::new()) {
                    Null
                } else {
                    Text(first.text()?)
                };
                if local.is_empty()
                    || prefix == Some("")
                    || prefix.is_some() && ns == Null
                    || !qualified
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c))
                    || local.contains(':')
                {
                    return Err("invalid qualified name".into());
                }
                let element = self.create(local, "")?;
                self.node_mut(element).values.extend([
                    ("namespaceURI".into(), ns),
                    ("prefix".into(), prefix.map_or(Null, |p| Text(p.into()))),
                    ("tagName".into(), Text(qualified.clone())),
                    ("nodeName".into(), Text(qualified)),
                ]);
                Host(element)
            }
            "createElement" => {
                let tag = arg(args, 0)?.to_ascii_lowercase();
                if tag.is_empty()
                    || !tag
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_:".contains(&c))
                {
                    return Err("invalid element".into());
                }
                Host(self.create(&tag, "")?)
            }
            "createTextNode" => Host(self.create("#text", &arg(args, 0)?)?),
            "getAttribute" => self
                .attr(i, &arg(args, 0)?.to_ascii_lowercase())
                .map_or(Null, |v| Text(v.into())),
            "hasAttribute" => Bool(
                self.node(i)
                    .attrs
                    .contains_key(&arg(args, 0)?.to_ascii_lowercase()),
            ),
            "setAttribute" | "removeAttribute" => {
                let key = arg(args, 0)?.to_ascii_lowercase();
                if name == "setAttribute" {
                    if key == "src"
                        && self.media_set(i, &key, &args.get(1).cloned().unwrap_or(Undefined))?
                    {
                        return Ok(Undefined);
                    }
                    self.node_mut(i).attrs.insert(key, json!(arg(args, 1)?));
                } else {
                    self.node_mut(i).attrs.remove(&key);
                }
                self.dirty = true;
                Undefined
            }
            "appendChild" | "insertBefore" | "removeChild" => {
                let Host(child) = first else {
                    return Err("expected node".into());
                };
                if child < 6 || child >= STYLE {
                    return Err("invalid node".into());
                }
                if name == "removeChild" {
                    if self.node(child).parent != i {
                        return Err("NotFoundError".into());
                    }
                    self.detach(child);
                } else {
                    if let ("insertBefore", Some(Host(reference))) = (name, args.get(1)) {
                        if *reference >= STYLE || self.node(*reference).parent != i {
                            return Err("NotFoundError".into());
                        }
                        if *reference == child {
                            return Ok(first);
                        }
                        self.append(i, child)?;
                        let children = &mut self.node_mut(i).children;
                        let at = children
                            .iter()
                            .position(|v| v == reference)
                            .ok_or("missing reference")?;
                        children.pop();
                        children.insert(at, child);
                    } else {
                        self.append(i, child)?
                    }
                }
                first
            }
            "remove" => {
                self.detach(i);
                Undefined
            }
            "append" | "replaceChildren" => {
                if name == "replaceChildren" {
                    self.clear(i)
                }
                for item in args {
                    let child = match item {
                        Host(id) if (6..STYLE).contains(id) => *id,
                        _ => self.create("#text", &item.text()?)?,
                    };
                    self.append(i, child)?;
                }
                Undefined
            }
            "add" | "discard" | "toggle" | "contains" => {
                let mut tokens = self
                    .attr(i, "class")
                    .unwrap_or("")
                    .split_ascii_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let token = arg(args, 0)?;
                let has = tokens.contains(&token);
                if name == "contains" {
                    return Ok(Bool(has));
                }
                let add = name == "add" || name == "toggle" && args.get(1).map_or(!has, Js::truth);
                if add && !has {
                    tokens.push(token.clone())
                }
                if !add {
                    tokens.retain(|v| v != &token)
                }
                self.set(i, "className", Text(tokens.join(" ")))?;
                if name == "toggle" {
                    Bool(add)
                } else {
                    Undefined
                }
            }
            "setProperty" | "removeProperty" | "getPropertyValue" => {
                let key = arg(args, 0)?;
                let old = self.style(i, &key);
                if name != "getPropertyValue" {
                    self.set(
                        id,
                        &key,
                        Text(if name == "removeProperty" {
                            String::new()
                        } else {
                            arg(args, 1)?
                        }),
                    )?;
                }
                if name == "setProperty" {
                    Undefined
                } else {
                    Text(old)
                }
            }
            "jobError" => {
                let kind = arg(args, 0)?;
                if std::env::var_os("FROST_TRACE_ERRORS").is_some() {
                    eprintln!("Glacier JS + microtask {kind}")
                }
                if self.logs.len() < 256 {
                    self.logs.push(format!("microtask · {kind}"))
                }
                Undefined
            }
            "log" => {
                if self.logs.len() < 256 {
                    self.logs.push(
                        args.iter()
                            .map(|x| x.text().unwrap_or_else(|_| "[object]".into()))
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(4096)
                            .collect(),
                    )
                }
                Undefined
            }
            "now" => Number(self.start.elapsed().as_secs_f64() * 1000.),
            "click" => {
                self.event(i, "click", true);
                Undefined
            }
            "preventDefault" => {
                self.node_mut(i)
                    .values
                    .insert("defaultPrevented".into(), Bool(true));
                Undefined
            }
            "mediaListen" | "mediaUnlisten" => {
                let op = if name == "mediaListen" {
                    "addEventListener"
                } else {
                    "removeEventListener"
                };
                return self.invoke(Some(i), op, &[Text("change".into()), first]);
            }
            "addEventListener" | "removeEventListener" => {
                let signal = match args.get(3) {
                    Some(Host(signal))
                        if *signal < STYLE && self.node(*signal).tag == "#signal" =>
                    {
                        Some(*signal)
                    }
                    _ => None,
                };
                if signal.is_some_and(|id| self.aborted(id).is_some()) {
                    return Ok(Undefined);
                }
                let key = (i, arg(args, 0)?);
                if let Some(v @ Object(_)) = args.get(1) {
                    let list = self.events.entry(key.clone()).or_default();
                    if name == "addEventListener" {
                        if list.len() < 128 && !list.iter().any(|(callback, _)| callback == v) {
                            if let Some(signal) = signal {
                                self.observers
                                    .entry(signal)
                                    .or_default()
                                    .push((key.clone(), v.clone()));
                            }
                            list.push((v.clone(), args.get(4).is_some_and(Js::truth)))
                        }
                    } else {
                        list.retain(|(x, _)| x != v)
                    }
                }
                Undefined
            }
            "setTimeout" | "setInterval" | "requestAnimationFrame" => {
                if name == "requestAnimationFrame"
                    && !NET.with_borrow(|n| n.as_ref().unwrap().media.2)
                {
                    return Ok(Number(0.));
                }
                if self.timers.len() >= 512 {
                    return Err("timer limit".into());
                }
                let delay = if name == "requestAnimationFrame" {
                    16
                } else {
                    args.get(1).unwrap_or(&Undefined).number()? as u64
                };
                self.serial += 1;
                self.timers.push(Timer {
                    id: self.serial,
                    due: Instant::now() + Duration::from_millis(delay.min(i32::MAX as u64)),
                    interval: (name == "setInterval")
                        .then_some(Duration::from_millis(delay.clamp(4, i32::MAX as u64))),
                    job: Job {
                        callback: first,
                        receiver: Host(WINDOW),
                        args: args.get(2..).unwrap_or_default().into(),
                    },
                });
                Number(self.serial as f64)
            }
            "clearTimeout" => {
                let n = first.number()? as u32;
                self.timers.retain(|t| t.id != n);
                Undefined
            }
            "MessageChannel" => {
                let channel = self.create("#channel", "")?;
                let a = self.create("#port", "")?;
                let b = self.create("#port", "")?;
                self.ports.extend([(a, b), (b, a)]);
                self.node_mut(channel)
                    .values
                    .extend([("port1".into(), Host(a)), ("port2".into(), Host(b))]);
                Host(channel)
            }
            "portStart" | "portClose" | "portPost" => {
                let Some(&peer) = self.ports.get(&i) else {
                    return Ok(Undefined);
                };
                if name == "portClose" {
                    self.ports.remove(&i);
                    self.ports.remove(&peer);
                    self.messages
                        .retain(|(target, _)| *target != i && *target != peer);
                } else if name == "portStart" {
                    self.node_mut(i).values.insert("started".into(), Bool(true));
                } else {
                    if matches!(first, Host(_) | Object(_) | Builtin(_)) {
                        return Err("TypeError: structured clone unsupported".into());
                    }
                    if self.messages.len() >= 256 {
                        return Err("message queue limit".into());
                    }
                    self.messages.push_back((peer, first));
                }
                Undefined
            }
            "createEvent" => {
                let interface = first.text()?.to_ascii_lowercase();
                if !matches!(
                    interface.as_str(),
                    "event" | "events" | "htmlevents" | "customevent"
                ) {
                    return Err("unsupported event interface".into());
                }
                let id = self.create("#event", "")?;
                self.node_mut(id).values.extend([
                    ("type".into(), Text(String::new())),
                    ("bubbles".into(), Bool(false)),
                    ("cancelable".into(), Bool(false)),
                ]);
                Host(id)
            }
            "initEvent" | "initCustomEvent" => {
                let event = self.node_mut(i);
                event.values.insert("type".into(), Text(first.text()?));
                event
                    .values
                    .insert("bubbles".into(), Bool(args.get(1).is_some_and(Js::truth)));
                event.values.insert(
                    "cancelable".into(),
                    Bool(args.get(2).is_some_and(Js::truth)),
                );
                event.values.insert("defaultPrevented".into(), Bool(false));
                if name == "initCustomEvent" {
                    event
                        .values
                        .insert("detail".into(), args.get(3).cloned().unwrap_or(Null));
                }
                Undefined
            }
            "Event" => {
                let event = self.create("#event", "")?;
                self.node_mut(event)
                    .values
                    .insert("type".into(), Text(arg(args, 0)?));
                Host(event)
            }
            "dispatchEvent" => {
                let Host(event) = first else {
                    return Err("expected Event".into());
                };
                if event >= STYLE || self.node(event).tag != "#event" {
                    return Err("expected Event".into());
                }
                let name = self
                    .node(event)
                    .values
                    .get("type")
                    .ok_or("missing event type")?
                    .text()?;
                if name.is_empty() {
                    return Err("uninitialized event".into());
                }
                let size = self.jobs.len();
                let bubbles = self
                    .node(event)
                    .values
                    .get("bubbles")
                    .is_some_and(Js::truth);
                self.emit(i, &name, bubbles, event);
                self.urgent.extend(self.jobs.drain(size..));
                Bool(self.node(event).values.get("defaultPrevented") != Some(&Bool(true)))
            }
            "WebSocket" | "EventSource" => {
                if args.len() != 1 {
                    return Err("unsupported transport options".into());
                }
                let url = arg(args, 0)?;
                let ws = name == "WebSocket";
                let channel = if ws { &self.socket } else { &self.stream };
                if channel.is_some() {
                    return Err("one active connection per API per page".into());
                }
                let target = self.create(if ws { "#socket" } else { "#stream" }, "")?;
                let spec = Some((target, url.clone()));
                if ws {
                    self.socket = spec
                } else {
                    self.stream = spec
                }
                self.node_mut(target).values.insert("url".into(), Text(url));
                self.node_mut(target)
                    .values
                    .insert("readyState".into(), Number(0.));
                Host(target)
            }
            "send" => {
                let data = arg(args, 0)?;
                if self.node(i).values.get("readyState") != Some(&Number(1.)) {
                    return Err("InvalidStateError".into());
                }
                if data.len() > 65536 || self.outgoing.len() >= 32 {
                    return Err("outgoing message limit".into());
                }
                self.outgoing.push(json!(data));
                Undefined
            }
            "close" => {
                if self.socket.as_ref().is_some_and(|(id, _)| *id == i) {
                    self.node_mut(i)
                        .values
                        .insert("readyState".into(), Number(2.));
                    self.outgoing.push(V::Null);
                }
                if self.stream.as_ref().is_some_and(|(id, _)| *id == i) {
                    self.stream = None;
                    self.node_mut(i)
                        .values
                        .insert("readyState".into(), Number(2.));
                }
                Undefined
            }
            "URL" | "URL.parse" => {
                let text = arg(args, 0)?;
                let parsed = match args.get(1) {
                    None | Some(Undefined) => Url::parse(&text),
                    Some(Host(key)) if *key < STYLE => {
                        self.link(*key).ok_or("invalid base")?.join(&text)
                    }
                    Some(base) => Url::parse(&base.text()?).and_then(|base| base.join(&text)),
                };
                let url = match parsed {
                    Ok(url) => url,
                    Err(_) if name == "URL.parse" => return Ok(Null),
                    Err(e) => return Err(e.to_string()),
                };
                let id = self.create("#url", "")?;
                self.node_mut(id)
                    .attrs
                    .insert("href".into(), json!(url.to_string()));
                Host(id)
            }
            "urlString" => Text(self.link(i).ok_or("invalid URL")?.to_string()),
            "paramsGet" | "paramsAll" | "paramsHas" | "paramsAppend" | "paramsSet"
            | "paramsDelete" | "paramsString" => {
                let parent = self.node(i).parent;
                let mut url = self.link(parent).ok_or("invalid URL")?;
                if name == "paramsString" {
                    return Ok(Text(url.query().unwrap_or("").into()));
                }
                let key = arg(args, 0)?;
                let mut pairs = url.query_pairs().into_owned().collect::<Vec<_>>();
                let entries = pairs
                    .iter()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, v)| v.clone())
                    .collect::<Vec<_>>();
                match name {
                    "paramsGet" => return Ok(entries.into_iter().next().map_or(Null, Text)),
                    "paramsAll" => return Ok(Text(json!(entries).to_string())),
                    "paramsHas" => return Ok(Bool(!entries.is_empty())),
                    "paramsAppend" => pairs.push((key, arg(args, 1)?)),
                    "paramsDelete" => pairs.retain(|(k, _)| *k != key),
                    _ => {
                        let index = pairs
                            .iter()
                            .position(|(k, _)| *k == key)
                            .unwrap_or(pairs.len());
                        pairs.retain(|(k, _)| *k != key);
                        pairs.insert(index, (key, arg(args, 1)?))
                    }
                }
                url.set_query(None);
                if !pairs.is_empty() {
                    url.query_pairs_mut().extend_pairs(pairs);
                }
                if url.as_str().len() > 1024 * 1024 {
                    return Err("URL length limit".into());
                }
                self.node_mut(parent)
                    .attrs
                    .insert("href".into(), json!(url.to_string()));
                Undefined
            }
            "languageList" => Text(
                crate::ACCEPT_LANGUAGE
                    .to_str()
                    .unwrap_or("")
                    .split_once(':')
                    .map_or("", |(_, langs)| langs)
                    .split(',')
                    .map(|piece| piece.split(';').next().unwrap_or_default().trim())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            "Response" => {
                let bytes = match first {
                    Host(k) => self.bytes(k).ok_or("unsupported response body")?.to_owned(),
                    Null | Undefined => vec![],
                    other => other.text()?.into_bytes(),
                };
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err("response limit".into());
                }
                let code = match args.get(1) {
                    None | Some(Undefined) => 200,
                    Some(v) => v.number()? as u32,
                };
                if !(200..600).contains(&code) {
                    return Err("invalid status".into());
                }
                let mut headers: Vec<(String, String)> =
                    serde_json::from_str(&arg(args, 2)?).map_err(|e| e.to_string())?;
                headers.retain(|(name, _)| {
                    !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "set-cookie" | "set-cookie2"
                    )
                });
                return self.response(code, bytes, headers);
            }
            "Blob" | "subarray" | "bufferSlice" | "byteSlice" | "atob" | "btoa" | "decode"
            | "encode" | "blobText" | "blobBuffer" | "TextEncoder" | "TextDecoder"
            | "TextDecoderStream" | "TextEncoderStream" | "ReadableStream" | "enqueue"
            | "streamClose" | "pipeThrough" | "streamRead" | "streamReader" | "controller" => {
                return self.binary_operation(i, name, args)
            }
            "bytes" => {
                let source = arg(args, 0)?;
                self.byte_view(source.chars().map(|c| c as u8).collect())?
            }
            "setElements" => {
                let offset = args.get(1).map_or(Ok(0.), Js::number)?.trunc();
                if offset < 0. || offset > 1048576. {
                    return Err("RangeError: invalid destination offset".into());
                }
                let offset = offset as usize;
                let bound = self
                    .node(i)
                    .values
                    .get("length")
                    .ok_or("invalid view")?
                    .number()? as usize;
                let values = if let Host(src) = first {
                    if !self.views.contains_key(&src) {
                        return Err("expected typed array".into());
                    }
                    let size = self
                        .node(src)
                        .values
                        .get("length")
                        .ok_or("missing length")?
                        .number()? as usize;
                    if size + offset > bound || size > 1048576 {
                        return Err("RangeError: source too large".into());
                    }
                    // Snapshot before copying. Source and destination may alias.
                    (0..size)
                        .map(|p| self.element(src, p).number())
                        .collect::<Result<Vec<_>>>()?
                } else {
                    args.iter().skip(2).map(Js::number).collect::<Result<_>>()?
                };
                if values.len() + offset > bound {
                    return Err("RangeError: source too large".into());
                }
                for (k, n) in values.into_iter().enumerate() {
                    self.put_element(i, k + offset, n)?
                }
                Undefined
            }
            "fillBytes" => {
                let n = first.number()?;
                let count = self
                    .node(i)
                    .values
                    .get("length")
                    .ok_or("invalid typed array")?
                    .number()? as usize;
                let pos = |n: f64| {
                    if n < 0. {
                        count.saturating_sub((-n) as usize)
                    } else {
                        (n as usize).min(count)
                    }
                };
                let from = pos(args.get(1).map_or(Ok(0.), Js::number)?);
                let end = match args.get(2) {
                    Some(x) if *x != Undefined => pos(x.number()?),
                    _ => count,
                };
                for k in from..end {
                    self.put_element(i, k, n)?
                }
                Host(i)
            }
            "headerGet" => {
                let name = arg(args, 0)?.to_ascii_lowercase();
                self.attr(i, &name).map_or(Null, |v| Text(v.into()))
            }
            "responseClone" => {
                if self.body_locked(i) || self.node(i).values.get("bodyUsed") == Some(&Bool(true)) {
                    return Err("TypeError: body unavailable".into());
                }
                let bytes = self.buffers.get(&i).ok_or("missing response body")?.clone();
                let status = self.node(i).values["status"].number()? as u32;
                let Host(headers) = self.node(i).values["headers"] else {
                    return Err("missing headers".into());
                };
                let fields = self
                    .node(headers)
                    .attrs
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect();
                return self.response(status, bytes, fields);
            }
            "getReader" => {
                if self.node(i).values.get("locked") == Some(&Bool(true)) {
                    return Err("TypeError: stream locked".into());
                }
                let reader = self.create("#reader", "")?;
                self.node_mut(reader).parent = i;
                self.node_mut(i).values.insert("locked".into(), Bool(true));
                Host(reader)
            }
            "releaseLock" => {
                let stream = self.node(i).parent;
                if stream != 0 {
                    self.node_mut(stream)
                        .values
                        .insert("locked".into(), Bool(false));
                    self.node_mut(i).parent = 0;
                }
                Undefined
            }
            "read" => {
                let stream = self.node(i).parent;
                let promise = self.create("#promise", "")?;
                if stream == 0 {
                    self.resolve(promise, Err("TypeError: reader released".into()))?;
                    return Ok(Host(promise));
                }
                let response = self.node(stream).parent;
                let bytes = self.buffers.remove(&response).unwrap_or_default();
                let chunk = self.create("#chunk", "")?;
                self.node_mut(response)
                    .values
                    .insert("bodyUsed".into(), Bool(true));
                self.node_mut(chunk)
                    .values
                    .insert("done".into(), Bool(bytes.is_empty()));
                if !bytes.is_empty() {
                    let view = self.byte_view(bytes)?;
                    self.node_mut(chunk).values.insert("value".into(), view);
                }
                self.resolve(promise, Ok(Host(chunk)))?;
                Host(promise)
            }
            "ArrayBuffer" => {
                let size = if first == Undefined {
                    0.
                } else {
                    first.number()?.trunc()
                };
                if size < 0. || size > 1048576. {
                    return Err("invalid ArrayBuffer size".into());
                }
                let buffer = self.create("#arraybuffer", "")?;
                self.store_bytes(buffer, vec![0; size as usize])?;
                self.node_mut(buffer)
                    .values
                    .insert("byteLength".into(), Number(size as usize as f64));
                Host(buffer)
            }
            kind if kind.ends_with("Array") && kind != "Array" => self.typed_array(kind, args)?,
            "XMLHttpRequest" | "xhrOpen" | "xhrSend" | "xhrAbort" | "xhrHeader"
            | "xhrResponseHeader" => return self.xhr_operation(i, name, args),
            "fetch" | "Request" | "requestClone" | "AbortController" | "abort" | "signalAny"
            | "signalTimeout" | "signalAbort" | "checkAbort" => {
                return self.request_operation(i, name, args)
            }
            "consume" => {
                if self.body_locked(i)
                    || self.node(i).tag != "#response"
                    || self.node(i).values.get("bodyUsed") == Some(&Bool(true))
                {
                    return Err("body already consumed".into());
                }
                self.node_mut(i)
                    .values
                    .insert("bodyUsed".into(), Bool(true));
                Text(self.response_text(i))
            }
            "responseText" => {
                let promise = self.create("#promise", "")?;
                if self.body_locked(i) || self.node(i).values.get("bodyUsed") == Some(&Bool(true)) {
                    self.resolve(promise, Err("response body already consumed".into()))?;
                    return Ok(Host(promise));
                }
                self.node_mut(i)
                    .values
                    .insert("bodyUsed".into(), Bool(true));
                let body = self.response_text(i);
                self.resolve(promise, Ok(Text(body)))?;
                Host(promise)
            }
            _ => return Err(format!("unsupported operation {name}")),
        })
    }
}
