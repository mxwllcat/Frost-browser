use crate::script_policy::{Mode, ScriptHeaders};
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

const RESOURCE_LIMIT: usize = 1024 * 1024;
struct Net {
    base: Url,
    http: Easy,
    left: u8,
    script_bytes: usize,
    styles: std::rc::Rc<Sheets>,
    static_only: bool,
    media: (bool, u32, bool),
    height: i32,
    post: u8,
    anonymous_posts: u8,
    media_action: Option<std::time::Instant>,
    logs: Vec<String>,
    capture: Option<usize>,
}
thread_local! {static NET:RefCell<Option<Net>>=const{RefCell::new(None)};}
fn response_preview(bytes: &[u8], budget: usize) -> (String, usize, bool) {
    use std::fmt::Write;
    let size = bytes.len().min(budget).min(192 * 1024);
    let slice = &bytes[..size];
    match std::str::from_utf8(slice) {
        Ok(text) if !text.contains('\0') => return (text.into(), size, false),
        Err(err) if err.error_len().is_none() && size < bytes.len() && !slice.contains(&0) => {
            let prefix = &slice[..err.valid_up_to()];
            return (
                std::str::from_utf8(prefix).unwrap().into(),
                prefix.len(),
                false,
            );
        }
        _ => {}
    }
    // Binary responses are rare in the worker. Hex keeps the line protocol UTF-8.
    let size = size.min(4096);
    let mut hex = String::with_capacity(size * 2);
    for byte in &bytes[..size] {
        write!(hex, "{byte:02x}").unwrap();
    }
    (hex, size, true)
}

#[test]
fn response_preview_keeps_binary_and_truncates_at_utf8_boundaries() {
    assert_eq!(
        response_preview(b"abc\x00\xff", 5),
        ("61626300ff".into(), 5, true)
    );
    assert_eq!(
        response_preview("abcЯ".as_bytes(), 4),
        ("abc".into(), 3, false)
    );
    assert_eq!(response_preview(&[255; 8192], 5000).1, 4096);
}
fn request(path: &str, method: &str, data: &str) -> Option<(u32, String)> {
    download(
        path,
        method,
        data.as_bytes(),
        Resource::Fetch,
        Mode::SameOrigin,
        &[],
    )
    .ok()
}
// Only internal script loads use this path. Page fetch() cannot change its policy.
pub(crate) fn script_source(path: &str) -> Result<String, String> {
    load_script(path, Mode::SameOrigin)
}
fn load_script(path: &str, mode: Mode) -> Result<String, String> {
    let (status, code) = download(path, "GET", b"", Resource::Script, mode, &[])?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    Ok(code)
}

