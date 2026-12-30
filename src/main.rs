mod layout;
mod mse;
mod profile;
mod script_policy;
mod stream;
mod ws;
// Keep top-level navigations, parser resources and fetch on the same
// language preferences. Navigator exposes the same order to page scripts.
const ACCEPT_LANGUAGE: &std::ffi::CStr = c"Accept-Language: ru-RU, ru;q=0.9, en-US;q=0.8, en;q=0.7";

#[no_mangle]
pub extern "C" fn frost_language_header() -> *const std::ffi::c_char {
    ACCEPT_LANGUAGE.as_ptr()
}
fn default_headers() -> curl::easy::List {
    let mut list = curl::easy::List::new();
    list.append(
        ACCEPT_LANGUAGE
            .to_str()
            .expect("ASCII language preferences"),
    )
    .expect("HTTP header allocation");
    list
}
#[no_mangle]
pub extern "C" fn chrome_css() -> *const std::ffi::c_char {
    concat!(include_str!("../chrome.css"), "\0").as_ptr().cast()
}
mod metrics;
use std::ffi::{c_char, c_void, CString};
type Ptr = *mut c_void;
extern "C" {
    fn browser(url: *const c_char);
    fn emit(
        ui: Ptr,
        text: *const c_char,
        link: *const c_char,
        color: *const c_char,
        size: i32,
        flags: i32,
    );
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--worker") {
        engine::worker();
        return;
    }
    let mut args = std::env::args().skip(1);
    let mut url = args.next();
    if url.as_deref() == Some("--glacier-js") {
        std::env::set_var("FROST_GLACIER_JS", "1");
        url = args.next();
    }
    let url = CString::new(url.unwrap_or_default()).unwrap();
    unsafe { browser(url.as_ptr()) }
}
#[derive(Clone)]
struct Style {
    size: i32,
    flags: i32,
    color: String,
    background: String,
    link: String,
    block: bool,
    hidden: bool,
    column: i32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            size: 16,
            flags: 0,
            color: String::new(),
            background: String::new(),
            link: String::new(),
            block: false,
            hidden: false,
            column: 0,
        }
    }
}
impl Style {
    fn apply(&mut self, css: &str) {
        let inherited = self.size as f32;
        let mut width = 0;
        let mut left = false;
        let mut right = false;
        let mut center = false;
        for pair in css.split(';') {
            let Some((key, value)) = pair.split_once(':') else {
                continue;
            };
            let v = value.trim();
            match key.trim() {
                "display" => {
                    self.hidden |= v == "none";
                    self.block = matches!(
                        v,
                        "block" | "flex" | "grid" | "list-item" | "table" | "table-row"
                    )
                }
                "width" | "max-width" => {
                    if let Some(px) = v
                        .strip_suffix("px")
                        .and_then(|n| n.parse::<i32>().ok())
                        .filter(|n| *n >= 160)
                    {
                        width = if width == 0 { px } else { width.min(px) }
                    }
                }
                "margin" | "margin-inline" => {
                    let parts: Vec<_> = v.split_whitespace().collect();
                    right = parts.get(1).or(parts.first()) == Some(&"auto");
                    left = parts.get(3).unwrap_or(&if right { "auto" } else { "" }) == &"auto";
                }
                "margin-left" => left = v == "auto",
                "margin-right" => right = v == "auto",
                "place-items" | "place-content" | "justify-items" | "justify-content"
                | "align-items"
                    if v == "center" =>
                {
                    center = true
                }
                "text-align" => {
                    self.flags &= !96;
                    self.flags |= match v {
                        "center" => 32,
                        "right" => 64,
                        _ => 0,
                    };
                }
                "text-decoration" if v.contains("underline") => self.flags |= 16,
                "white-space" if v.starts_with("pre") => self.flags |= 4,
                "font-weight" if matches!(v, "normal" | "400") => self.flags &= !1,
                "align-self" if matches!(v, "flex-end" | "center" | "flex-start") => {
                    self.flags &= !96;
                    self.flags |= match v {
                        "center" => 32,
                        "flex-end" => 64,
                        _ => 0,
                    };
                }
                "background" | "background-color"
                    if v.len() <= 64 && !matches!(v, "inherit" | "transparent" | "none") =>
                {
                    self.background = v.to_owned()
                }
                "color" if v.len() <= 64 && !matches!(v, "inherit" | "currentColor") => {
                    self.color = v.to_owned()
                }
                "font-weight" if matches!(v, "bold" | "700" | "800" | "900") => self.flags |= 1,
                "font-style" if v == "italic" => self.flags |= 2,
                "font-size" => {
                    for (unit, factor) in [
                        ("rem", 16.),
                        ("em", inherited),
                        ("px", 1.),
                        ("%", inherited / 100.),
                    ] {
                        if let Some(n) = v
                            .strip_suffix(unit)
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|n| n.is_finite() && *n > 0.)
                        {
                            self.size = (n * factor).round().clamp(10., 48.) as i32;
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        if center {
            self.flags = (self.flags & !96) | 32;
        }
        if left && right && width == 0 {
            self.flags = (self.flags & !96) | 32;
        }
        if width > 0 && (left && right || self.flags & 32 != 0) {
            self.column = width.min(2400);
        }
    }
    fn layout(&self) -> i32 {
        self.flags | (self.column << 10)
    }
}
#[derive(Default)]
struct Flow {
    stack: Vec<Style>,
    rules: Vec<(String, String)>,
    space: bool,
    line: bool,
    images: usize,
}
impl Flow {
    fn write(&mut self, ui: Ptr, s: &Style, t: &str, image: bool) {
        if t.is_empty() {
            return;
        }
        let t = CString::new(t.replace('\0', "�")).unwrap();
        let link = CString::new(s.link.replace('\0', "�")).unwrap();
        let color =
            CString::new(format!("{}|{}", s.color, s.background).replace('\0', "�")).unwrap();
        unsafe {
            emit(
                ui,
                t.as_ptr(),
                link.as_ptr(),
                color.as_ptr(),
                s.size,
                s.layout() | if image { 8 } else { 0 },
            )
        }
        self.line = !t.as_bytes().ends_with(b"\n");
        self.space = false
    }
    fn newline(&mut self, ui: Ptr) {
        if self.line {
            self.write(ui, &Style::default(), "\n", false)
        }
    }
    fn event(&mut self, ui: Ptr, kind: i32, [tag, id, class, inline, url]: [&str; 5]) {
        if kind == 3 {
            for rule in tag.split('}') {
                if self.rules.len() >= 256 {
                    break;
                }
                if let Some((selector, css)) = rule.split_once('{') {
                    if selector.len() <= 128 && css.len() <= 1024 {
                        self.rules.push((selector.trim().into(), css.into()))
                    }
                }
            }
            return;
        }
        if kind == 2 {
            if let Some(s) = self.stack.pop() {
                if s.block && !s.hidden {
                    self.newline(ui)
                }
            }
            return;
        }
        let mut s = self.stack.last().cloned().unwrap_or_default();
        if kind == 1 {
            if s.hidden {
                return;
            }
            if s.flags & 4 != 0 {
                self.write(ui, &s, tag, false);
                return;
            }
            let mut buf = String::new();
            for c in tag.chars() {
                if c.is_ascii_whitespace() {
                    self.space = true
                } else {
                    if self.space && (self.line || !buf.is_empty()) {
                        buf.push(' ')
                    }
                    self.space = false;
                    buf.push(c)
                }
            }
            let trailing = self.space;
            self.write(ui, &s, &buf, false);
            self.space = trailing;
            return;
        }
        s.block = matches!(
            tag,
            "article"
                | "section"
                | "div"
                | "p"
                | "li"
                | "pre"
                | "tr"
                | "blockquote"
                | "header"
                | "footer"
                | "main"
                | "ul"
                | "ol"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        );
        match tag {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                s.flags |= 1;
                s.size = match tag {
                    "h1" => 32,
                    "h2" => 25,
                    _ => 20,
                }
            }
            "b" | "strong" => s.flags |= 1,
            "em" | "i" => s.flags |= 2,
            "pre" => s.flags |= 4 | 128,
            "a" => s.link = url.into(),
            _ => {}
        }
        for (selector, css) in &self.rules {
            if selector == tag
                || selector.strip_prefix('#') == Some(id)
                || selector
                    .strip_prefix('.')
                    .is_some_and(|c| class.split_whitespace().any(|x| x == c))
            {
                s.apply(css)
            }
        }
        if tag == "center" {
            s.block = true;
            s.flags = (s.flags & !96) | 32
        }
        let parent_hidden = s.hidden;
        s.apply(inline);
        if !parent_hidden {
            if let Some((_, v)) = inline
                .split(';')
                .rev()
                .filter_map(|d| d.split_once(':'))
                .find(|(k, _)| k.trim() == "display")
            {
                s.hidden = v.trim() == "none"
            }
        }
        if !s.hidden {
            if s.block {
                self.newline(ui)
            }
            match tag {
                "br" => self.write(ui, &s, "\n", false),
                "li" => self.write(ui, &s, "• ", false),
                "img" if !url.is_empty() && self.images < 8 => {
                    self.images += 1;
                    self.write(ui, &s, url, true)
                }
                "td" | "th" => self.space = true,
                _ => {}
            }
        }
        self.stack.push(s)
    }
}
mod css;
mod engine;
mod html;
mod session;
#[test]
fn css() {
    let mut s = Style::default();
    s.apply("color: red; font-size: 99px; display:none");
    assert!(s.hidden);
    assert_eq!(s.size, 48);
    assert_eq!(s.color, "red")
}
#[test]
fn centered_block() {
    let mut s = Style::default();
    s.apply("max-width:480px;margin:0 auto;font-size:1.25rem");
    assert_eq!(s.column, 480);
    assert_eq!(s.flags & 96, 0);
    assert_eq!(s.size, 20);
    s.apply("display:grid;place-items:center");
    assert_eq!(s.flags & 96, 32);
}
