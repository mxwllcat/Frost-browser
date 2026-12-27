// Cross-origin resources require public HTTPS. Script and fetch response
// permissions are checked separately. External requests carry no profile cookies.
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    SameOrigin,
    Classic,
    Anonymous,
    Include,
}
impl Mode {
    pub fn classic(crossorigin: Option<&str>, integrity: bool) -> Self {
        match crossorigin {
            _ if integrity => Self::SameOrigin,
            None => Self::Classic,
            Some(v) if v.eq_ignore_ascii_case("use-credentials") => Self::SameOrigin,
            Some(_) => Self::Anonymous,
        }
    }

    pub fn permits_request(self, base: &Url, url: &Url) -> bool {
        self != Self::SameOrigin
            && base.scheme() == "https"
            && url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.domain().is_some_and(|host| {
                let name = host.trim_end_matches('.');
                name.contains('.')
                    && ![".localhost", ".local", ".invalid", ".test", ".internal"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
            })
    }
}

#[derive(Default)]
pub(crate) struct ScriptHeaders {
    corp: Option<String>,
    allow_origin: Option<String>,
    mime: Option<String>,
    credentials: Option<String>,
    methods: Option<String>,
    headers: Option<String>,
    invalid: bool,
    ended: bool,
}
impl ScriptHeaders {
    pub fn complete(&self) -> bool {
        self.ended
    }
    pub fn read(&mut self, line: &[u8]) -> bool {
        if line.starts_with(b"HTTP/") {
            *self = Self::default();
        } else if line == b"\r\n" || line == b"\n" {
            self.ended = true;
        } else if !self.ended {
            let Ok(line) = std::str::from_utf8(line) else {
                self.invalid = true;
                return true;
            };
            let Some((name, value)) = line.split_once(':') else {
                self.invalid = true;
                return true;
            };
            let field = match name.to_ascii_lowercase().as_str() {
                "cross-origin-resource-policy" => &mut self.corp,
                "access-control-allow-origin" => &mut self.allow_origin,
                "access-control-allow-credentials" => &mut self.credentials,
                "access-control-allow-methods" => &mut self.methods,
                "access-control-allow-headers" => &mut self.headers,
                "content-type" => &mut self.mime,
                _ => return true,
            };
            if field.replace(value.trim().to_owned()).is_some() {
                self.invalid = true
            }
        }
        true
    }

    pub fn allows_anonymous(&self, origin: &str) -> bool {
        !self.invalid
            && self.ended
            && self
                .allow_origin
                .as_deref()
                .is_some_and(|o| o == "*" || o == origin)
    }

    // Third-party cookies are disabled. The credentials mode still dictates
    // which response headers are required, even for an empty cookie jar.
    pub fn allows_fetch(&self, origin: &str, mode: Mode) -> bool {
        match mode {
            Mode::Anonymous => self.allows_anonymous(origin),
            Mode::Include => {
                self.allows_anonymous(origin)
                    && self.allow_origin.as_deref() == Some(origin)
                    && self.credentials.as_deref() == Some("true")
            }
            _ => false,
        }
    }

    pub fn permits_preflight(
        &self,
        origin: &str,
        mode: Mode,
        method: &str,
        fields: &[String],
    ) -> bool {
        let allows = |list: &Option<String>, key: &str| {
            list.as_ref().is_some_and(|s| {
                s.split(',').any(|v| {
                    (mode == Mode::Anonymous && v.trim() == "*")
                        || v.trim().eq_ignore_ascii_case(key)
                })
            })
        };
        self.allows_fetch(origin, mode)
            && allows(&self.methods, method)
            && fields.iter().all(|key| allows(&self.headers, key))
    }

    pub fn permits(&self, mode: Mode, origin: &str) -> bool {
        if self.invalid || !self.ended {
            return false;
        }
        let mime = self
            .mime
            .as_deref()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            mime.as_str(),
            "application/javascript"
                | "text/javascript"
                | "application/ecmascript"
                | "text/ecmascript"
                | "application/x-javascript"
        ) {
            return false;
        }
        match mode {
            Mode::Classic => self.corp.as_deref() == Some("cross-origin"),
            Mode::Anonymous => self.allows_anonymous(origin),
            Mode::Include | Mode::SameOrigin => false,
        }
    }
}