// A small lookahead queue overlaps transfers with compilation. Only parser
// resources enter this queue. Run scripts in order after the responses arrive.
type FetchTask = std::thread::JoinHandle<(Result<String, String>, Vec<String>, usize)>;
thread_local! {
    static LOADER_THREAD:std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
struct Pipeline {
    base: Url,
    pending: std::collections::VecDeque<std::io::Result<FetchTask>>,
    waiting: std::collections::VecDeque<(String, Mode, Resource)>,
    capture: usize,
}
impl Pipeline {
    fn new(base: &Url) -> Self {
        let capture = NET.with_borrow_mut(|n| {
            n.as_mut().unwrap().capture.as_mut().map_or(0, |limit| {
                let reserved = *limit / 2;
                *limit -= reserved;
                reserved
            })
        });
        Self {
            base: base.clone(),
            pending: Default::default(),
            waiting: Default::default(),
            capture,
        }
    }
    fn enqueue(&mut self, code: &Script) {
        if let Script::External(path, mode) = code {
            self.waiting
                .push_back((path.clone(), *mode, Resource::Script));
        }
    }
    fn fill(&mut self) {
        while self.pending.len() < 3 {
            let Some((path, mode, kind)) = self.waiting.pop_front() else {
                break;
            };
            let base = self.base.clone();
            let credit = self.capture.min(96 * 1024);
            self.capture -= credit;
            self.pending.push_back(
                std::thread::Builder::new()
                    .name("glacier-loader".into())
                    .spawn(move || {
                        LOADER_THREAD.set(true);
                        NET.with_borrow_mut(|net| {
                            *net = Some(Net::new(base, false, (credit > 0).then_some(credit)))
                        });
                        let result = match kind {
                            Resource::Style => download(&path, "GET", b"", kind, mode, &[])
                                .and_then(|(code, text)| {
                                    if code == 200 {
                                        Ok(text)
                                    } else {
                                        Err(format!("HTTP {code}"))
                                    }
                                }),
                            _ => load_script(&path, mode),
                        };
                        let net = NET.take().unwrap();
                        (result, net.logs, net.script_bytes)
                    }),
            );
        }
    }
    fn take(&mut self) -> Result<String, String> {
        let job = self.pending.pop_front().expect("queued external resource");
        let outcome = job
            .map_err(|e| e.to_string())
            .and_then(|task| task.join().map_err(|_| "Ошибка загрузчика".to_owned()));
        self.fill();
        let (body, mut logs, count) = outcome?;
        NET.with_borrow_mut(|net| {
            let net = net.as_mut().unwrap();
            net.logs.append(&mut logs);
            net.script_bytes += count;
        });
        body
    }
}
impl Net {
    // Background requests get a small per-document allowance. Keep them on
    // fresh public-only handles, separate from gesture-bound profile requests.
    fn allow_anonymous_post(&self, url: &Url, method: &str, resource: Resource) -> bool {
        method == "POST"
            && resource == Resource::Fetch
            && self.post == 0
            && self.anonymous_posts > 0
            && self.base.origin() == url.origin()
            && Mode::Anonymous.permits_request(&self.base, url)
    }

    fn new(base: Url, static_only: bool, capture: Option<usize>) -> Self {
        Self {
            base,
            http: Easy::new(),
            left: 32,
            script_bytes: 0,
            styles: Default::default(),
            static_only,
            media: (false, 1060, true),
            height: 600,
            post: 0,
            anonymous_posts: 2,
            media_action: None,
            logs: vec![],
            capture,
        }
    }
}
enum Script {
    External(String, Mode),
    Inline(String),
}
impl Script {
    fn load(self, queue: &mut Pipeline) -> Result<String, String> {
        match self {
            Self::External(..) => queue.take(),
            Self::Inline(code) => Ok(code),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Resource {
    Fetch,
    Script,
    Style,
}
fn download(
    path: &str,
    method: &str,
    data: &[u8],
    resource: Resource,
    mode: Mode,
    fields: &[(String, String)],
) -> Result<(u32, String), String> {
    transfer(path, method, data, resource, mode, fields).map(|(code, bytes, _)| {
        (
            code,
            String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        )
    })
}
// Allow only a single byte range without preflight. Never pass arbitrary
// headers or cookies through the public, anonymous curl handle.
fn single_range(value: &str) -> bool {
    let Some((start, end)) = value.strip_prefix("bytes=").and_then(|v| v.split_once('-')) else {
        return false;
    };
    let Ok(start) = start.parse::<u64>() else {
        return false;
    };
    value.bytes().all(|c| c != b'+')
        && (end.is_empty() || end.parse::<u64>().is_ok_and(|n| n >= start))
}
fn simple_field(name: &str, value: &str) -> bool {
    if value.len() > 128 {
        return false;
    }
    let safe = || {
        !value
            .bytes()
            .any(|b| b.is_ascii_control() || b"\"():<>?@[\\]{}`".contains(&b))
    };
    match name {
        "range" => single_range(value),
        "accept" => safe(),
        "accept-language" => value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b)),
        "content-type" => {
            safe()
                && matches!(
                    value
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase()
                        .as_str(),
                    "text/plain" | "multipart/form-data" | "application/x-www-form-urlencoded"
                )
        }
        _ => false,
    }
}
#[test]
fn startup_post_is_limited_to_public_https_fetches_on_the_document_origin() {
    let base = Url::parse("https://example.org/").unwrap();
    let mut net = Net::new(base.clone(), false, None);
    assert!(net.allow_anonymous_post(&base, "POST", Resource::Fetch));
    assert!(!net.allow_anonymous_post(&base, "GET", Resource::Fetch));
    assert!(!net.allow_anonymous_post(&base, "POST", Resource::Script));
    let other = Url::parse("https://other.example.org/").unwrap();
    assert!(!net.allow_anonymous_post(&other, "POST", Resource::Fetch));
    for origin in [
        "http://example.org/",
        "https://127.0.0.1/",
        "https://app.local/",
    ] {
        let local = Net::new(Url::parse(origin).unwrap(), false, None);
        assert!(!local.allow_anonymous_post(&local.base, "POST", Resource::Fetch));
    }
    net.post = 1;
    assert!(!net.allow_anonymous_post(&base, "POST", Resource::Fetch));
    net.post = 0;
    net.anonymous_posts = 0;
    assert!(!net.allow_anonymous_post(&base, "POST", Resource::Fetch));
}

#[test]
fn cors_simple_headers_are_narrow() {
    assert!(simple_field("range", "bytes=0-65535"));
    assert!(simple_field("range", "bytes=10-"));
    for range in ["bytes=-2", "bytes=9-1", "bytes=0-1,4-5", "bytes=+1-3"] {
        assert!(!simple_field("range", range));
    }
    assert!(!simple_field("content-type", "application/json"));
    assert!(simple_field("content-type", "text/plain; charset=UTF-8"));
    assert!(!simple_field("x-debug", "hello"));
}

#[test]
fn tunnel_routes_reject_nonpublic_targets_before_connect() {
    unsafe extern "C" {
        fn frost_public_route(url: *const libc::c_char) -> *mut libc::c_char;
        fn g_free(data: *mut libc::c_void);
    }
    for url in [
        c"http://8.8.8.8/",
        c"https://8.8.8.8:8080/",
        c"https://user@8.8.8.8/",
        c"https://0.0.0.0/",
        c"https://127.0.0.1/",
        c"https://[::1]/",
        c"https://[::ffff:127.0.0.1]/",
        c"https://10.1.2.3/",
        c"https://172.20.1.2/",
        c"https://192.168.1.2/",
        c"https://169.254.169.254/",
        c"https://100.64.1.2/",
        c"https://198.18.0.1/",
        c"https://224.0.0.1/",
    ] {
        assert!(
            unsafe { frost_public_route(url.as_ptr()) }.is_null(),
            "{url:?}"
        );
    }
    // A numeric literal tests routing without opening a socket or using DNS.
    unsafe {
        let rule = frost_public_route(c"https://8.8.8.8:443/path".as_ptr());
        assert!(!rule.is_null());
        let target = std::ffi::CStr::from_ptr(rule).to_owned();
        g_free(rule.cast());
        assert_eq!(target.as_c_str(), c":443:8.8.8.8:443");
    }
}

// CURLOPT_CONNECT_TO borrows its list for the entire transfer, including
// the optional CORS preflight. Drop the isolated curl handle first.
struct PublicRoute(*mut libc::c_void);
impl Drop for PublicRoute {
    fn drop(&mut self) {
        unsafe extern "C" {
            fn curl_slist_free_all(list: *mut libc::c_void);
        }
        unsafe { curl_slist_free_all(self.0) }
    }
}

// The public peer check runs before the HTTP request. A private proxy
// can also be the peer, so distinguish this case from a server response.
fn public_transfer_error(error: curl::Error) -> String {
    if error.is_aborted_by_callback() {
        "Frost отклонил адрес соединения до отправки HTTP-запроса. Проверьте публичность адреса назначения и поддержку HTTPS-туннеля настроенным прокси.".into()
    } else {
        error.to_string()
    }
}

fn preflight(
    h: &mut Easy,
    origin: &str,
    mode: Mode,
    method: &str,
    fields: &[String],
) -> Result<(), String> {
    let mut list = crate::default_headers();
    for line in [
        format!("Origin: {origin}"),
        format!("Access-Control-Request-Method: {method}"),
        format!("Access-Control-Request-Headers: {}", fields.join(", ")),
    ] {
        list.append(&line).map_err(|e| e.to_string())?;
    }
    h.custom_request("OPTIONS").map_err(|e| e.to_string())?;
    h.http_headers(list).map_err(|e| e.to_string())?;
    let mut response = ScriptHeaders::default();
    {
        let mut tr = h.transfer();
        tr.header_function(|line| response.read(line))
            .map_err(|e| e.to_string())?;
        tr.write_function(|chunk| Ok(chunk.len()))
            .map_err(|e| e.to_string())?;
        let _pause = ExecutionGuard::pause();
        tr.perform().map_err(public_transfer_error)?;
    }
    if !(200..300).contains(&h.response_code().unwrap_or_default())
        || !response.permits_preflight(origin, mode, method, fields)
    {
        return Err("CORS preflight denied".into());
    }
    h.custom_request(method).map_err(|e| e.to_string())
}
type TransferResult = Result<(u32, Vec<u8>, Vec<(String, String)>), String>;
fn transfer(
    path: &str,
    method: &str,
    data: &[u8],
    resource: Resource,
    mode: Mode,
    fields: &[(String, String)],
) -> TransferResult {
    NET.with_borrow_mut(|n| {
        let n = n.as_mut().ok_or("Нет документа")?;
        let url = n.base.join(path).map_err(|_| "Некорректный URL")?;
        // A player can fetch the first segment before it attaches its
        // MediaSource. A media gesture covers that first batch as well.
        let limit = (resource == Resource::Fetch).then(|| {
            if crate::mse::active()
                || n.media_action
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
            {
                8 * RESOURCE_LIMIT
            } else {
                RESOURCE_LIMIT
            }
        });
        if limit.is_some() && n.left == 0 {
            return Err("Исчерпан лимит сетевых запросов".into());
        }
        let external = url.origin() != n.base.origin();
        if external && method == "GET" && !data.is_empty() {
            return Err("GET body not supported".into());
        }
        if external
            && (!(method == "GET"
                || (method == "POST"
                    && resource == Resource::Fetch
                    && matches!(mode, Mode::Anonymous | Mode::Include)))
                || !mode.permits_request(&n.base, &url))
        {
            return Err(format!(
                "Запрос запрещён политикой одного источника (документ {}, ресурс {})",
                n.base.origin().ascii_serialization(),
                url.origin().ascii_serialization()
            ));
        }
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || data.len() > 65536
        {
            return Err("Запрос запрещён: проверьте источник и параметры".into());
        }
        if limit.is_some() {
            n.left -= 1;
        }
        // curl_easy_reset preserves cookies. Never reuse the document handle for another origin.
        let anonymous_post = n.allow_anonymous_post(&url, method, resource);
        let mut route = PublicRoute(std::ptr::null_mut());
        let mut isolated = (external || anonymous_post).then(Easy::new);
        let h = isolated.as_mut().unwrap_or(&mut n.http);
        h.reset();
        h.url(url.as_str()).map_err(|e| e.to_string())?;
        let before = if external || anonymous_post {
            unsafe extern "C" {
                fn frost_public_script(h: *mut libc::c_void, route: *mut *mut libc::c_void) -> i32;
            }
            let code = unsafe { frost_public_script(h.raw().cast(), &mut route.0) };
            if code != 0 {
                let reason = curl::Error::new(code as _);
                return Err(format!(
                    "Не удалось проверить адрес внешнего ресурса: {reason}"
                ));
            }
            None
        } else {
            h.cookie_file("").map_err(|e| e.to_string())?;
            crate::profile::load(&n.base, h);
            Some(crate::profile::current(h))
        };
        // A fresh third-party connection may spend most of a short
        // fetch timeout in the TLS handshake. Keep the script deadline.
        let timeout = if resource != Resource::Fetch {
            14
        } else if external {
            8
        } else {
            4
        };
        h.timeout(Duration::from_secs(timeout))
            .map_err(|e| e.to_string())?;
        h.useragent("Frost/0.1").map_err(|e| e.to_string())?;
        h.accept_encoding("").map_err(|e| e.to_string())?;
        // A page may override Accept-Language. Avoid two conflicting
        // values when the caller provides its own language preferences.
        let mut headers = if fields
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("accept-language"))
        {
            List::new()
        } else {
            crate::default_headers()
        };
        let mut has_type = false;
        let origin = n.base.origin().ascii_serialization();
        let mut non_simple = Vec::new();
        if external && matches!(mode, Mode::Anonymous | Mode::Include) {
            headers
                .append(&format!("Origin: {origin}"))
                .map_err(|e| e.to_string())?;
        }
        for (name, value) in fields {
            let key = name.to_ascii_lowercase();
            if !matches!(
                key.as_str(),
                "content-type" | "content-encoding" | "accept" | "accept-language" | "range"
            ) && !key.starts_with("x-")
            {
                continue;
            }
            if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || value.bytes().any(|b| b.is_ascii_control())
            {
                return Err("Invalid HTTP header".into());
            }
            if external && !simple_field(&key, value) {
                non_simple.push(key.clone());
            }
            has_type |= key == "content-type";
            headers
                .append(&format!("{key}: {value}"))
                .map_err(|e| e.to_string())?;
        }
        match method {
            "GET" => {}
            "HEAD" if !external => h.nobody(true).map_err(|e| e.to_string())?,
            "POST" if external || anonymous_post || n.post > 0 => {
                if anonymous_post {
                    n.anonymous_posts -= 1;
                } else if !external {
                    n.post -= 1;
                }
                if !has_type {
                    // Binary bodies have no implicit MIME type. An empty
                    // header suppresses curl's form-encoded default.
                    headers
                        .append(if external {
                            "Content-Type:"
                        } else {
                            "Content-Type: application/json"
                        })
                        .map_err(|e| e.to_string())?;
                }
                if !external {
                    headers
                        .append(&format!("Origin: {origin}"))
                        .map_err(|e| e.to_string())?;
                }
            }
            _ => return Err("Метод запрещён".into()),
        }
        if !non_simple.is_empty() {
            non_simple.sort_unstable();
            non_simple.dedup();
            preflight(h, &origin, mode, method, &non_simple)?;
        }
        if method == "POST" {
            h.post_fields_copy(data).map_err(|e| e.to_string())?;
        }
        h.http_headers(headers).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        let mut failure = None;
        unsafe extern "C" {
            fn g_get_monotonic_time() -> i64;
            fn frost_http_version(h: *mut libc::c_void) -> libc::c_long;
        }
        let start = unsafe { g_get_monotonic_time() };
        let mut headers = ScriptHeaders::default();
        let mut visible = Vec::new();
        let result = {
            let mut tr = h.transfer();
            if external || resource == Resource::Fetch {
                tr.header_function(|line| {
                    if line.starts_with(b"HTTP/") {
                        visible.clear();
                    }
                    if resource == Resource::Fetch
                        && visible.len() < 64
                        && line.len() < 4096
                        && !headers.complete()
                    {
                        if let Some((key, value)) = std::str::from_utf8(line)
                            .ok()
                            .and_then(|v| v.split_once(':'))
                        {
                            let name = key.to_ascii_lowercase();
                            if matches!(
                                name.as_str(),
                                "content-type"
                                    | "content-language"
                                    | "content-length"
                                    | "cache-control"
                                    | "expires"
                                    | "last-modified"
                                    | "pragma"
                            ) || (!external
                                && matches!(
                                    name.as_str(),
                                    "content-range"
                                        | "accept-ranges"
                                        | "etag"
                                        | "date"
                                        | "content-encoding"
                                ))
                            {
                                visible.push((name, value.trim().to_owned()));
                            }
                        }
                    }
                    headers.read(line)
                })
                .map_err(|e| e.to_string())?;
            }
            tr.write_function(|chunk| {
                if limit.is_some_and(|max| chunk.len() > max.saturating_sub(bytes.len())) {
                    failure = Some("Превышен размер ответа fetch");
                    return Ok(0);
                }
                if bytes.try_reserve(chunk.len()).is_err() {
                    failure = Some("Недостаточно памяти для ответа");
                    return Ok(0);
                }
                bytes.extend_from_slice(chunk);
                Ok(chunk.len())
            })
            .map_err(|e| e.to_string())?;
            let _pause = ExecutionGuard::pause();
            tr.perform()
        };
        // An anonymous request has a fresh handle, no credentials or redirects,
        // and must pass CORS before its body can reach script or the journal.
        if external
            && resource == Resource::Fetch
            && result.is_ok()
            && !headers.allows_fetch(&origin, mode)
        {
            n.logs.push(format!(
                "{method} {} · HTTP {} · CORS blocked",
                url.path(),
                h.response_code().unwrap_or_default()
            ));
            return Err("CORS blocked".into());
        }
        if let Some(budget) = &mut n.capture {
            let end = unsafe { g_get_monotonic_time() };
            let version = unsafe { frost_http_version(h.raw().cast()) };
            let (response, size, binary) = response_preview(&bytes, *budget);
            *budget -= size;
            let item = json!([
                url.as_str(),
                method,
                h.response_code().unwrap_or(0),
                version,
                start,
                end,
                response,
                bytes.len(),
                binary
            ]);
            println!("@net {item}");
        }
        if let Some(message) = failure {
            return Err(message.into());
        }
        result.map_err(|e| {
            if external || anonymous_post {
                public_transfer_error(e)
            } else {
                e.to_string()
            }
        })?;
        if let Some(before) = before {
            crate::profile::save(&n.base, &before, crate::profile::current(h));
        }
        let status = h.response_code().map_err(|e| e.to_string())?;
        if trace_js() && resource == Resource::Fetch && method == "POST" {
            if !bytes.is_empty()
                && bytes.len() <= 256
                && std::env::var_os("FROST_LOCAL_DIAG").is_some()
            {
                eprintln!(
                    "short reply metadata {} B {:02x?}",
                    bytes.len(),
                    &bytes[..bytes.len().min(12)]
                );
                let labels = bytes
                    .split(|x| !x.is_ascii_alphabetic() && *x != b'_' && *x != b' ')
                    .filter(|v| v.len() >= 4 && v.len() <= 58)
                    .filter_map(|v| std::str::from_utf8(v).ok())
                    .filter(|s| s.contains(' ') || s.contains('_') && s.to_ascii_uppercase() == *s)
                    .collect::<Vec<_>>();
                eprintln!("short reply labels {labels:?}");
            }
            let mime = h.content_type().ok().flatten().unwrap_or_default();
            let elapsed = unsafe { g_get_monotonic_time() } - start;
            eprintln!(
                "Glacier POST · upload {} B · response {status} {} B · {:.1} ms · {:?}",
                data.len(),
                bytes.len(),
                elapsed as f64 / 1000.,
                mime.split(';').next().unwrap_or_default()
            );
        }
        if resource == Resource::Script {
            n.script_bytes += bytes.len();
        }
        n.logs.push(format!(
            "{method} {}  {status}  {} B",
            url.path(),
            bytes.len()
        ));
        if external
            && resource == Resource::Script
            && status == 200
            && !headers.permits(mode, &n.base.origin().ascii_serialization())
        {
            return Err(format!(
                "Внешний JS с {} отклонён (проверьте MIME, CORP и CORS)",
                url.origin().ascii_serialization()
            ));
        }
        Ok((status, bytes, visible))
    })
}
fn match_media(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let Some(query) = args.first().and_then(JsValue::as_string) else {
        return Ok(false.into());
    };
    let text = query.to_std_string_escaped();
    let result = NET.with_borrow(|net| {
        net.as_ref().is_some_and(|net| {
            let (dark, width, motion) = net.media;
            super::css::media(&text, dark, width, motion)
        })
    });
    Ok(result.into())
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
// Bulk UTF-8 conversion avoids building a Boa string one code point at
// a time. Borrow the backing store only for this synchronous call.
fn response_text(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    use boa_engine::object::builtins::JsArrayBuffer;
    let Some(buffer) = args
        .first()
        .and_then(JsValue::as_object)
        .and_then(|o| JsArrayBuffer::from_object(o).ok())
    else {
        return Ok(JsValue::undefined());
    };
    let Some(bytes) = buffer.data() else {
        return Ok(JsValue::undefined());
    };
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes));
    Ok(JsString::from(text.as_ref()).into())
}
fn native(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    use boa_engine::object::builtins::JsArrayBuffer;
    let string = |i: usize| args.get(i)?.as_string().map(|s| s.to_std_string_escaped());
    // A GET may wait for a fresh per-tick allowance. Never defer a POST
    // beyond its user gesture, or turn a policy denial into a retry.
    if args.get(5).and_then(JsValue::as_boolean) == Some(true)
        && string(1).as_deref() == Some("GET")
        && NET.with_borrow(|n| n.as_ref().is_some_and(|net| net.left == 0))
    {
        return Ok(JsValue::null());
    }
    let r = (|| {
        let path = string(0)?;
        let method = string(1)?;
        let data = if let Some(text) = string(2) {
            text.into_bytes()
        } else {
            let buffer = JsArrayBuffer::from_object(args.get(2)?.as_object()?).ok()?;
            let bytes = buffer.data()?;
            if bytes.len() > 65536 {
                return None;
            }
            bytes.to_vec()
        };
        let raw = string(4).unwrap_or_else(|| "[]".into());
        if raw.len() > 32768 {
            return None;
        }
        let fields: Vec<(String, String)> = serde_json::from_str(&raw).ok()?;
        let mode = match string(3).as_deref() {
            Some("cors") => Mode::Anonymous,
            Some("include") => Mode::Include,
            _ => Mode::SameOrigin,
        };
        transfer(&path, &method, &data, Resource::Fetch, mode, &fields)
            .inspect_err(|err| {
                if trace_js() {
                    let label = path.split(['?', '#']).next().unwrap_or_default();
                    eprintln!("Glacier request rejected {method:?} {label:?} {err:?}");
                }
            })
            .ok()
    })();
    let Some((status, bytes, headers)) = r else {
        return Ok(JsValue::undefined());
    };
    let body = boa_engine::object::builtins::JsUint8Array::from_iter(bytes, ctx)?;
    let result = boa_engine::object::builtins::JsArray::from_iter(
        [
            JsValue::from(status),
            body.into(),
            JsString::from(json!(headers).to_string()).into(),
        ],
        ctx,
    );
    Ok(result.into())
}
fn get(path: &str) -> Option<String> {
    request(path, "GET", "").filter(|p| p.0 == 200).map(|p| p.1)
}
fn url_api(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    use url::{form_urlencoded, quirks as q};
    let text = |i: usize| {
        args.get(i)
            .and_then(|v| v.as_string())
            .map(|s| s.to_std_string_escaped())
    };
    let Some(input) = text(0) else {
        return Ok(JsValue::null());
    };
    let op = text(1).unwrap_or_default();
    let value = text(2).unwrap_or_default();
    if op == "decode" {
        let pairs = form_urlencoded::parse(input.as_bytes()).collect::<Vec<_>>();
        return Ok(JsString::from(json!(pairs).to_string()).into());
    }
    if op == "encode" {
        let pairs = serde_json::from_str::<Vec<(String, String)>>(&input).unwrap_or_default();
        return Ok(JsString::from(
            form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish(),
        )
        .into());
    }
    let parsed = if op == "base" {
        Url::parse(&value).and_then(|u| u.join(&input))
    } else {
        Url::parse(&input)
    };
    let Ok(mut u) = parsed else {
        return Ok(JsValue::null());
    };
    match op.as_str() {
        "protocol" => {
            let _ = q::set_protocol(&mut u, &value);
        }
        "username" => {
            let _ = q::set_username(&mut u, &value);
        }
        "password" => {
            let _ = q::set_password(&mut u, &value);
        }
        "host" => {
            let _ = q::set_host(&mut u, &value);
        }
        "hostname" => {
            let _ = q::set_hostname(&mut u, &value);
        }
        "port" => {
            let _ = q::set_port(&mut u, &value);
        }
        "pathname" => q::set_pathname(&mut u, &value),
        "hash" => q::set_hash(&mut u, &value),
        "search" => q::set_search(&mut u, &value),
        _ => {}
    }
    Ok(JsString::from(json!({"href":u.as_str(),"protocol":q::protocol(&u),"origin":q::origin(&u),
        "host":q::host(&u),"hostname":q::hostname(&u),"port":q::port(&u),"pathname":q::pathname(&u),
        "username":q::username(&u),"password":q::password(&u),"hash":q::hash(&u),"search":q::search(&u)}).to_string()).into())
}
fn absolute_url(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let path = args
        .first()
        .and_then(|v| v.as_string())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    let url = NET.with_borrow(|n| n.as_ref()?.base.join(&path).ok());
    Ok(JsString::from(url.as_ref().map(Url::as_str).unwrap_or(&path)).into())
}
fn fragment(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let html = args
        .first()
        .and_then(|a| a.as_string())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    let doc = Html::parse_fragment(&html);
    let mut rows = Vec::new();
    for n in doc.root_element().children() {
        if let Some(t) = n.value().as_text() {
            rows.push((0, "#text", Default::default(), &**t))
        } else if let Some(comment) = n.value().as_comment() {
            rows.push((0, "#comment", Default::default(), &**comment))
        } else if let Some(e) = ElementRef::wrap(n) {
            tree(e, 0, &mut rows, 0)
        }
    }
    Ok(JsString::from(serde_json::to_string(&rows).unwrap()).into())
}
fn script_kind(e: ElementRef<'_>) -> Option<&'static str> {
    let kind = e.attr("type").unwrap_or("").trim().to_ascii_lowercase();
    match kind.as_str() {
        "module" => Some("module"),
        ""
        | "text/javascript"
        | "application/javascript"
        | "text/ecmascript"
        | "application/ecmascript"
        | "application/x-javascript" => Some("classic"),
        _ => None,
    }
}
// Borrow text and attributes until serialization instead of allocating a
// serde_json::Value for each field of every node.
type Row<'a> = (
    usize,
    &'a str,
    std::collections::BTreeMap<&'a str, &'a str>,
    &'a str,
);
fn tree<'a>(e: ElementRef<'a>, parent: usize, rows: &mut Vec<Row<'a>>, depth: usize) {
    if depth > 96 || rows.len() > 16000 {
        return;
    }
    let tag = e.value().name();
    if matches!(tag, "iframe" | "noscript") {
        return;
    }
    let attrs = e
        .value()
        .attrs()
        .filter(|(_, v)| v.len() < 4096)
        .collect::<std::collections::BTreeMap<_, _>>();
    rows.push((parent, tag, attrs, ""));
    // Preserve script identity and attributes without duplicating large JS sources.
    if tag == "script" && script_kind(e).is_some() {
        return;
    }
    let id = rows.len();
    // html5ever puts template contents under a fragment, outside the live tree.
    let children = if tag == "template" {
        e.first_child()
            .filter(|n| n.value().is_fragment())
            .map(|n| n.children())
            .unwrap_or_else(|| e.children())
    } else {
        e.children()
    };
    for child in children {
        if let Some(t) = child.value().as_text() {
            rows.push((id, "#text", Default::default(), &**t))
        } else if let Some(comment) = child.value().as_comment() {
            rows.push((id, "#comment", Default::default(), &**comment))
        } else if let Some(c) = ElementRef::wrap(child) {
            tree(c, id, rows, depth + 1)
        }
    }
}
// Only running page code and its jobs can spin indefinitely. Parsing and I/O
// must not consume the execution watchdog for the entire document.
pub(crate) struct ExecutionGuard(Option<u32>);
impl ExecutionGuard {
    pub fn arm() -> Self {
        Self(Some(unsafe { libc::alarm(14) }))
    }
    fn for_callback() -> Self {
        // A callback can synchronously hydrate and measure a large document.
        // Bound its work separately from loading classic scripts and the
        // subsequent promise checkpoint.
        Self(Some(unsafe { libc::alarm(44) }))
    }
    fn for_jobs() -> Self {
        Self(Some(unsafe { libc::alarm(35) }))
    }
    pub fn pause() -> Self {
        // alarm(2) is process-wide. Speculative HTTP must never disarm the
        // script watchdog on the page thread.
        Self((!LOADER_THREAD.get()).then(|| unsafe { libc::alarm(0) }))
    }
}
impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            unsafe {
                libc::alarm(previous);
            }
        }
    }
}

