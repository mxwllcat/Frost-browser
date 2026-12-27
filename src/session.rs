use super::{c_char, CString, Flow, Ptr};
use serde_json::{json, Value as V};
use std::os::{
    fd::{AsRawFd, OwnedFd},
    unix::net::UnixStream,
};
use std::sync::{
    mpsc::{sync_channel, Receiver, SyncSender},
    Arc, Mutex,
};
use std::{
    ffi::CStr,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
};
extern "C" {
    fn page_canvas(ui: Ptr, bg: *const c_char, fg: *const c_char);
    fn card(
        ui: Ptr,
        text: *const c_char,
        bg: *const c_char,
        fg: *const c_char,
        radius: i32,
        pad: i32,
        flags: i32,
    ) -> i32;
    fn begin_panel(
        ui: Ptr,
        width: i32,
        radius: i32,
        pad: i32,
        bg: *const c_char,
        center: i32,
    ) -> i32;
    fn end_panel(ui: Ptr, index: i32);
    fn page_title(ui: Ptr, value: *const c_char);
    fn trace_line(ui: Ptr, value: *const c_char);
    fn control(
        ui: Ptr,
        id: u32,
        kind: i32,
        text: *const c_char,
        placeholder: *const c_char,
        flags: i32,
    );
}
type FrameSlots = Arc<Mutex<[Option<crate::mse::Frame>; 4]>>;

