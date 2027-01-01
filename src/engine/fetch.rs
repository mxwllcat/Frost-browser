//! Fetch transfers are isolated from the interpreter. The document authorizes
//! each operation and reserves its budget before handing bytes to a loader.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
#[derive(Clone)]
pub(super) struct FetchRequest {
    pub path: String,
    pub method: String,
    pub fields: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub mode: Mode,
    pub module: bool,
    pub signal: u32,
}

pub(super) struct FetchJob {
    pub signal: u32,
    pub callback: u32,
    pub thread: std::thread::JoinHandle<(TransferResult, Vec<String>)>,
    cancelled: Arc<AtomicBool>,
}

impl FetchJob {
    pub fn abort(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn spawn(callback: u32, req: FetchRequest) -> Result<Self, String> {
        let (base, credit, gesture, post, anonymous) = NET.with_borrow_mut(|n| {
            let net = n.as_mut().unwrap();
            if net.static_only || net.left == 0 {
                return Err("fetch budget exceeded".to_owned());
            }
            let url = net.base.join(&req.path).map_err(|e| e.to_string())?;
            let mut post = 0;
            let mut anonymous = 0;
            if req.method == "POST" && url.origin() == net.base.origin() {
                if net.post > 0 {
                    net.post -= 1;
                    post = 1
                } else if net.allow_anonymous_post(&url, "POST", Resource::Fetch) {
                    net.anonymous_posts -= 1;
                    anonymous = 1;
                } else {
                    return Err("POST denied".to_string());
                }
            }
            net.left -= 1;
            let credit = net.capture.as_mut().map(|limit| {
                let amount = (*limit).min(64 * 1024);
                *limit -= amount;
                amount
            });
            let gesture = if crate::mse::active() {
                Some(std::time::Instant::now())
            } else {
                net.media_action
            };
            Ok((net.base.clone(), credit, gesture, post, anonymous))
        })?;
        let signal = req.signal;
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let thread = std::thread::Builder::new()
            .name("glacier-fetch".into())
            .spawn(move || {
                LOADER_THREAD.set(true);
                let mut net = Net::new(base, false, credit);
                net.media_action = gesture;
                net.cancelled = Some(flag.clone());
                net.post = post;
                net.anonymous_posts = anonymous;
                NET.set(Some(net));
                let result = if flag.load(Ordering::Relaxed) {
                    Err("AbortError: cancelled".into())
                } else {
                    transfer(
                        &req.path,
                        &req.method,
                        &req.body,
                        if req.module {
                            Resource::Script
                        } else {
                            Resource::Fetch
                        },
                        req.mode,
                        &req.fields,
                    )
                };
                let net = NET.take().unwrap();
                (result, net.logs)
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            signal,
            callback,
            thread,
            cancelled,
        })
    }
}

impl FetchRequest {
    pub fn get(path: String) -> Self {
        Self {
            path,
            method: "GET".into(),
            body: vec![],
            fields: vec![],
            mode: Mode::Anonymous,
            signal: 0,
            module: false,
        }
    }
}