fn trace_js() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("FROST_TRACE_JS").is_some())
}

fn eval(c: &mut Context, src: &str) -> Result<String, String> {
    eval_named(c, src, "frost-runtime.js")
}
fn eval_named(c: &mut Context, src: &str, name: &str) -> Result<String, String> {
    evaluate_task(c, src, name, ExecutionGuard::arm)
}

fn eval_callback(c: &mut Context, src: &str) -> Result<String, String> {
    evaluate_task(c, src, "frost-runtime.js", ExecutionGuard::for_callback)
}

fn evaluate_task(
    c: &mut Context,
    src: &str,
    name: &str,
    arm: fn() -> ExecutionGuard,
) -> Result<String, String> {
    let started = std::time::Instant::now();
    if trace_js() {
        if src.starts_with("runTimer(") {
            eprintln!("Glacier task {src:?}");
        } else if name != "frost-runtime.js" {
            eprintln!("Glacier script {name:?} ({} bytes)", src.len());
        }
    }
    let report = |stage, error: boa_engine::JsError, c: &Context| {
        diagnostics::exception(stage, name, &error, c);
        error.to_string()
    };
    let script = boa_engine::Script::parse(
        Source::from_bytes(src).with_path(std::path::Path::new(name)),
        None,
        c,
    )
    .map_err(|e| report("parse", e, c))?;
    script.codeblock(c).map_err(|e| report("compile", e, c))?;
    let guard = arm();
    let v = script.evaluate(c).map_err(|e| report("execute", e, c))?;
    // The global bindings and active closures own their code blocks. Release
    // the script handle before the promise queue starts allocating more data.
    drop(script);
    // Checkpoint the pending promises after the synchronous turn.
    // Both phases have a watchdog, including a self-rescheduling queue.
    drop(guard);
    let _jobs = ExecutionGuard::for_jobs();
    c.run_jobs().map_err(|e| report("microtasks", e, c))?;
    if trace_js() && started.elapsed().as_millis() >= 50 {
        eprintln!("Glacier slow task {name:?} {:?}", started.elapsed());
    }
    Ok(v.as_string()
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default())
}
type Sheets = std::cell::RefCell<std::collections::HashMap<String, String>>;
fn load_stylesheet(href: &str, css: &Sheets) {
    if href.is_empty() || css.borrow().contains_key(href) {
        return;
    }
    if NET.with_borrow(|n| n.as_ref().is_none_or(|net| net.static_only)) {
        return;
    }
    let result = download(href, "GET", b"", Resource::Style, Mode::SameOrigin, &[]);
    let text = match result {
        Ok((200, text)) => text,
        other => {
            let reason = match other {
                Ok((status, _)) => format!("HTTP {status}"),
                Err(e) => e,
            };
            NET.with_borrow_mut(|n| {
                if let Some(net) = n {
                    let path = net
                        .base
                        .join(href)
                        .map(|u| u.path().to_owned())
                        .unwrap_or_default();
                    net.logs.push(format!("CSS · {path} · {reason}"));
                }
            });
            String::new()
        }
    };
    css.borrow_mut().insert(href.into(), text);
}
fn sheet_rules(css: &Sheets, sheets: &V) -> String {
    let mut rules = String::new();
    for sheet in sheets.as_array().into_iter().flatten() {
        if let Some(href) = sheet["href"].as_str() {
            load_stylesheet(href, css)
        }
        let css = css.borrow();
        let text = sheet
            .as_str()
            .or_else(|| css.get(sheet["href"].as_str()?).map(String::as_str));
        if let Some(text) = text {
            rules.push_str(text);
            rules.push('\n');
        }
    }
    rules
}
fn computed(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let data = args
        .first()
        .and_then(|v| v.as_string())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    let Ok((mut rows, sheets)) = serde_json::from_str::<(V, V)>(&data) else {
        return Ok(JsString::from("[]").into());
    };
    let Some(path) = rows.as_array() else {
        return Ok(JsString::from("[]").into());
    };
    if args.get(1).is_some_and(|v| v.as_boolean() == Some(true)) {
        if path.len() > 16000
            || path
                .iter()
                .enumerate()
                .any(|(i, r)| !r[2].is_object() || r[0].as_u64().is_none_or(|p| p > i as u64))
        {
            return Ok(JsString::from("[]").into());
        }
        let state = NET.with_borrow(|state| {
            state
                .as_ref()
                .map(|n| (n.styles.clone(), n.media, n.height))
        });
        if let Some((styles, (dark, width, motion), height)) = state {
            super::css::apply_document(
                &mut rows,
                &sheet_rules(&styles, &sheets),
                dark,
                width,
                motion,
                &sheets[0]["root"],
            );
            let rows = rows.as_array().unwrap();
            let rects = crate::layout::rectangles(rows, width.min(8192) as i32, height);
            let metrics: Vec<_> = rows
                .iter()
                .zip(rects)
                .filter_map(|(r, rect)| {
                    Some((
                        r[2]["data-frost"].as_str()?,
                        r[2]["style"].as_str().unwrap_or(""),
                        rect,
                    ))
                })
                .collect();
            return Ok(JsString::from(json!(metrics).to_string()).into());
        }
    }
    if path
        .iter()
        .enumerate()
        .any(|(i, r)| r[0].as_u64() != Some(i as u64) || !r[2].is_object())
    {
        return Ok(JsString::from("[]").into());
    }
    if let Some((styles, (dark, width, motion))) =
        NET.with_borrow(|state| state.as_ref().map(|n| (n.styles.clone(), n.media)))
    {
        super::css::apply(
            &mut rows,
            &sheet_rules(&styles, &sheets),
            dark,
            width,
            motion,
        );
    }
    let values: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[2]["style"].as_str().unwrap_or(""))
        .collect();
    Ok(JsString::from(json!(values).to_string()).into())
}
struct Document {
    encoded: String,
    css: Sheets,
    queue: Pipeline,
    styles: Vec<String>,
    scripts: Vec<(String, Script, usize)>,
    modules: Vec<(Option<String>, Script)>,
    inline_bytes: usize,
    catalog: Option<String>,
    opds: bool,
}

