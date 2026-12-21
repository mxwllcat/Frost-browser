use super::{c_char, CString, Flow, Ptr};
use serde_json::{json, Value as V};
use std::os::{
    fd::{AsRawFd, OwnedFd},
    unix::net::UnixStream,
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
struct Page {
    input: UnixStream,
    child: Child,
    output: BufReader<ChildStdout>,
    fields: V,
    snapshot: V,
    unchanged: bool,
}
impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Page {
    fn send(&mut self, v: V) -> Option<()> {
        let input = &mut self.input;
        writeln!(input, "{v}").ok()?;
        let mut buf = String::new();
        self.output
            .by_ref()
            .take(8 * 1024 * 1024)
            .read_line(&mut buf)
            .ok()?;
        let next: V = serde_json::from_str(&buf).ok()?;
        self.unchanged = next[1].is_null() && self.snapshot[0] == next[0] && v["id"] == 0;
        if self.unchanged {
            self.snapshot[3] = next[3].clone();
        } else {
            self.snapshot = next;
        }
        self.snapshot[1].as_array()?;
        Some(())
    }
    fn start(url: &str, html: &str, dark: bool, viewport: i32) -> Option<Self> {
        let (input, rx) = UnixStream::pair().ok()?;
        let mut child = Command::new(std::env::current_exe().ok()?)
            .arg("--worker")
            .stdin(OwnedFd::from(rx))
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let output = BufReader::new(child.stdout.take()?);
        let mut page = Self {
            input,
            child,
            output,
            fields: json!({}),
            snapshot: V::Null,
            unchanged: false,
        };
        page.send(json!({"url":url,"html":html,"dark":dark,"viewport":viewport}))?;
        Some(page)
    }
}
#[no_mangle]
unsafe extern "C" fn page_start(
    url: *const c_char,
    bytes: *const u8,
    len: usize,
    dark: i32,
    viewport: i32,
) -> *mut Page {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let html = String::from_utf8_lossy(std::slice::from_raw_parts(bytes, len));
    Page::start(
        &CStr::from_ptr(url).to_string_lossy(),
        &html,
        dark != 0,
        viewport,
    )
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
unsafe extern "C" fn page_action(p: *mut Page, id: u32) -> i32 {
    let p = &mut *p;
    let fields = std::mem::replace(&mut p.fields, json!({}));
    p.send(json!({"id":id,"fields":fields})).is_some() as i32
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
    if let Some(logs) = snap[2].as_array() {
        for l in logs {
            trace_line(ui, c(s(l)).as_ptr())
        }
    }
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
    (&*p).snapshot[3].as_u64().unwrap_or(0) as u32
}
#[no_mangle]
unsafe extern "C" fn page_idle(p: *mut Page) -> i32 {
    (*p).unchanged as i32
}
