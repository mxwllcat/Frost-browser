use curl::easy::Easy;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::mpsc::{sync_channel, Receiver, SyncSender},
    time::Duration,
};
use url::Url;

unsafe extern "C" {
    fn socket_connect(h: *mut libc::c_void) -> i32;
    fn socket_send(h: *mut libc::c_void, data: *const u8, len: usize, close: i32) -> i32;
    fn socket_receive(h: *mut libc::c_void, data: *mut u8, len: usize, done: *mut i32) -> i32;
}
struct Connection {
    id: u64,
    tx: SyncSender<Option<String>>,
    wake: UnixStream,
    events: Receiver<Value>,
}
#[derive(Default)]
pub struct Socket {
    active: Option<Connection>,
    starts: u8,
}
impl Socket {
    pub fn drain(&mut self) -> Vec<Value> {
        let Some(c) = &self.active else { return vec![] };
        let batch: Vec<_> = c.events.try_iter().take(32).collect();
        if batch.iter().any(|e| e[1] == "close") {
            self.active = None
        }
        batch
    }
    pub fn update(&mut self, base: &Url, spec: &Value) -> bool {
        let Some(id) = spec[0].as_u64() else {
            self.active = None;
            return true;
        };
        if self.active.as_ref().map(|c| c.id) != Some(id) {
            let Some(url) = spec[1].as_str().and_then(|s| base.join(s).ok()) else {
                return false;
            };
            if self.starts >= 8 || !valid(base, &url) {
                return false;
            }
            let Ok((wake, mut rx)) = UnixStream::pair() else {
                return false;
            };
            let _ = wake.set_nonblocking(true);
            let (tx, commands) = sync_channel::<Option<String>>(32);
            let (publish, events) = sync_channel(32);
            self.starts += 1;
            let base = base.clone();
            if std::thread::Builder::new()
                .name("websocket".into())
                .spawn(move || {
                    let emit = |kind: &str, text: &str| {
                        if publish.send(json!([id, kind, text])).is_err() {
                            return false;
                        }
                        unsafe {
                            libc::send(
                                0,
                                b"W".as_ptr().cast(),
                                1,
                                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
                            );
                        }
                        true
                    };
                    let mut run = || -> Option<()> {
                        let mut h = Easy::new();
                        h.url(url.as_str()).ok()?;
                        h.timeout(Duration::from_secs(5)).ok()?;
                        h.cookie_file("").ok()?;
                        crate::profile::load(&base, &mut h);
                        let mut headers = crate::default_headers();
                        headers
                            .append(&format!("Origin: {}", base.origin().ascii_serialization()))
                            .ok()?;
                        h.http_headers(headers).ok()?;
                        let raw = h.raw().cast();
                        let fd = unsafe { socket_connect(raw) };
                        if fd < 0 || !emit("open", "") {
                            return None;
                        }
                        let pollfd = |fd| libc::pollfd {
                            fd,
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        let mut fds = [pollfd(fd), pollfd(rx.as_raw_fd())];
                        let mut buf = [0; 8192];
                        let mut payload = vec![];
                        loop {
                            for cmd in commands.try_iter() {
                                let Some(text) = cmd else {
                                    unsafe {
                                        socket_send(raw, buf.as_ptr(), 0, 1);
                                    }
                                    return Some(());
                                };
                                if unsafe { socket_send(raw, text.as_ptr(), text.len(), 0) } == 0 {
                                    return None;
                                }
                            }
                            loop {
                                let mut done = 0;
                                let n = unsafe {
                                    socket_receive(raw, buf.as_mut_ptr(), buf.len(), &mut done)
                                };
                                if n == -2 {
                                    break;
                                }
                                if n == -3 {
                                    return Some(());
                                }
                                if n < 0 || payload.len() + n as usize > 65536 {
                                    return None;
                                }
                                payload.extend_from_slice(&buf[..n as usize]);
                                if done != 0 {
                                    if !emit("message", std::str::from_utf8(&payload).ok()?) {
                                        return None;
                                    }
                                    payload.clear();
                                }
                            }
                            if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                                return None;
                            }
                            if fds[1].revents != 0 && rx.read(&mut buf).ok()? == 0 {
                                return Some(());
                            }
                        }
                    };
                    if run().is_none() {
                        emit("error", "");
                    }
                    emit("close", "");
                })
                .is_err()
            {
                return false;
            }
            self.active = Some(Connection {
                id,
                tx,
                wake,
                events,
            });
        }
        let c = self.active.as_mut().unwrap();
        if let Some(cmds) = spec[2].as_array() {
            for cmd in cmds {
                let data = cmd.as_str();
                if data.is_some_and(|s| s.len() > 65536)
                    || c.tx.try_send(data.map(String::from)).is_err()
                {
                    return false;
                }
                let _ = c.wake.write_all(b"!");
            }
        }
        true
    }
}
fn valid(base: &Url, u: &Url) -> bool {
    matches!(
        (base.scheme(), u.scheme()),
        ("http", "ws") | ("https", "wss")
    ) && base.host() == u.host()
        && base.port_or_known_default() == u.port_or_known_default()
        && u.username().is_empty()
        && u.password().is_none()
        && u.fragment().is_none()
}