fn prepare(url: &Url, src: String, static_only: bool, mut queue: Pipeline) -> Document {
    let doc = Html::parse_document(&src);
    drop(src);
    let mut rows = vec![];
    tree(doc.root_element(), 0, &mut rows, 0);
    let mut css = Sheets::default();
    let mut styles = vec![];
    let mut scripts = vec![];
    let mut modules = vec![];
    let mut inline_bytes = 0;
    let mut script_count = 0;
    let mut script_index = 0;

    let mut catalog = None;
    let opds = doc
        .select(&Selector::parse("link[type='application/atom+xml'][title*='OPDS']").unwrap())
        .next()
        .is_some();
    for n in doc.select(&Selector::parse("link,style,script").unwrap()) {
        if static_only {
            break;
        }
        if n.ancestors().any(|a| a.value().is_fragment()) {
            continue;
        }
        if n.value().name() == "script" {
            script_index += 1;
        }
        match n.value().name() {
            "link"
                if !opds
                    && n.attr("rel")
                        .is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"))
                    && n.attr("disabled").is_none() =>
            {
                if let Some(href) = n.attr("href") {
                    if !href.is_empty() && !css.get_mut().contains_key(href) {
                        css.get_mut().insert(href.into(), String::new());
                        styles.push(href.to_owned());
                        queue.waiting.push_back((
                            href.to_owned(),
                            Mode::SameOrigin,
                            Resource::Style,
                        ));
                        queue.fill();
                    }
                }
            }
            "link"
                if n.attr("type") == Some("application/atom+xml")
                    && n.attr("title").unwrap_or("").contains("OPDS") =>
            {
                catalog = n.attr("href").map(str::to_owned)
            }
            "script" if !opds && script_kind(n).is_some() => {
                script_count += 1;
                let label = n
                    .attr("src")
                    .map(|path| {
                        url.join(path)
                            .map(|u| u.path().chars().take(200).collect())
                            .unwrap_or_else(|_| "неверный URL".into())
                    })
                    .unwrap_or_else(|| format!("inline-{script_count}.js"));
                let code = match n.attr("src") {
                    Some(src) => Script::External(
                        src.to_owned(),
                        if script_kind(n) == Some("module") {
                            Mode::SameOrigin
                        } else {
                            Mode::classic(n.attr("crossorigin"), n.attr("integrity").is_some())
                        },
                    ),
                    None => {
                        let text: String = n.text().collect();
                        inline_bytes += text.len();
                        Script::Inline(text)
                    }
                };
                if script_kind(n) == Some("module") {
                    let name = n
                        .attr("src")
                        .and_then(|p| url.join(p).ok())
                        .map(|u| u.to_string());
                    modules.push((name, code));
                } else {
                    scripts.push((label, code, script_index));
                }
            }
            _ => {}
        }
    }
    let encoded = serde_json::to_string(&rows).unwrap();
    Document {
        encoded,
        css,
        queue,
        styles,
        scripts,
        modules,
        inline_bytes,
        catalog,
        opds,
    }
}