// Cross-origin images may only use the anonymous public HTTPS transport.
#[no_mangle]
unsafe extern "C" fn public_image_allowed(
    base: *const std::ffi::c_char,
    target: *const std::ffi::c_char,
) -> i32 {
    let parse = |s| Url::parse(&std::ffi::CStr::from_ptr(s).to_string_lossy());
    match (parse(base), parse(target)) {
        (Ok(base), Ok(url)) => Mode::Anonymous.permits_request(&base, &url) as i32,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_public_https_classic_requests() {
        let base = Url::parse("https://example.org/").unwrap();
        let other = Url::parse("https://assets.example.org/a.js").unwrap();
        assert!(Mode::classic(None, false).permits_request(&base, &other));
        for mode in [
            Mode::SameOrigin,
            Mode::classic(Some("use-credentials"), false),
            Mode::classic(None, true),
        ] {
            assert!(!mode.permits_request(&base, &other))
        }
        for u in [
            "http://assets.example.org/",
            "https://127.0.0.1/",
            "https://a.local/",
            "https://u@other.example.org/",
            "https://other.example.org:9000/",
        ] {
            assert!(!Mode::Classic.permits_request(&base, &Url::parse(u).unwrap()))
        }
    }
    #[test]
    fn credentialed_fetch_requires_explicit_consent() {
        let origin = "https://video.example.org";
        for (allowed, credentials, ok) in [
            (origin, "true", true),
            (origin, "false", false),
            ("*", "true", false),
            ("https://other.example.org", "true", false),
        ] {
            let mut response = ScriptHeaders::default();
            response.read(format!("Access-Control-Allow-Origin: {allowed}\r\n").as_bytes());
            response
                .read(format!("Access-Control-Allow-Credentials: {credentials}\r\n").as_bytes());
            response.read(b"Access-Control-Allow-Methods: POST\r\n");
            response.read(b"Access-Control-Allow-Headers: *\r\n");
            response.read(b"\r\n");
            assert_eq!(response.allows_fetch(origin, Mode::Include), ok);
            assert!(!response.permits_preflight(
                origin,
                Mode::Include,
                "POST",
                &["content-type".into()]
            ));
        }
    }
    #[test]
    fn preflight_requires_origin_method_and_all_headers() {
        let mut h = ScriptHeaders::default();
        for line in [
            "HTTP/2 204",
            "Access-Control-Allow-Origin: https://origin.invalid",
            "Access-Control-Allow-Methods: GET, POST",
            "Access-Control-Allow-Headers: Content-Type, X-Track",
            "",
        ] {
            h.read(format!("{line}\r\n").as_bytes());
        }
        let origin = "https://origin.invalid";
        let fields = ["content-type".into(), "x-track".into()];
        assert!(h.permits_preflight(origin, Mode::Anonymous, "POST", &fields));
        assert!(!h.permits_preflight("https://other.invalid", Mode::Anonymous, "POST", &fields));
        assert!(!h.permits_preflight(origin, Mode::Anonymous, "DELETE", &fields));
        assert!(!h.permits_preflight(origin, Mode::Anonymous, "POST", &["x-unknown".into()]));
        h.read(b"HTTP/2 200\r\n");
        assert!(!h.permits_preflight(origin, Mode::Anonymous, "POST", &fields));
    }
    #[test]
    fn response_requires_explicit_opt_in_and_script_type() {
        let mut h = ScriptHeaders::default();
        let origin = "https://example.org";
        let mime = b"Content-Type: text/javascript; charset=utf-8\r\n";
        let corp = b"cross-origin-resource-policy: cross-origin\r\n";
        h.read(mime);
        h.read(corp);
        h.read(b"\r\n");
        assert!(h.permits(Mode::Classic, origin));
        assert!(!h.permits(Mode::Anonymous, origin));
        assert!(!h.permits(Mode::SameOrigin, origin));
        h.read(b"HTTP/2 200\r\n");
        h.read(mime);
        h.read(b"Access-Control-Allow-Origin: https://example.org\r\n");
        h.read(b"\r\n");
        assert!(!h.permits(Mode::Classic, origin));
        assert!(h.permits(Mode::Anonymous, origin));
        assert!(!h.permits(Mode::Anonymous, "https://other.org"));
        for bad in [
            vec![mime.as_slice()],
            vec![mime, corp, corp],
            vec![b"Content-Type: text/plain\r\n", corp.as_slice()],
            vec![
                mime.as_slice(),
                b"Cross-Origin-Resource-Policy: same-site\r\n",
            ],
        ] {
            h.read(b"HTTP/2 200\r\n");
            for line in bad {
                h.read(line);
            }
            h.read(b"\r\n");
            assert!(!h.permits(Mode::Classic, origin))
        }
    }
}
