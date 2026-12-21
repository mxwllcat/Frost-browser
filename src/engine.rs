use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction, Source};
use curl::easy::{Easy, List};
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value as V};
use std::{
    cell::RefCell,
    io::{self, BufRead},
    time::Duration,
};
use url::Url;

struct Net {
    base: Url,
    http: Easy,
    left: u8,
    post: u8,
    logs: Vec<String>,
}
thread_local! {static NET:RefCell<Option<Net>>=const{RefCell::new(None)};}
fn request(path: &str, method: &str, data: &str) -> Option<(u32, String)> {
    NET.with_borrow_mut(|n| {
        let n = n.as_mut()?;
        let url = n.base.join(path).ok()?;
        if n.left == 0
            || url.origin() != n.base.origin()
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || data.len() > 65536
        {
            return None;
        }
        n.left -= 1;
        let h = &mut n.http;
        h.reset();
        h.url(url.as_str()).ok()?;
        h.cookie_file("").ok()?;
        crate::profile::load(&n.base, h);
        let before = crate::profile::current(h);
        h.timeout(Duration::from_secs(4)).ok()?;
        h.accept_encoding("").ok()?;
        match method {
            "GET" => {}
            "POST" if n.post > 0 => {
                n.post -= 1;
                let mut headers = List::new();
                headers.append("Content-Type: application/json").ok()?;
                headers
                    .append(&format!(
                        "Origin: {}",
                        n.base.origin().ascii_serialization()
                    ))
                    .ok()?;
                h.http_headers(headers).ok()?;
                h.post_fields_copy(data.as_bytes()).ok()?
            }
            _ => return None,
        }
        let mut bytes = Vec::new();
        {
            let mut tr = h.transfer();
            tr.write_function(|chunk| {
                if bytes.len() + chunk.len() > 1024 * 1024 {
                    return Ok(0);
                }
                bytes.extend_from_slice(chunk);
                Ok(chunk.len())
            })
            .ok()?;
            tr.perform().ok()?;
        }
        crate::profile::save(&n.base, &before, crate::profile::current(h));
        let status = h.response_code().ok()?;
        n.logs.push(format!(
            "{method} {}  {status}  {} B",
            url.path(),
            bytes.len()
        ));
        Some((status, String::from_utf8_lossy(&bytes).into_owned()))
    })
}
fn cookie(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let value = args
        .first()
        .and_then(|v| v.as_string())
        .map(|s| s.to_std_string_escaped());
    let result = NET.with_borrow_mut(|n| {
        let n = n.as_mut().unwrap();
        crate::profile::document(&n.base, &mut n.http, value)
    });
    Ok(JsString::from(result).into())
}
fn native(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let a = args
        .iter()
        .filter_map(|x| x.as_string().map(|s| s.to_std_string_escaped()))
        .collect::<Vec<_>>();
    let r = if a.len() == 3 {
        request(&a[0], &a[1], &a[2])
    } else {
        None
    };
    Ok(JsString::from(serde_json::to_string(&r.unwrap_or_default()).unwrap()).into())
}
fn get(path: &str) -> Option<String> {
    request(path, "GET", "").filter(|p| p.0 == 200).map(|p| p.1)
}
fn fragment(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let html = args
        .first()
        .and_then(|a| a.as_string())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    let doc = Html::parse_fragment(&html);
    let mut rows = vec![];
    for n in doc.root_element().children() {
        if let Some(t) = n.value().as_text() {
            rows.push(json!([0, "#text", {}, &**t]))
        } else if let Some(e) = ElementRef::wrap(n) {
            tree(e, 0, &mut rows, 0)
        }
    }
    Ok(JsString::from(V::Array(rows).to_string()).into())
}
fn tree(e: ElementRef, parent: usize, rows: &mut Vec<V>, depth: usize) {
    if depth > 96 || rows.len() > 16000 {
        return;
    }
    let tag = e.value().name();
    if matches!(tag, "script" | "style" | "iframe" | "template" | "noscript") {
        return;
    }
    let attrs = e
        .value()
        .attrs()
        .filter(|(_, v)| v.len() < 4096)
        .collect::<std::collections::BTreeMap<_, _>>();
    rows.push(json!([parent, tag, attrs, ""]));
    let id = rows.len();
    for child in e.children() {
        if let Some(t) = child.value().as_text() {
            rows.push(json!([id, "#text", {}, &**t]))
        } else if let Some(c) = ElementRef::wrap(child) {
            tree(c, id, rows, depth + 1)
        }
    }
}
fn eval(c: &mut Context, src: &str) -> Result<String, String> {
    eval_named(c, src, "frost-runtime.js")
}
fn eval_named(c: &mut Context, src: &str, name: &str) -> Result<String, String> {
    let v = c
        .eval(Source::from_bytes(src).with_path(std::path::Path::new(name)))
        .map_err(|e| e.to_string())?;
    c.run_jobs().map_err(|e| e.to_string())?;
    Ok(v.as_string()
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default())
}
fn initialize(url: &Url, src: &str, c: &mut Context) -> (String, Vec<String>) {
    let doc = Html::parse_document(src);
    let mut rows = vec![];
    tree(doc.root_element(), 0, &mut rows, 0);
    let mut css = String::new();
    let mut scripts = vec![];
    let mut logs = vec![];
    let mut catalog = None;
    let opds = doc
        .select(&Selector::parse("link[type='application/atom+xml'][title*='OPDS']").unwrap())
        .next()
        .is_some();
    for n in doc
        .select(&Selector::parse("link,style,script").unwrap())
        .take(100)
    {
        match n.value().name() {
            "link" if !opds && n.attr("rel") == Some("stylesheet") => {
                if let Some(s) = n.attr("href").and_then(get) {
                    css.push_str(&s)
                }
            }
            "link"
                if n.attr("type") == Some("application/atom+xml")
                    && n.attr("title").unwrap_or("").contains("OPDS") =>
            {
                catalog = n.attr("href")
            }
            "style" => css.extend(n.text()),
            "script"
                if !opds
                    && matches!(
                        n.attr("type"),
                        None | Some("text/javascript" | "application/javascript" | "")
                    ) =>
            {
                let code = match n.attr("src") {
                    Some(path) => get(path).unwrap_or_default(),
                    None => n.text().collect(),
                };
                if code.len() < 160000 && scripts.len() < 12 {
                    let label = n
                        .attr("src")
                        .and_then(|path| url.join(path).ok())
                        .map(|u| u.path().to_owned())
                        .unwrap_or_else(|| format!("inline-{}.js", scripts.len() + 1));
                    scripts.push((label, code))
                } else {
                    logs.push("Пропущен большой JS".into())
                }
            }
            _ => {}
        }
    }
    if let Some(feed) = catalog.and_then(get) {
        let mut items = vec![];
        for item in feed.split("<entry>").skip(1).take(100) {
            let d = Html::parse_document(item);
            let title = d
                .select(&Selector::parse("title").unwrap())
                .next()
                .map(|t| t.text().collect::<String>());
            let link = d
                .select(&Selector::parse("link[type='text/html']").unwrap())
                .next()
                .and_then(|e| e.attr("href"));
            if let (Some(t), Some(u)) = (title, link) {
                items.push((t, u.to_owned()))
            }
        }
        if !items.is_empty() {
            scripts.clear();
            css.clear();
            scripts.push(("frost-opds.js".to_owned(),format!("document.body.replaceChildren();for(const [title,url] of {}){{let p=document.createElement('p'),a=document.createElement('a');a.textContent=title;a.href=url;p.append(a);document.body.append(p)}}",json!(items))));
            logs.push(format!("OPDS · {} книг", items.len()))
        }
    }
    let loc = json!({"href":url.as_str(),"origin":url.origin().ascii_serialization(),"pathname":url.path(),"search":url.query().unwrap_or("")});
    eval(c, include_str!("dom.js")).unwrap();
    eval(c, include_str!("graphics.js")).unwrap();
    eval(
        c,
        &format!(
            "init(JSON.parse({}),{loc})",
            json!(V::Array(rows).to_string())
        ),
    )
    .unwrap();
    for (label, s) in scripts {
        if let Err(err) = eval_named(c, &s, &label) {
            logs.push(format!("{label} · {err}"))
        }
    }
    if let Err(e)=eval(c,"document.dispatchEvent(new Event('DOMContentLoaded'));winEvents.dispatchEvent(new Event('load'))"){logs.push(e)}
    (css, logs)
}
fn limit(resource: libc::__rlimit_resource_t, value: u64) {
    unsafe {
        libc::setrlimit(
            resource,
            &libc::rlimit {
                rlim_cur: value,
                rlim_max: value,
            },
        );
    }
}
pub fn worker() {
    limit(libc::RLIMIT_AS, 512 * 1024 * 1024);
    limit(libc::RLIMIT_CORE, 0);
    let mut c = Context::default();
    c.runtime_limits_mut().set_loop_iteration_limit(100_000);
    c.runtime_limits_mut().set_recursion_limit(256);
    c.register_global_builtin_callable(
        JsString::from("__fragment"),
        1,
        NativeFunction::from_fn_ptr(fragment),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__request"),
        3,
        NativeFunction::from_fn_ptr(native),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__cookie"),
        1,
        NativeFunction::from_fn_ptr(cookie),
    )
    .unwrap();
    let mut css = String::new();
    let mut dark = false;
    let mut viewport = 1060;
    let mut socket = crate::ws::Socket::default();
    let mut previous = V::Null;
    let mut previous_title = V::Null;
    let mut stream = crate::stream::Stream::default();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        unsafe {
            libc::alarm(14);
        }
        let cmd: V = serde_json::from_str(&line).unwrap();
        let mut logs = vec![];
        if let Some(url) = cmd["url"].as_str() {
            viewport = cmd["viewport"].as_u64().unwrap_or(1060) as u32;
            dark = cmd["dark"].as_bool().unwrap_or(false);
            eval(&mut c, &format!("globalThis.__dark={dark}")).unwrap();
            let url = Url::parse(url).unwrap();
            NET.with_borrow_mut(|n| {
                *n = Some(Net {
                    base: url.clone(),
                    http: Easy::new(),
                    left: 16,
                    post: 0,
                    logs: vec![],
                })
            });
            (css, logs) = initialize(&url, cmd["html"].as_str().unwrap(), &mut c);
        } else {
            NET.with_borrow_mut(|n| {
                let n = n.as_mut().unwrap();
                n.post = if cmd["id"] == 0 { 0 } else { 2 };
                n.left = 12
            });
            let script = if cmd["id"] == 0 {
                format!(
                    "streamEvents({});socketEvents({});runTimers()",
                    json!(stream.drain()),
                    json!(socket.drain())
                )
            } else {
                format!("action({},{})", cmd["id"], cmd["fields"])
            };
            if let Err(e) = eval(&mut c, &script) {
                logs.push(e)
            }
        }
        let socket_spec:V=eval(&mut c,"JSON.stringify(liveSocket?[liveSocket.serial,liveSocket.url,liveSocket.out.splice(0)]:[])").ok().and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_default();
        if !NET.with_borrow(|n| socket.update(&n.as_ref().unwrap().base, &socket_spec)) {
            logs.push("WebSocket: соединение отклонено".into());
            let _=eval(&mut c,"if(liveSocket)socketEvents([[liveSocket.serial,'error'],[liveSocket.serial,'close']])");
        }
        let spec: V = eval(
            &mut c,
            "JSON.stringify(liveSource?[liveSource.serial,liveSource.url]:[])",
        )
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
        if !NET.with_borrow_mut(|n| {
            let n = n.as_mut().unwrap();
            stream.update(&spec, &n.base, &mut n.http)
        }) {
            logs.push("EventSource: соединение отклонено".into());
            let _ = eval(
                &mut c,
                "if(liveSource){const s=liveSource;s.close();s.dispatchEvent(new Event('error'))}",
            );
        }
        let mut snapshot: V = serde_json::from_str(&eval(&mut c, "snapshot()").unwrap()).unwrap();
        NET.with_borrow_mut(|n| logs.append(&mut n.as_mut().unwrap().logs));
        snapshot[2]
            .as_array_mut()
            .unwrap()
            .extend(logs.into_iter().map(V::String));
        if cmd["id"] == 0
            && snapshot[0] == previous_title
            && snapshot[1] == previous
            && snapshot[2] == json!([])
        {
            snapshot[1] = V::Null;
        } else {
            previous_title = snapshot[0].clone();
            previous = snapshot[1].clone();
            super::css::apply(&mut snapshot[1], &css, dark, viewport);
        }
        if std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{snapshot}\n")).is_err()
        {
            break;
        }
        unsafe {
            libc::alarm(0);
        }
    }
}