fn initialize(
    url: &Url,
    src: String,
    c: &mut Context,
    static_only: bool,
    early: bool,
) -> (std::rc::Rc<Sheets>, Vec<String>) {
    let started = std::time::Instant::now();
    let queue = Pipeline::new(url);
    let mut logs = vec![];
    // Only owned data crosses threads. Boa and page callbacks stay on this thread.
    let bootstrap = |c: &mut Context| {
        eval(c, include_str!("dom.js")).unwrap();
        eval(c, include_str!("graphics.js")).unwrap();
        eval(c, include_str!("media.js")).unwrap();
    };
    let Document {
        encoded,
        mut css,
        mut queue,
        styles,
        mut scripts,
        modules,
        inline_bytes,
        catalog,
        opds,
    } = if src.len() >= 128 * 1024
        && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
    {
        // Keep ownership recoverable if this host cannot create a thread.
        let mut input = Some((src, queue));
        let mut parse = || {
            let (src, queue) = input.take().unwrap();
            prepare(url, src, static_only, queue)
        };
        let document = std::thread::scope(|scope| {
            let task = std::thread::Builder::new()
                .name("glacier-html".into())
                .spawn_scoped(scope, &mut parse)
                .ok()?;
            bootstrap(c);
            Some(task.join().unwrap())
        });
        document.unwrap_or_else(|| {
            let doc = parse();
            bootstrap(c);
            doc
        })
    } else {
        let doc = prepare(url, src, static_only, queue);
        bootstrap(c);
        doc
    };
    let script_count = scripts.len() + modules.len();
    if let Some(feed) = catalog.as_deref().and_then(get) {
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
            css.get_mut().clear();
            scripts.push(("frost-opds.js".to_owned(),Script::Inline(format!("document.body.replaceChildren();for(const [title,url] of {}){{let p=document.createElement('p'),a=document.createElement('a');a.textContent=title;a.href=url;p.append(a);document.body.append(p)}}",json!(items))),0));
            logs.push(format!("OPDS · {} книг", items.len()))
        }
    }
    for (_, script, _) in &scripts {
        queue.enqueue(script)
    }
    for (_, script) in &modules {
        queue.enqueue(script)
    }
    queue.fill();
    let css = std::rc::Rc::new(css);
    NET.with_borrow_mut(|n| n.as_mut().unwrap().styles = css.clone());
    let loc = json!({
        "href":url.as_str(),"origin":url.origin().ascii_serialization(),
        "protocol":format!("{}:",url.scheme()),"hostname":url.host_str().unwrap_or(""),
        "host":&url[url::Position::BeforeHost..url::Position::AfterPort],
        "port":url.port().map(|p|p.to_string()).unwrap_or_default(),
        "pathname":url.path(),"search":&url[url::Position::AfterPath..url::Position::AfterQuery],
        "hash":&url[url::Position::AfterQuery..]
    });
    // Send JSON as a value, avoiding a second escaped copy and JS source parsing.
    c.register_global_property(
        boa_engine::js_string!("__initialRows"),
        JsString::from(encoded.as_str()),
        boa_engine::property::Attribute::all(),
    )
    .unwrap();
    drop(encoded);
    eval(
        c,
        &format!("init(JSON.parse(__initialRows),{loc});delete globalThis.__initialRows"),
    )
    .unwrap();
    for path in styles {
        match queue.take() {
            Ok(text) => {
                css.borrow_mut().insert(path, text);
            }
            Err(error) => logs.push(format!(
                "CSS · {} · {error}",
                path.split(['?', '#']).next().unwrap_or_default()
            )),
        }
    }
    let loader = c
        .downcast_module_loader::<crate::modules::Loader>()
        .unwrap();

    loader.base.replace(Some(url.clone()));
    let total = scripts.len() + modules.len();
    // Only the GUI accepts a preliminary frame. A worker launched by a test
    // or a command line client keeps the original one-response protocol.
    if early && total > 0 {
        if let Ok(data) = eval(
            c,
            "JSON.stringify([document.title,paintRows(),[],1,null,collectSheets()])",
        ) {
            if let Ok(mut frame) = serde_json::from_str::<V>(&data) {
                let rows = frame[1].as_array().unwrap();
                if rows.len() < 6000
                    && rows.iter().any(|r| {
                        r[1] == "img"
                            || r[1] == "video"
                            || (r[1] == "#text"
                                && r[3].as_str().is_some_and(|t| !t.trim().is_empty()))
                    })
                {
                    let sheets = frame.as_array_mut().unwrap().pop().unwrap();
                    let rules = sheet_rules(&css, &sheets);
                    let (dark, width, motion) = NET.with_borrow(|net| net.as_ref().unwrap().media);
                    crate::css::apply_document(
                        &mut frame[1],
                        &rules,
                        dark,
                        width,
                        motion,
                        &sheets[0]["root"],
                    );
                    let message = frame.to_string();
                    if message.len() < 4 * 1024 * 1024 {
                        println!("@preview {message}");
                    }
                }
            }
        }
    }
    let mut completed = 0;
    // Consume pending transfers in document order.
    for (label, source, index) in scripts {
        let s = match source.load(&mut queue) {
            Ok(s) => s,
            Err(e) => {
                logs.push(format!("{label} · {e}"));
                continue;
            }
        };
        let _ = eval(
            c,
            &format!("document.currentScript=initialScripts[{index}-1]??null"),
        );
        if let Err(err) = eval_named(c, &s, &label) {
            logs.push(format!("{label} · {err}"))
        } else {
            completed += 1
        }
        let size = s.len();
        drop(s);
        reclaim_compiler_memory(size);
    }
    let _ = eval(c, "document.currentScript=null");
    let before_modules = NET.with_borrow(|n| n.as_ref().unwrap().script_bytes);
    for (name, source) in modules {
        match source
            .load(&mut queue)
            .and_then(|code| crate::modules::evaluate(c, name.as_deref(), &code))
        {
            Ok(()) => completed += 1,
            Err(e) => logs.push(format!(
                "Module · {} · {e}",
                name.as_deref().unwrap_or(url.as_str())
            )),
        }
    }
    let transferred = NET.with_borrow(|n| n.as_ref().unwrap().script_bytes);
    reclaim_compiler_memory(transferred - before_modules);
    let bytes = inline_bytes + transferred;
    if !opds && script_count > 0 {
        logs.push(format!(
            "JS · завершено {completed} из {total}, загружено {bytes} байт · подготовка документа с сетью {} мс",
            started.elapsed().as_millis()
        ));
    }
    if let Err(e)=eval(c,"document.readyState='interactive';document.dispatchEvent(new Event('DOMContentLoaded'));document.readyState='complete';winEvents.dispatchEvent(new Event('load'))"){logs.push(e)}
    (css, logs)
}
// Dispatch one external classic script per turn. Never hold NET across JS callbacks.
fn dynamic_script(c: &mut Context, logs: &mut Vec<String>) {
    let Ok(request) = eval(c, "takeExternalScript()") else {
        return;
    };
    let Ok((path, crossorigin)) = serde_json::from_str::<(String, Option<String>)>(&request) else {
        return;
    };
    let mode = Mode::classic(crossorigin.as_deref(), false);
    let muted = NET.with_borrow(|net| {
        net.as_ref().is_some_and(|n| {
            mode == Mode::Classic
                && n.base
                    .join(&path)
                    .is_ok_and(|url| url.origin() != n.base.origin())
        })
    });
    let label = Url::parse(&path)
        .map(|u| u.path().chars().take(512).collect::<String>())
        .unwrap_or_default();
    // A fetched classic script fires load even if evaluation throws.
    // Reporting execution errors as network failures triggers destructive retries.
    let event = match load_script(&path, mode) {
        Ok(code) => {
            let result = eval(c, "document.currentScript=externalScript")
                .and_then(|_| eval_named(c, &code, &label));
            let size = code.len();
            drop(code);
            reclaim_compiler_memory(size);
            if let Err(e) = result {
                logs.push(format!("script · {label} · {e}"));
                let (message, file) = if muted {
                    (json!("Script error."), json!(""))
                } else {
                    (json!(e), json!(label))
                };
                let _ = eval(c, &format!("document.currentScript=null;EventTarget.prototype.dispatchEvent.call(window,new ErrorEvent('error',{{message:{message},filename:{file},cancelable:true}}))"));
            }
            "load"
        }
        Err(e) => {
            logs.push(format!("script · {label} · {e}"));
            "error"
        }
    };
    if let Err(e)=eval(c,&format!("document.currentScript=null;externalScript.dispatchEvent(new Event('{event}'));externalScript=null")){logs.push(e)}
}