// Always drain the pixel stream, including during long DOM or network jobs.
// Keep just the newest frame for each media element. A separate bounded
// channel retains document replies in protocol order and provides backpressure.
fn read_worker(pipe: ChildStdout, replies: SyncSender<String>, frames: FrameSlots) -> Option<()> {
    let mut pipe = BufReader::new(pipe);
    let mut line = String::new();
    loop {
        line.clear();
        let size = pipe
            .by_ref()
            .take(8 * 1024 * 1024)
            .read_line(&mut line)
            .ok()?;
        if size == 0 || !line.ends_with('\n') {
            return None;
        }
        if let Some(header) = line.strip_prefix("@frame ") {
            let frame = crate::mse::Frame::read(header, &mut pipe)?;
            let index = frame.id as usize - 1;
            frames.lock().ok()?[index] = Some(frame);
        } else {
            replies.send(std::mem::take(&mut line)).ok()?;
        }
    }
}
struct Page {
    input: UnixStream,
    child: Child,
    replies: Receiver<String>,
    fields: V,
    snapshot: Arc<V>,
    delay: u32,
    unchanged: bool,
    preview: bool,
    frames: FrameSlots,
    toggle: Option<u32>,
    resources: Vec<V>,
    messages: Vec<V>,
}
impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Page {
    fn send(&mut self, v: &V) -> Option<()> {
        let input = &mut self.input;
        // An early frame and the completed document share a single request.
        // The next timer tick drains the reply before any new action is sent.
        let resume = std::mem::take(&mut self.preview);
        if !resume {
            writeln!(input, "{v}").ok()?;
        }
        let buf = loop {
            let record = self.replies.recv().ok()?;
            if let Some(item) = record.strip_prefix("@net ") {
                self.resources.push(serde_json::from_str(item).ok()?);
            } else {
                break record;
            }
        };
        let response = if let Some(part) = buf.strip_prefix("@preview ") {
            self.preview = true;
            part
        } else {
            &buf
        };
        let mut next: V = serde_json::from_str(response).ok()?;
        self.messages.append(next[2].as_array_mut()?);
        self.unchanged = next[1].is_null() && self.snapshot[0] == next[0] && v["id"] == 0;
        self.delay = next[3].as_u64().unwrap_or(0) as u32;
        if !self.unchanged {
            self.snapshot = Arc::new(next);
        }
        self.snapshot[1].as_array()?;
        Some(())
    }
    fn spawn() -> Option<Self> {
        let (input, rx) = UnixStream::pair().ok()?;
        let mut child = Command::new(std::env::current_exe().ok()?)
            .arg("--worker")
            .env("FROST_ASYNC_FRAMES", "1")
            .stdin(OwnedFd::from(rx))
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let output = child.stdout.take()?;
        let (sender, replies) = sync_channel(4);
        let frames = FrameSlots::default();
        let latest = frames.clone();
        let page = Self {
            input,
            child,
            replies,
            fields: json!({}),
            snapshot: Arc::new(V::Null),
            delay: 0,
            unchanged: false,
            preview: false,
            frames,
            toggle: None,
            resources: vec![],
            messages: vec![],
        };
        std::thread::Builder::new()
            .name("glacier-output".into())
            .spawn(move || {
                read_worker(output, sender, latest);
            })
            .ok()?;
        Some(page)
    }
    fn start(mut request: V) -> Option<Self> {
        let mut page = Self::spawn()?;
        request["network"] = json!(true);
        request["early"] = json!(true);
        if page.send(&request).is_none() {
            let saved = std::mem::take(&mut page.resources);
            drop(page);
            page = Self::spawn()?;
            page.resources = saved;
            request["static"] = json!(true);
            request["network"] = json!(false);
            page.send(&request)?;
        }
        Some(page)
    }
}
#[no_mangle]
unsafe extern "C" fn page_resources(p: *mut Page, ui: Ptr) {
    unsafe extern "C" {
        fn net_record(
            t: Ptr,
            url: *const c_char,
            method: *const c_char,
            status: libc::c_long,
            version: libc::c_long,
            start: i64,
            end: i64,
            data: *const u8,
            len: usize,
            total: usize,
        );
    }
    for message in (*p).messages.drain(..) {
        trace_line(ui, c(s(&message)).as_ptr());
    }
    for r in (*p).resources.drain(..) {
        let encoded = s(&r[6]);
        let decoded;
        let body = if r[8] == true {
            let Ok(data) = (0..encoded.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(encoded.get(i..i + 2).ok_or(())?, 16).map_err(|_| ()))
                .collect::<Result<Vec<_>, _>>()
            else {
                continue;
            };
            decoded = data;
            decoded.as_slice()
        } else {
            encoded.as_bytes()
        };
        net_record(
            ui,
            c(s(&r[0])).as_ptr(),
            c(s(&r[1])).as_ptr(),
            r[2].as_i64().unwrap_or_default() as _,
            r[3].as_i64().unwrap_or_default() as _,
            r[4].as_i64().unwrap_or_default(),
            r[5].as_i64().unwrap_or_default(),
            body.as_ptr(),
            body.len(),
            r[7].as_u64().unwrap_or_default() as usize,
        );
    }
}
#[no_mangle]
unsafe extern "C" fn page_start(
    url: *const c_char,
    bytes: *const u8,
    len: usize,
    dark: i32,
    viewport: i32,
    height: i32,
    motion: i32,
    timing: *const i64,
) -> *mut Page {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let html = String::from_utf8_lossy(std::slice::from_raw_parts(bytes, len));
    Page::start(json!({
        "url": CStr::from_ptr(url).to_string_lossy(),
        "html":html,"dark":dark!=0,"viewport":viewport,"height":height,
        "motion":motion!=0,
        "timing":{"navigationStart":*timing,"responseStart":*timing.add(1),"responseEnd":*timing.add(2)}
    }))
    .map_or(std::ptr::null_mut(), |p| Box::into_raw(Box::new(p)))
}
#[no_mangle]
unsafe extern "C" fn page_free(p: *mut Page) {
    if !p.is_null() {
        drop(Box::from_raw(p))
    }
}
#[no_mangle]
unsafe extern "C" fn page_field(p: *mut Page, id: u32, value: *const c_char) {
    let p = &mut *p;
    p.fields[id.to_string()] = json!(CStr::from_ptr(value).to_string_lossy());
}
#[no_mangle]
unsafe extern "C" fn page_navigation(p: *const Page) -> *const c_char {
    unsafe extern "C" {
        fn g_strdup(s: *const c_char) -> *const c_char;
    }
    (*p).snapshot
        .get(4)
        .and_then(V::as_str)
        .map_or(std::ptr::null(), |url| g_strdup(c(url).as_ptr()))
}
#[no_mangle]
unsafe extern "C" fn page_action(p: *mut Page, id: u32) -> i32 {
    let p = &mut *p;
    let fields = std::mem::replace(&mut p.fields, json!({}));
    if p.preview && id != 0 && p.send(&V::Null).is_none() {
        return 0;
    }
    let toggle = std::mem::take(&mut p.toggle);
    p.send(&json!({"id":id,"fields":fields,"toggle":toggle}))
        .is_some() as i32
}
fn s(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
fn c(v: &str) -> CString {
    CString::new(v.replace('\0', "�")).unwrap()
}
#[no_mangle]
unsafe extern "C" fn page_draw(p: *mut Page, ui: Ptr) {
    let snap = &(*p).snapshot;
    page_title(ui, c(s(&snap[0])).as_ptr());
    let mut flow = Flow::default();
    let mut parents = vec![];
    let mut panels = vec![];
    let mut skip = None;
    let mut controls = 0;
    let mut cards = 0;
    let rows = snap[1].as_array().unwrap();
    if crate::layout::draw(ui, rows) {
        return;
    }
    for (i, r) in rows.iter().enumerate().take(24000) {
        let parent = r[0].as_u64().unwrap_or_default() as usize;
        while parents.last().is_some_and(|&n| n != parent) {
            if parents.last() == skip.as_ref() {
                skip = None
            }
            parents.pop();
            if let Some(index) = panels.pop() {
                end_panel(ui, index);
            }
            flow.event(ui, 2, [""; 5])
        }
        let tag = s(&r[1]);
        let a = &r[2];
        if tag == "#text" {
            if skip.is_none() {
                flow.event(ui, 1, [s(&r[3]), "", "", "", ""])
            }
            continue;
        }
        if parents.len() > 128 {
            break;
        }
        parents.push(i + 1);
        panels.push(-1);
        let hidden = skip.is_some()
            || a.get("hidden").is_some()
            || s(&a["type"]) == "hidden"
            || tag == "dialog" && a.get("open").is_none();
        let href = match tag {
            "img" => s(&a["src"]),
            "a" => s(&a["href"]),
            _ => "",
        };
        flow.event(
            ui,
            0,
            [
                tag,
                s(&a["id"]),
                s(&a["class"]),
                if hidden {
                    "display:none"
                } else {
                    s(&a["style"])
                },
                href,
            ],
        );
        if a["align"] == "center" {
            let style = flow.stack.last_mut().unwrap();
            style.flags = (style.flags & !96) | 32;
        }
        if flow.stack.last().unwrap().hidden || controls >= 128 {
            continue;
        }
        let style = flow.stack.last().unwrap().clone();
        if tag == "body" {
            page_canvas(ui, c(&style.background).as_ptr(), c(&style.color).as_ptr());
        }
        let css = s(&a["style"]);
        let full_center = css
            .split(';')
            .any(|p| matches!(p.trim(), "place-items:center" | "place-content:center"))
            && (tag == "main" || tag == "body" || css.contains("height:100"));
        if full_center {
            begin_panel(ui, 0, 0, 0, c("").as_ptr(), 1);
        }
        if style.column > 0 && style.block && css.contains("background") && css.contains("width:") {
            let px = |name: &str| {
                css.split(';')
                    .rev()
                    .find_map(|p| {
                        p.trim()
                            .strip_prefix(name)?
                            .split_whitespace()
                            .next()?
                            .strip_suffix("px")?
                            .parse::<i32>()
                            .ok()
                    })
                    .unwrap_or(0)
                    .clamp(0, 40)
            };
            *panels.last_mut().unwrap() = begin_panel(
                ui,
                style.column,
                px("border-radius:"),
                px("padding:"),
                c(&style.background).as_ptr(),
                0,
            );
        }
        if cards < 160 && style.block {
            if let Some((text, radius, pad)) = card_content(rows, i) {
                if card(
                    ui,
                    c(&text).as_ptr(),
                    c(&style.background).as_ptr(),
                    c(&style.color).as_ptr(),
                    radius,
                    pad,
                    style.flags,
                ) != 0
                {
                    flow.line = true;
                    skip = Some(i + 1);
                    cards += 1;
                    continue;
                }
            }
        }
        let kind = match tag {
            "input" if s(&a["type"]) == "password" => 2,
            "input" if matches!(s(&a["type"]), "submit" | "button") => 3,
            "input" | "textarea" => 1,
            "button" => 3,
            "a" if a.get("data-link").is_some() => 3,
            _ => continue,
        };
        let Ok(id) = s(&a["data-frost"]).parse() else {
            continue;
        };
        let mut value = s(&a["value"]).to_owned();
        if kind == 3 {
            let mut depth = vec![i + 1];
            for (j, n) in rows.iter().enumerate().skip(i + 1).take(100) {
                while depth
                    .last()
                    .is_some_and(|&x| Some(x) != n[0].as_u64().map(|x| x as usize))
                {
                    depth.pop();
                }
                if depth.is_empty() {
                    break;
                }
                if n[1] == "#text" {
                    value.push_str(s(&n[3]))
                } else {
                    depth.push(j + 1)
                }
            }
            if value.trim().is_empty() {
                value = s(&a["aria-label"]).into()
            }
            if value.is_empty() {
                value = "→".into()
            }
        }
        if kind != 3 {
            flow.newline(ui)
        }
        if kind == 3 {
            value = value.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        control(
            ui,
            id,
            kind,
            c(&value).as_ptr(),
            c(s(&a["placeholder"])).as_ptr(),
            style.layout(),
        );
        flow.line = true;
        if kind != 3 {
            flow.newline(ui)
        }
        skip = Some(i + 1);
        controls += 1;
    }
    for i in panels {
        end_panel(ui, i);
    }
}

// Keep interactive descendants in the normal flow so they retain their handlers.
fn card_content(rows: &[V], index: usize) -> Option<(String, i32, i32)> {
    let css = s(&rows[index][2]["style"]);
    let prop = |name: &str| {
        css.split(';')
            .rev()
            .filter_map(|x| x.split_once(':'))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim())
    };
    prop("background").or_else(|| prop("background-color"))?;
    let px = |name: &str| {
        prop(name)?
            .split_whitespace()
            .next()?
            .strip_suffix("px")?
            .parse::<i32>()
            .ok()
    };
    let radius = px("border-radius")?.clamp(1, 36);
    let pad = px("padding")?.clamp(1, 20);
    let mut result = String::new();
    for row in &rows[index + 1..] {
        if row[0].as_u64()? <= index as u64 {
            break;
        }
        if row[2].get("hidden").is_some() || s(&row[2]["style"]).contains("display:none") {
            return None;
        }
        match s(&row[1]) {
            "#text" => {
                let text = s(&row[3]);
                if !text.trim().is_empty() {
                    result.push_str(text)
                }
            }
            "div" | "p" | "br" => {
                if !result.is_empty() {
                    result.push('\n')
                }
            }
            "span" | "time" => {}
            _ => return None,
        }
        if result.len() > 4096 {
            return None;
        }
    }
    if result.trim().is_empty() {
        return None;
    }
    Some((result, radius, pad))
}

#[no_mangle]
unsafe extern "C" fn page_reflow(p: *mut Page, ui: Ptr) {
    if let Some(rows) = (&*p).snapshot[1].as_array() {
        crate::layout::draw(ui, rows);
    }
}

#[no_mangle]
unsafe extern "C" fn page_socket(p: *mut Page) -> i32 {
    (*p).input.as_raw_fd()
}

#[no_mangle]
unsafe extern "C" fn page_delay(p: *mut Page) -> u32 {
    (*p).delay
}
#[no_mangle]
unsafe extern "C" fn page_idle(p: *mut Page) -> i32 {
    (*p).unchanged as i32
}

// Inspect the same post-cascade rows used by both renderers. Never print form data.
fn inspect_css(rows: &[V], query: &str) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let filter = query.trim().to_lowercase();
    for row in rows {
        let tag = s(&row[1]);
        if tag == "#text" {
            continue;
        }
        let a = &row[2];
        let mut selector = tag.to_owned();
        if let Some(id) = a["id"].as_str() {
            write!(selector, "#{id}").unwrap()
        }
        for name in s(&a["class"]).split_whitespace() {
            write!(selector, ".{name}").unwrap()
        }
        let style = s(&a["style"]);
        if style.is_empty()
            || (!filter.is_empty()
                && !selector.to_lowercase().contains(&filter)
                && !style.to_lowercase().contains(&filter))
        {
            continue;
        }
        writeln!(text, "{selector}  {{").unwrap();
        for decl in style.split(';').filter(|v| !v.is_empty()) {
            if let Some((key, value)) = decl.split_once(':') {
                writeln!(text, "    {key}: {value};").unwrap();
            }
        }
        text.push_str("}\n\n");
        if text.len() > 256 * 1024 {
            text.push_str("Список сокращён. Уточните фильтр.");
            break;
        }
    }
    if text.is_empty() {
        text.push_str("Нет подходящих стилей")
    }
    text
}
#[no_mangle]
unsafe extern "C" fn page_snapshot(p: *const Page) -> *const V {
    Arc::into_raw((*p).snapshot.clone())
}
#[no_mangle]
unsafe extern "C" fn snapshot_free(snapshot: *const V) {
    if !snapshot.is_null() {
        drop(Arc::from_raw(snapshot))
    }
}
#[no_mangle]
unsafe extern "C" fn page_css(p: *const V, query: *const c_char, view: Ptr) {
    extern "C" {
        fn inspector_text(view: Ptr, value: *const c_char);
    }
    if let Some(rows) = (&*p)[1].as_array() {
        let text = inspect_css(rows, &CStr::from_ptr(query).to_string_lossy());
        inspector_text(view, c(&text).as_ptr())
    }
}
#[test]
fn css_filter_only_lists_styles() {
    let rows = json!([[0,"input",{"id":"name","class":"a b","value":"private","style":"color:red;"},""],[0,"div",{"style":"width:100%;"},""]]);
    let found = inspect_css(rows.as_array().unwrap(), "#NAME");
    assert!(found.contains("input#name.a.b") && found.contains("color: red;"));
    assert!(!found.contains("private") && !found.contains("width"));
}

