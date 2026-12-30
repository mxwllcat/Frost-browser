// One same-origin event stream per document. The network thread never touches the VM.
use curl::easy::Easy;
use serde_json::{json, Value};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use url::Url;

const LIMIT: usize = 64 * 1024;
#[derive(Default)]
struct Parser {
    line: Vec<u8>,
    cr: bool,
    event: String,
    data: String,
    id: String,
    retry: u64,
}
impl Parser {
    fn feed(&mut self, chunk: &[u8], mut emit: impl FnMut(&str, &str, &str) -> bool) -> bool {
        for &b in chunk {
            if b == b'\n' && self.cr {
                self.cr = false;
                continue;
            }
            self.cr = b == b'\r';
            if !matches!(b, b'\r' | b'\n') {
                if self.line.len() + self.data.len() >= LIMIT {
                    return false;
                }
                self.line.push(b);
                continue;
            }
            let line = String::from_utf8_lossy(&self.line);
            let line = line.trim_start_matches('\u{feff}');
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "" if line.is_empty() => {
                    if self.data.pop().is_some()
                        && !emit(
                            if self.event.is_empty() {
                                "message"
                            } else {
                                &self.event
                            },
                            &self.data,
                            &self.id,
                        )
                    {
                        return false;
                    }
                    self.event.clear();
                    self.data.clear();
                }
                "event" => self.event = value.into(),
                "data" => {
                    self.data.push_str(value);
                    self.data.push('\n')
                }
                "id" if !value.contains('\0') && value.len() < 1024 => self.id = value.into(),
                "retry" => {
                    if let Ok(ms) = value.parse::<u64>() {
                        self.retry = ms.clamp(1000, 60000)
                    }
                }
                _ => {}
            }
            self.line.clear();
        }
        true
    }
}
#[derive(Default)]
struct Queue {
    closed: bool,
    events: Vec<Value>,
}
#[derive(Default)]
pub struct Stream {
    id: u64,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    starts: u8,
}
impl Stream {
    pub fn drain(&self) -> Vec<Value> {
        let events = std::mem::take(&mut self.queue.0.lock().unwrap().events);
        self.queue.1.notify_one();
        events
    }
    pub fn update(&mut self, spec: &Value, base: &Url, http: &mut Easy) -> bool {
        let id = spec[0].as_u64().unwrap_or_default();
        if self.id == id {
            return true;
        }
        self.queue.0.lock().unwrap().closed = true;
        self.queue.1.notify_one();
        self.id = id;
        self.queue = Arc::default();
        if id == 0 {
            return true;
        }
        let Ok(url) = base.join(spec[1].as_str().unwrap_or("")) else {
            return false;
        };
        if self.starts >= 8
            || url.origin() != base.origin()
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return false;
        }
        self.starts += 1;
        let cookies = http.cookies().ok();
        let q = self.queue.clone();
        std::thread::Builder::new()
            .name("sse".into())
            .spawn(move || {
                let mut h = Easy::new();
                if h.url(url.as_str()).is_err() || h.cookie_file("").is_err() {
                    return;
                }
                if let Some(list) = cookies {
                    for cookie in list.iter().filter_map(|s| std::str::from_utf8(s).ok()) {
                        let _ = h.cookie_list(cookie);
                    }
                }
                let _ = h.connect_timeout(Duration::from_secs(5));
                let _ = h.progress(true);
                let closed = || q.0.lock().unwrap().closed;
                let push = |kind: &str, event: &str, data: &str, last: &str| {
                    let mut queue =
                        q.1.wait_while(q.0.lock().unwrap(), |q| !q.closed && q.events.len() >= 32)
                            .unwrap();
                    if queue.closed {
                        return false;
                    }
                    queue.events.push(json!([id, kind, event, data, last]));
                    // Only wake the GTK main loop on an empty -> nonempty transition.
                    if queue.events.len() == 1 {
                        unsafe {
                            libc::send(
                                0,
                                b"!".as_ptr().cast(),
                                1,
                                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
                            );
                        }
                    }
                    true
                };
                let mut parser = Parser {
                    retry: 3000,
                    ..Default::default()
                };
                while !closed() {
                    let mut headers = crate::default_headers();
                    let _ = headers.append("Accept: text/event-stream");
                    let _ = headers.append("Cache-Control: no-cache");
                    if !parser.id.is_empty() {
                        let _ = headers.append(&format!("Last-Event-ID: {}", parser.id));
                    }
                    if h.http_headers(headers).is_err() {
                        break;
                    }
                    let mut status = 0;
                    let mut mime = false;
                    let open = std::cell::Cell::new(false);
                    {
                        let mut tr = h.transfer();
                        tr.progress_function(|_, _, _, _| !closed()).unwrap();
                        tr.header_function(|bytes| {
                            let line = String::from_utf8_lossy(bytes);
                            if line.starts_with("HTTP/") {
                                status = line
                                    .split_whitespace()
                                    .nth(1)
                                    .and_then(|v| v.parse::<u16>().ok())
                                    .unwrap_or_default();
                                mime = false;
                            } else if let Some((name, v)) = line.split_once(':') {
                                if name.eq_ignore_ascii_case("content-type") {
                                    mime = v
                                        .split(';')
                                        .next()
                                        .unwrap()
                                        .trim()
                                        .eq_ignore_ascii_case("text/event-stream")
                                }
                            } else if line.trim().is_empty()
                                && status == 200
                                && mime
                                && !open.replace(true)
                            {
                                return push("open", "open", "", "");
                            }
                            true
                        })
                        .unwrap();
                        tr.write_function(|bytes| {
                            Ok(
                                if open.get()
                                    && parser.feed(bytes, |k, d, last| push("data", k, d, last))
                                {
                                    bytes.len()
                                } else {
                                    0
                                },
                            )
                        })
                        .unwrap();
                        let _ = tr.perform();
                    }
                    let stop = status >= 300 || status == 204 || (status == 200 && !mime);
                    if !push(if stop { "closed" } else { "error" }, "error", "", "") || stop {
                        break;
                    }
                    parser = Parser {
                        id: parser.id,
                        retry: parser.retry,
                        ..Default::default()
                    };
                    let _wait =
                        q.1.wait_timeout_while(
                            q.0.lock().unwrap(),
                            Duration::from_millis(parser.retry),
                            |q| !q.closed,
                        )
                        .unwrap();
                }
            })
            .is_ok()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_other_origins() {
        let base = Url::parse("https://example.org").unwrap();
        let mut h = Easy::new();
        for url in [
            "//other.invalid",
            "http://example.org",
            "https://example.org:8080",
            "file:///tmp/x",
            "https://user@example.org",
        ] {
            assert!(!Stream::default().update(&json!([1, url]), &base, &mut h));
        }
    }
    #[test]
    fn split_frames() {
        let mut p = Parser::default();
        let mut out = vec![];
        let input = ":keepalive\r\nid: 7\r\nretry: 1500\nevent: presence\ndata: тут\ndata: ещё\r\n\r\ndata:\n\n";
        for b in input.as_bytes() {
            assert!(p.feed(&[*b], |k, d, i| {
                out.push(format!("{k}:{d}:{i}"));
                true
            }));
        }
        assert_eq!(out, ["presence:тут\nещё:7", "message::7"]);
        assert_eq!(p.retry, 1500);
        assert!(!p.feed(&vec![65; LIMIT + 1], |_, _, _| true));
    }
}