// Reclaim temporary AST allocations after large bundles only. Small scripts
// reuse the allocator's free lists without triggering a full GC for each file.
fn reclaim_compiler_memory(size: usize) {
    if size < 1024 * 1024 {
        return;
    }
    boa_engine::gc::force_collect();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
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
mod diagnostics;

// A promise may gain a catch handler later in the same microtask checkpoint.

// Hold only the still-unhandled promises until the next document snapshot.
#[derive(Default)]
struct Rejections(RefCell<std::collections::HashSet<boa_engine::JsObject>>);
impl boa_engine::context::HostHooks for Rejections {
    fn call_job_callback(
        &self,
        job: &boa_engine::job::JobCallback,
        this: &JsValue,
        args: &[JsValue],
        c: &mut Context,
    ) -> JsResult<JsValue> {
        // A preinstalled catch handler can prevent rejection tracking.
        // Observe the callback result without attaching another reaction.
        let result = job.callback().call(this, args, c);
        if let Err(error) = &result {
            diagnostics::exception("job", "callback", error, c);
        }
        result
    }

    fn promise_rejection_tracker(
        &self,
        promise: &boa_engine::JsObject<boa_engine::builtins::promise::Promise>,
        operation: boa_engine::builtins::promise::OperationType,
        c: &mut Context,
    ) {
        use boa_engine::builtins::promise::OperationType;
        let object = promise.clone().upcast();
        match operation {
            OperationType::Reject => {
                diagnostics::rejected(&object, c);
                self.0.borrow_mut().insert(object);
            }
            OperationType::Handle => {
                self.0.borrow_mut().remove(&object);
            }
        }
    }
}
impl Rejections {
    fn report(&self, c: &mut Context, logs: &mut Vec<String>) {
        use boa_engine::{builtins::promise::PromiseState, object::builtins::JsPromise};
        let pending = std::mem::take(&mut *self.0.borrow_mut());
        if pending.is_empty() {
            return;
        }
        let _guard = ExecutionGuard::arm();
        for object in pending {
            let Ok(p) = JsPromise::from_object(object) else {
                continue;
            };
            let PromiseState::Rejected(reason) = p.state() else {
                continue;
            };
            let dispatch = c
                .global_object()
                .get(boa_engine::js_string!("__reportRejection"), c)
                .ok()
                .and_then(|v| v.as_callable());
            if let Some(dispatch) = dispatch {
                let sent = dispatch.call(&JsValue::undefined(), &[p.into(), reason.clone()], c);
                if matches!(sent,Ok(v) if v.as_boolean()==Some(false)) {
                    continue;
                }
            }
            let msg = reason
                .to_string(c)
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            let stack = reason
                .as_object()
                .and_then(|o| o.get(boa_engine::js_string!("stack"), c).ok())
                .and_then(|v| v.as_string())
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            logs.push(
                format!("Unhandled promise rejection · {msg}\n{stack}")
                    .chars()
                    .take(4096)
                    .collect(),
            );
        }
    }
}
fn write_snapshot(snapshot: &V) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, snapshot)?;
    io::Write::write_all(&mut output, b"\n")
}