fn markup(rows: &[V]) -> String {
    use std::fmt::Write;
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
    let mut result = String::new();
    let mut stack: Vec<(usize, &str)> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let parent = row[0].as_u64().unwrap_or_default() as usize;
        while stack.last().is_some_and(|(id, _)| *id != parent) {
            let (_, name) = stack.pop().unwrap();
            writeln!(result, "{}</{name}>", "  ".repeat(stack.len())).unwrap();
        }
        let name = s(&row[1]);
        let indent = "  ".repeat(stack.len());
        if name == "#text" {
            if !s(&row[3]).trim().is_empty() {
                writeln!(result, "{indent}{}", escape(s(&row[3]))).unwrap();
            }
            continue;
        }
        write!(result, "{indent}<{name}").unwrap();
        if let Some(attrs) = row[2].as_object() {
            for (key, value) in attrs {
                if key.starts_with("data-frost")
                    || key == "value" && matches!(name, "input" | "textarea")
                    || key == "style" && s(value).is_empty()
                {
                    continue;
                }
                write!(result, " {key}=\"{}\"", escape(s(value))).unwrap();
            }
        }
        result.push_str(">\n");
        if !matches!(
            name,
            "area"
                | "base"
                | "br"
                | "col"
                | "embed"
                | "hr"
                | "img"
                | "input"
                | "link"
                | "meta"
                | "param"
                | "source"
                | "track"
                | "wbr"
        ) {
            stack.push((i + 1, name))
        }
    }
    while let Some((_, name)) = stack.pop() {
        writeln!(result, "{}</{name}>", "  ".repeat(stack.len())).unwrap();
    }
    result
}
#[no_mangle]
unsafe extern "C" fn page_markup(p: *const Page) {
    extern "C" {
        fn set_markup(value: *const c_char);
    }
    if let Some(rows) = (&*p).snapshot[1].as_array() {
        set_markup(c(&markup(rows)).as_ptr())
    }
}
#[test]
fn markup_closes_elements_and_omits_input_data() {
    let rows = json!([[0,"body",{},""],[1,"p",{"class":"card"},""],[2,"#text",{},"a & b"],[1,"input",{"value":"secret","data-frost":"2"},""]]);
    assert_eq!(
        markup(rows.as_array().unwrap()),
        "<body>\n  <p class=\"card\">\n    a &amp; b\n  </p>\n  <input>\n</body>\n"
    );
}

