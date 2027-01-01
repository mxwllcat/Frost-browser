use crate::script_policy::{Mode, ScriptHeaders};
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
    cancelled: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,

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
fn load_script(path: &str, mode: Mode) -> Result<String, String> {
    let (status, code) = download(path, "GET", b"", Resource::Script, mode, &[])?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    Ok(code)
}

// A small lookahead queue overlaps transfers with DOM construction. Only parser
// resources enter this queue. Run scripts in order after the responses arrive.
type FetchTask = std::thread::JoinHandle<(Result<String, String>, Vec<String>)>;
thread_local! {
    static LOADER_THREAD:std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
struct Pipeline {
    width: usize,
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
            width: parallelism().clamp(2, 8),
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
        while self.pending.len() < self.width {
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
                        (result, net.logs)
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
        let (body, mut logs) = outcome?;
        NET.with_borrow_mut(|net| {
            let net = net.as_mut().unwrap();
            net.logs.append(&mut logs);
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
            cancelled: None,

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
mod fetch;
use fetch::{FetchJob, FetchRequest};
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
            if (!LOADER_THREAD.get() && crate::mse::active())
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
        let cancelled = &n.cancelled;
        h.progress(cancelled.is_some()).map_err(|e| e.to_string())?;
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
            if let Some(flag) = cancelled {
                tr.progress_function(|_, _, _, _| !flag.load(std::sync::atomic::Ordering::Relaxed))
                    .map_err(|e| e.to_string())?;
            }
            if matches!(resource, Resource::Script | Resource::Fetch) || external {
                tr.header_function(|line| {
                    if line.starts_with(b"HTTP/") {
                        visible.clear();
                    }
                    if resource == Resource::Script && line.len() < 4096 {
                        if let Some((name, v)) = std::str::from_utf8(line)
                            .ok()
                            .and_then(|v| v.split_once(':'))
                        {
                            if name.eq_ignore_ascii_case("content-type") {
                                visible.clear();
                                visible.push(("content-type".into(), v.trim().to_owned()))
                            }
                        }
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
                if chunk.len()
                    > limit
                        .unwrap_or(8 * RESOURCE_LIMIT)
                        .saturating_sub(bytes.len())
                {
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
fn get(path: &str) -> Option<String> {
    request(path, "GET", "").filter(|p| p.0 == 200).map(|p| p.1)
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

type Sheets = std::cell::RefCell<std::collections::HashMap<String, String>>;
fn load_stylesheet(href: &str, css: &Sheets) {
    if href.is_empty() || css.borrow().contains_key(href) || css.borrow().len() >= 128 {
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
struct Document {
    dom: dom::Dom,
    css: Sheets,
    queue: Pipeline,
    styles: Vec<String>,
    scripts: Vec<(String, Script, usize)>,
    modules: modules::Graph,
    catalog: Option<String>,
}

fn prepare(
    url: &Url,
    src: String,
    static_only: bool,
    enabled: bool,
    mut queue: Pipeline,
) -> Document {
    let doc = Html::parse_document(&src);
    drop(src);
    let mut rows = vec![];
    tree(doc.root_element(), 0, &mut rows, 0);
    let mut css = Sheets::default();
    let mut styles = vec![];
    let mut scripts = vec![];
    let mut modules = vec![];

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
                    if !href.is_empty() && styles.len() < 128 && !css.get_mut().contains_key(href) {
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
            "script"
                if enabled
                    && !opds
                    && script_kind(n).is_some()
                    && scripts.len() + modules.len() < 256 =>
            {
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
    for (_, script, _) in &scripts {
        queue.enqueue(script)
    }

    // Queue module roots now so transfers can overlap classic scripts and CSS.
    let modules = modules::Graph::enqueue_roots(url, modules, &mut queue);
    queue.fill();
    let dom = dom::Dom::new(url, &rows);
    Document {
        dom,
        css,
        queue,
        styles,
        scripts,
        modules,
        catalog,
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

mod dom;
mod modules;
use glacier_js::Vm;
fn parallelism() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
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

    let mut lines = io::stdin()
        .lock()
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<V>(&line).ok())
        .peekable();
    while let Some(mut cmd) = lines.next() {
        let Some(url) = cmd["url"].as_str().and_then(|u| Url::parse(u).ok()) else {
            break;
        };
        let V::String(html) = cmd["html"].take() else {
            break;
        };
        let dark = cmd["dark"] == true;
        let width = cmd["viewport"].as_u64().unwrap_or(1060).min(8192) as u32;
        let height = cmd["height"].as_i64().unwrap_or(600).clamp(1, 8192) as i32;
        let motion = cmd["motion"] != false;
        let static_only = cmd["static"] == true;
        let enabled = !static_only
            && (cmd["javascript"] == true
                || std::env::var("FROST_GLACIER_JS").as_deref() == Ok("1"));
        let mut net = Net::new(
            url.clone(),
            static_only,
            (cmd["network"] == true).then_some(2 * 1024 * 1024),
        );
        net.media = (dark, width, motion);
        net.height = height;
        NET.set(Some(net));
        let early = cmd["early"] == true;
        drop(cmd);
        if page(&url, html, static_only, enabled, early, &mut lines).is_err() {
            break;
        }
        NET.take();
        unsafe { crate::mse::media_dispose() }
    }
}

/// Assemble a page from independently fetched resources. The VM owns all
/// mutations on this thread. Parsers borrow immutable source and return ASTs.
fn page(
    url: &Url,
    src: String,
    static_only: bool,
    enabled: bool,
    early: bool,
    commands: &mut std::iter::Peekable<impl Iterator<Item = V>>,
) -> io::Result<()> {
    let started = std::time::Instant::now();
    let queue = Pipeline::new(url);
    let Document {
        mut dom,
        css,
        mut queue,
        styles,
        scripts,
        modules: mut graph,
        catalog,
        ..
    } = prepare(url, src, static_only, enabled, queue);
    let total = scripts.len() + graph.root_count();
    let mut logs = vec![];
    if let Some(feed) = catalog.as_deref().and_then(get) {
        dom.catalog(&feed)?;
    }
    if early && total > 0 {
        // A preview uses only already available styles; external transfers
        // continue while the UI presents the first frame.
        let (mut preview, sheets) = dom.frame();
        preview[3] = json!(1);
        let (dark, width, motion) = NET.with_borrow(|n| n.as_ref().unwrap().media);
        let inline = sheets
            .as_array()
            .unwrap()
            .iter()
            .filter_map(V::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        crate::css::apply_document(
            &mut preview[1],
            &inline,
            dark,
            width,
            motion,
            &sheets[0]["root"],
        );
        let text = preview.to_string();
        if text.len() < 4 * 1024 * 1024
            && preview[1].as_array().is_some_and(|rows| rows.len() < 6000)
        {
            println!("@preview {text}");
        }
        dom.dirty = true;
    }
    let css = std::rc::Rc::new(css);
    dom.css = css.clone();
    let mut sources = vec![];
    let mut used = 0usize;
    for href in styles {
        match queue.take() {
            Ok(sheet) => {
                css.borrow_mut().insert(href, sheet);
            }
            Err(e) => logs.push(format!(
                "CSS · {} · {e}",
                href.split(['?', '#']).next().unwrap_or_default()
            )),
        }
    }
    for (name, script, index) in scripts {
        match script.load(&mut queue) {
            Ok(src) if used + src.len() <= 8 * 1024 * 1024 => {
                used += src.len();
                sources.push((name, src, index));
            }
            Ok(_) => logs.push(format!("{name} · Glacier JS: source limit")),
            Err(e) => logs.push(format!("{name} · {e}")),
        }
    }
    let classics = sources.len();
    let classic_bytes = used;
    graph.discover(&mut sources, &mut used, &mut queue);
    let remaining = glacier_js::DOCUMENT_NODES.saturating_sub(graph.node_count);
    let module_budget = &graph.syntax;
    drop(queue);
    // Keep at most eight active parsers and reserve a bounded AST budget for
    // the whole document, including very dense generated expressions.
    let lanes = parallelism().min(8).min(sources.len()).max(1);
    let programs = std::thread::scope(|scope| {
        let mut jobs = vec![];
        let chunk = sources.len().div_ceil(lanes).max(1);
        for (partition, slice) in sources.chunks(chunk).enumerate() {
            let parse = move || {
                slice
                    .iter()
                    .enumerate()
                    .map(|(k, (_, code, index))| {
                        if *index == 0 {
                            let quota = module_budget
                                .get(&(partition * chunk + k))
                                .copied()
                                .unwrap_or(0);
                            glacier_js::parse_module(code, quota + 1)
                        } else {
                            let quota = remaining.saturating_mul(code.len()) / classic_bytes.max(1);
                            glacier_js::parse_limited(code, quota.min(glacier_js::SCRIPT_NODES) + 1)
                        }
                    })
                    .collect::<Vec<_>>()
            };
            let job = std::thread::Builder::new()
                .name("glacier-parser".into())
                .stack_size(4 * 1024 * 1024)
                .spawn_scoped(scope, parse);
            jobs.push(job.map_or_else(|_| Err(parse()), Ok))
        }
        let mut result = vec![];
        for task in jobs {
            result.extend(match task {
                Ok(task) => task.join().unwrap(),
                Err(local) => local,
            })
        }
        result
    });
    let empty = glacier_js::parse("").unwrap();
    let dynamic = glacier_js::CodeStore::default();
    let mut vm = Vm::new(&empty, dom);
    if enabled {
        vm.dynamic = Some(&dynamic);
    }
    let mut completed = 0;
    for ((label, _, index), program) in sources.iter().zip(&programs).take(classics) {
        vm.host.current = vm.host.script(*index);
        let _guard = ExecutionGuard::arm();
        let result = match program {
            Ok(code) => vm.script(code).map(|_| ()),
            Err(e) => Err(e.clone()),
        };
        if let Err(error) = &result {
            if std::env::var_os("FROST_TRACE_ERRORS").is_some() {
                let stage = if program.is_err() { "parse" } else { "execute" };
                let (kind, info) = if stage == "parse" {
                    ("SyntaxError", "")
                } else if error.starts_with("EngineError VM stack") {
                    ("EngineError", "VM stack")
                } else if let Some((kind, name)) = error.split_once(": ") {
                    if kind == "ReferenceError"
                        && name
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
                    {
                        (kind, name)
                    } else {
                        ("Error", "")
                    }
                } else if error.starts_with("EngineError VM stack") {
                    ("EngineError", "VM stack")
                } else {
                    ("Error", "")
                };
                eprintln!("Glacier JS + {stage} {label} {kind} {info}");
            }
        }
        logs.append(&mut vm.host.logs);
        match result {
            Ok(_) => completed += 1,
            Err(e) => logs.push(format!(
                "{label} · Glacier JS · {}",
                e.chars().take(360).collect::<String>()
            )),
        }
        dispatch(&mut vm);
    }
    vm.host.current = glacier_js::Value::Null;
    vm.host.ready = "interactive";
    completed += graph.evaluate(&mut vm, &programs, &mut logs);
    logs.append(&mut vm.host.logs);
    if total > 0 {
        logs.push(format!("Glacier JS · завершено {completed} из {total}, {used} байт · подготовка с сетью {} мс · потоков разбора {lanes}",started.elapsed().as_millis()))
    }

    vm.host.event(1, "DOMContentLoaded", true);
    dispatch(&mut vm);
    vm.host.ready = "complete";
    vm.host.event(0, "load", false);
    dispatch(&mut vm);
    let mut first = true;
    loop {
        vm.host.network_events();
        dispatch(&mut vm);
        let mut frame = if vm.host.dirty || first {
            let (mut snapshot, styles) = vm.host.frame();
            let rules = sheet_rules(&css, &styles);
            let (dark, width, motion) = NET.with_borrow(|n| n.as_ref().unwrap().media);
            crate::css::apply_document(
                &mut snapshot[1],
                &rules,
                dark,
                width,
                motion,
                &styles[0]["root"],
            );
            snapshot
        } else {
            json!(["", null, [], 0])
        };
        let same = frame[1].is_null();
        if same {
            frame[0] = json!(vm.host.title())
        }
        logs.append(&mut vm.host.logs);
        NET.with_borrow_mut(|n| logs.append(&mut n.as_mut().unwrap().logs));
        if trace_js() {
            for entry in &logs {
                eprintln!("Glacier console {entry:?}")
            }
        }
        frame[2] = json!(std::mem::take(&mut logs));
        frame[3] = json!(vm.host.delay());
        if let Some(url) = vm.host.navigation.take() {
            frame.as_array_mut().unwrap().push(json!(url))
        }
        write_snapshot(&frame)?;
        drop(frame);
        first = false;
        if commands.peek().is_none_or(|cmd| cmd.get("url").is_some()) {
            break;
        }
        let cmd = commands.next().unwrap();
        vm.replenish();
        vm.host.measures = 0;
        NET.with_borrow_mut(|n| {
            let n = n.as_mut().unwrap();
            n.left = 12;
            n.post = if cmd["id"].as_u64().unwrap_or(0) > 0 {
                2
            } else {
                0
            };
        });
        vm.host.action(&cmd);
        if cmd["id"] != 0 {
            vm.host.dirty = true
        }
        dispatch(&mut vm);
        vm.host.after_event();
        dispatch(&mut vm);
        vm.host.after_event();
        vm.host.due_timers();
        dispatch(&mut vm);
    }
    Ok(())
}

fn dispatch(vm: &mut Vm<'_, dom::Dom>) {
    let _guard = ExecutionGuard::for_callback();
    let microtasks = vm.checkpoint();
    vm.host
        .complete(microtasks.map(|_| glacier_js::Value::Undefined));
    vm.report_rejections();
    for _ in 0..1024 {
        if vm.host.jobs.is_empty() {
            vm.host.advance_xhr(false)
        }
        let Some(job) = vm.host.jobs.pop_front() else {
            break;
        };
        let result = vm.dispatch(job.callback, job.receiver, job.args);
        vm.host.complete(result);
        let microtasks = vm.checkpoint();
        vm.host
            .complete(microtasks.map(|_| glacier_js::Value::Undefined));
        vm.report_rejections();
    }
    if vm.host.jobs.is_empty() {
        vm.host.finish_rejections()
    }
}

fn media_matches(query: &str) -> bool {
    NET.with_borrow(|n| {
        n.as_ref().is_some_and(|n| {
            let (dark, width, motion) = n.media;
            crate::css::media(query, dark, width, motion)
        })
    })
}