fn network_available() -> bool {
    unsafe extern "C" {
        fn g_network_monitor_get_default() -> *mut libc::c_void;
        fn g_network_monitor_get_network_available(monitor: *mut libc::c_void) -> libc::c_int;
    }
    // A missing connectivity hint is not evidence that the host is offline.
    unsafe {
        let monitor = g_network_monitor_get_default();
        monitor.is_null() || g_network_monitor_get_network_available(monitor) != 0
    }
}

pub fn worker() {
    limit(libc::RLIMIT_CORE, 0);
    // Loader threads are short-lived. Bound their spare arenas and return
    // large transient buffers to the OS even after a large page allocation.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
    diagnostics::init();
    let rejections = std::rc::Rc::new(Rejections::default());
    let mut c = Context::builder()
        .host_hooks(rejections.clone())
        .module_loader(std::rc::Rc::new(crate::modules::Loader::default()))
        .build()
        .unwrap();

    diagnostics::install(&mut c);
    // Nested component construction and synchronous custom-element reactions
    // can exceed Boa's default of 512 frames. Keep the operand stack and time bounds.
    c.runtime_limits_mut().set_recursion_limit(1536);
    // Boa counts operand and register slots across active frames. A shallow
    // chain of compiled functions can exceed 128K slots. Cap the backing
    // values in bytes regardless of the platform's JsValue representation.
    const VM_VALUE_BYTES: usize = 2 * 1024 * 1024;
    c.runtime_limits_mut()
        .set_stack_size_limit(VM_VALUE_BYTES / std::mem::size_of::<JsValue>());
    // A normal JS object cannot express Annex B's special typeof, equality
    // and truthiness rules for the legacy Document.all collection.
    c.register_global_builtin_callable(
        JsString::from("__newHTMLAll"),
        0,
        NativeFunction::from_fn_ptr(|_, _, _| {
            Ok(boa_engine::JsObject::from_proto_and_data(
                None,
                boa_engine::builtins::is_html_dda::IsHTMLDDA,
            )
            .into())
        }),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__matchMedia"),
        1,
        NativeFunction::from_fn_ptr(match_media),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__computed"),
        1,
        NativeFunction::from_fn_ptr(computed),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__url"),
        3,
        NativeFunction::from_fn_ptr(url_api),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__absoluteURL"),
        1,
        NativeFunction::from_fn_ptr(absolute_url),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__fragment"),
        1,
        NativeFunction::from_fn_ptr(fragment),
    )
    .unwrap();
    c.register_global_builtin_callable(
        JsString::from("__responseText"),
        1,
        NativeFunction::from_fn_ptr(response_text),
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
    c.register_global_builtin_callable(
        JsString::from("__media"),
        7,
        NativeFunction::from_fn_ptr(crate::mse::command),
    )
    .unwrap();
    let mut css = std::rc::Rc::new(Sheets::default());
    let mut dark = false;
    let mut motion = true;
    let mut viewport = 1060;
    let mut socket = crate::ws::Socket::default();

    let mut gui = false;
    let mut previous = String::new();
    let mut previous_title = String::new();
    let mut previous_css = String::new();
    let mut stream = crate::stream::Stream::default();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let mut cmd: V = serde_json::from_str(&line).unwrap();
        drop(line);
        let mut logs = vec![];
        if let Some(url) = cmd["url"].as_str() {
            viewport = cmd["viewport"].as_u64().unwrap_or(1060) as u32;
            let height = cmd["height"].as_i64().unwrap_or(600).clamp(1, 8192) as i32;
            dark = cmd["dark"].as_bool().unwrap_or(false);
            motion = cmd["motion"] != false;
            eval(
                &mut c,
                &format!("globalThis.__online={};globalThis.__traceJS={};globalThis.innerWidth={viewport};globalThis.innerHeight={height};globalThis.__motion={motion};globalThis.__dark={dark};globalThis.__navigation={}",network_available(),trace_js(),cmd["timing"]),
            )
            .unwrap();
            let url = Url::parse(url).unwrap();
            NET.with_borrow_mut(|n| {
                let capture = (cmd["network"] == true).then_some(2 * 1024 * 1024);
                let mut net = Net::new(url.clone(), cmd["static"] == true, capture);
                net.media = (dark, viewport, motion);
                net.height = height;
                *n = Some(net);
            });
            gui = cmd["early"] == true;
            let V::String(html) = cmd["html"].take() else {
                panic!("expected HTML string")
            };
            {
                let static_only = cmd["static"] == true;
                (css, logs) = initialize(&url, html, &mut c, static_only, cmd["early"] == true);
                if static_only {
                    logs.push("Процесс страницы остановлен. Восстановлен HTML без внешних стилей и JavaScript.".into())
                }
            }
        } else {
            NET.with_borrow_mut(|n| {
                let n = n.as_mut().unwrap();
                // A media button/shortcut carries a user gesture even though it
                // has no form field id. Background timer ticks still have none.
                let toggle = cmd["toggle"].as_u64().is_some_and(|id| id <= 6);
                let gesture = cmd["id"].as_u64().is_some_and(|id| id > 0) || toggle;
                // Promise jobs and timers often fetch the first media segment
                // before creating the MediaSource. This only changes response
                // size, never request permissions or credentials.
                if toggle {
                    n.media_action = Some(std::time::Instant::now());
                }
                n.post = if gesture { 2 } else { 0 };
                n.left = 12
            });
            if cmd["id"] == 0 {
                dynamic_script(&mut c, &mut logs);
            }
            if let Some(track) = cmd["toggle"].as_u64().filter(|v| *v <= 6) {
                if let Err(e) = eval_callback(&mut c, &format!("toggleMedia({track})")) {
                    logs.push(e)
                }
            }
            let script = if cmd["id"] == 0 {
                format!(
                    "streamEvents({});socketEvents({});drainFetch();dueTimers()",
                    json!(stream.drain()),
                    json!(socket.drain())
                )
            } else {
                format!("action({},{})", cmd["id"], cmd["fields"])
            };
            match eval(&mut c, &script) {
                // Each timer is a separate task with its own microtask checkpoint.
                // Yield to painting between batches, leaving unstarted timers queued.
                Ok(ids) if cmd["id"] == 0 => {
                    let start = std::time::Instant::now();
                    for id in serde_json::from_str::<Vec<u64>>(&ids).unwrap_or_default() {
                        if let Err(e) = eval_callback(&mut c, &format!("runTimer({id})")) {
                            logs.push(e);
                        }
                        if start.elapsed().as_millis() >= 16 {
                            break;
                        }
                    }
                }
                Err(e) => logs.push(e),
                _ => {}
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
        rejections.report(&mut c, &mut logs);
        // A fatal VM limit can leave even a trivial follow-up call unable
        // to enter the JS stack. End this document cleanly so the session
        // can use the existing static recovery path instead of panicking.
        let Ok(wire) = eval(&mut c, "snapshot()") else {
            break;
        };
        let Ok([title, rows, messages, delay, navigation, sheets]) =
            serde_json::from_str::<[&serde_json::value::RawValue; 6]>(&wire)
        else {
            break;
        };
        // Compare unstyled rows directly in the JSON we already receive from Boa.
        // An idle tick can bypass both the second DOM allocation and selector matching.
        let same = cmd["id"] == 0
            && previous == rows.get()
            && previous_css == sheets.get()
            && previous_title == title.get()
            // The UI forwards new console entries independently of layout.
            && (gui || (messages.get()=="[]" && logs.is_empty() && NET.with_borrow(|n|n.as_ref().unwrap().logs.is_empty())));
        let parse = |v: &serde_json::value::RawValue| serde_json::from_str::<V>(v.get()).unwrap();
        let mut snapshot = V::Array(vec![
            parse(title),
            if same { V::Null } else { parse(rows) },
            parse(messages),
            parse(delay),
        ]);
        let navigation = parse(navigation);
        if !same {
            previous.clear();
            previous.push_str(rows.get());
            previous_title.clear();
            previous_title.push_str(title.get());
            previous_css.clear();
            previous_css.push_str(sheets.get());
        }
        let sheets = if same { V::Null } else { parse(sheets) };
        drop(wire);
        // Honor only same-origin HTTP(S) form submissions during user actions.
        if cmd["id"].as_u64().is_some_and(|id| id > 0) {
            if let Some(url) = navigation.as_str().and_then(|s| Url::parse(s).ok()) {
                if matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && NET.with_borrow(|n| {
                        n.as_ref().is_some_and(|n| n.base.origin() == url.origin())
                    })
                {
                    snapshot.as_array_mut().unwrap().push(json!(url.as_str()));
                }
            }
        }
        NET.with_borrow_mut(|n| logs.append(&mut n.as_mut().unwrap().logs));
        snapshot[2]
            .as_array_mut()
            .unwrap()
            .extend(logs.into_iter().map(V::String));
        if trace_js() {
            for entry in snapshot[2].as_array().unwrap() {
                eprintln!("Glacier console {entry}");
            }
        }
        if !same {
            let rules = sheet_rules(&css, &sheets);
            super::css::apply_document(
                &mut snapshot[1],
                &rules,
                dark,
                viewport,
                motion,
                &sheets[0]["root"],
            );
        }
        if cmd["network"] == true || cmd.get("id").is_some() {
            unsafe { crate::mse::media_present() }
        }
        if write_snapshot(&snapshot).is_err() {
            break;
        }
    }
    unsafe { crate::mse::media_dispose() }
}