#[no_mangle]
unsafe extern "C" fn page_toggle(p: *mut Page, id: u32) {
    (*p).toggle = Some(id);
}
#[no_mangle]
unsafe extern "C" fn page_present(p: *const Page, ui: Ptr) {
    unsafe extern "C" {
        fn video_subscribe(t: Ptr, frames: *const std::ffi::c_void);
    }
    video_subscribe(ui, std::ptr::addr_of!((*p).frames).cast())
}
#[no_mangle]
unsafe extern "C" fn frame_subscribe(slots: *const FrameSlots) -> *mut FrameSlots {
    Box::into_raw(Box::new((*slots).clone()))
}
#[no_mangle]
unsafe extern "C" fn frame_release(slots: *mut FrameSlots) {
    drop(Box::from_raw(slots))
}
#[no_mangle]
unsafe extern "C" fn frame_display(slots: *const FrameSlots, id: u32, video: Ptr) {
    unsafe extern "C" {
        fn video_rgb(video: Ptr, w: i32, h: i32, rgb: *const u8);
    }
    if !(1..=4).contains(&id) {
        return;
    }
    let frame = (*slots)
        .lock()
        .ok()
        .and_then(|mut set| set[(id - 1) as usize].take());
    if let Some(current) = frame {
        video_rgb(
            video,
            current.width,
            current.height,
            current.pixels.as_ptr(),
        )
    }
}
