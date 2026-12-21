use super::{c_char, CString, Ptr};
use serde_json::Value as V;
use std::collections::HashMap;
use taffy::prelude::*;
#[repr(C)]
struct Paint {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    size: i32,
    radius: i32,
    flags: i32,
    id: u32,
    text: *const c_char,
    fg: *const c_char,
    bg: *const c_char,
    url: *const c_char,
    hint: *const c_char,
}
extern "C" {
    fn viewport(ui: Ptr, axis: i32) -> i32;
    fn text_extent(ui: Ptr, text: *const c_char, size: i32, flags: i32, limit: i32, out: *mut i32);
    fn scene_open(ui: Ptr, w: i32, h: i32);
    fn scene_item(ui: Ptr, p: *const Paint);
    fn scene_close(ui: Ptr);
}
pub fn px(v: &str, em: f32) -> Option<f32> {
    if v == "0" {
        return Some(0.);
    }
    for (unit, scale) in [("rem", 16.), ("em", em), ("px", 1.)] {
        if let Some(n) = v
            .strip_suffix(unit)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|x| x.is_finite())
        {
            return Some((n * scale).clamp(-2048., 8192.));
        }
    }
    None
}
fn dimension<T: FromLength + FromPercent + TaffyAuto>(v: &str, em: f32) -> T {
    if let Some(n) = px(v, em) {
        length(n)
    } else if let Some(n) = v
        .strip_suffix('%')
        .and_then(|x| x.parse::<f32>().ok())
        .filter(|x| x.is_finite())
    {
        percent((n / 100.).clamp(0., 10.))
    } else {
        auto()
    }
}
fn sides(v: &str) -> [&str; 4] {
    let mut it = v.split_whitespace();
    let a = it.next().unwrap_or("0");
    let b = it.next().unwrap_or(a);
    [a, b, it.next().unwrap_or(a), it.next().unwrap_or(b)]
}
fn align(v: &str) -> Option<AlignItems> {
    Some(match v {
        "center" => AlignItems::Center,
        "flex-end" | "end" => AlignItems::FlexEnd,
        "start" | "flex-start" => AlignItems::FlexStart,
        "stretch" => AlignItems::Stretch,
        _ => return None,
    })
}
fn tracks(v: &str) -> Vec<GridTemplateComponent<String>> {
    v.split_whitespace()
        .take(24)
        .map(|t| {
            if let Some(n) = px(t, 16.) {
                length(n)
            } else if let Some(n) = t
                .strip_suffix("fr")
                .and_then(|n| n.parse::<f32>().ok())
                .filter(|x| x.is_finite())
            {
                fr(n.clamp(0., 100.))
            } else {
                auto()
            }
        })
        .collect()
}
fn grid_area(template: &str, name: &str, style: &mut Style) {
    let mut x = 99;
    let mut y = 99;
    let mut right = 0;
    let mut bottom = 0;
    for (r, row) in template
        .split(['"', '\''])
        .skip(1)
        .step_by(2)
        .take(24)
        .enumerate()
    {
        for (c, cell) in row.split_whitespace().take(24).enumerate() {
            if cell == name {
                x = x.min(c);
                y = y.min(r);
                right = c + 1;
                bottom = r + 1
            }
        }
    }
    if x != 99 {
        style.grid_column = Line {
            start: line(x as i16 + 1),
            end: line(right as i16 + 1),
        };
        style.grid_row = Line {
            start: line(y as i16 + 1),
            end: line(bottom as i16 + 1),
        };
    }
}
#[derive(Clone, Default)]
struct Font {
    size: f32,
    flags: i32,
    fg: String,
    upper: bool,
}
#[derive(Default)]
struct BoxNode {
    font: Font,
    text: String,
    bg: String,
    href: String,
    hint: String,
    uid: u32,
    kind: i32,
    radius: i32,
    scroll: bool,
    end: bool,
    areas: String,
}
fn strval(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn clean(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn c(v: &str) -> CString {
    CString::new(v.replace('\0', "�")).unwrap()
}
struct Scene<'a> {
    rows: &'a [V],
    children: Vec<Vec<usize>>,
    tree: TaffyTree<usize>,
    boxes: Vec<BoxNode>,
    height: f32,
}
impl Scene<'_> {
    fn build(&mut self, i: usize, parent: usize, depth: usize) -> Option<NodeId> {
        if depth > 80 {
            return None;
        }
        let r = &self.rows[i];
        let a = &r[2];
        let tag = strval(&r[1]);
        let css = strval(&a["style"]);
        if a.get("hidden").is_some()
            || a["type"] == "hidden"
            || tag == "dialog"
            || tag == "option"
            || tag == "script"
        {
            return None;
        }
        let mut b = BoxNode {
            font: if depth == 0 {
                Font {
                    size: 16.,
                    fg: "#20252b".into(),
                    ..Default::default()
                }
            } else {
                self.boxes[parent].font.clone()
            },
            ..Default::default()
        };
        let mut st = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.,
            ..Default::default()
        };
        let mut attrs = HashMap::new();
        for (k, v) in css.split(';').filter_map(|x| x.split_once(':')) {
            attrs.insert(k.trim(), v.trim());
        }
        let get = |k: &str| attrs.get(k).copied().unwrap_or("");
        if get("display") == "none" || get("max-height") == "0" || get("opacity") == "0" {
            return None;
        }
        if get("position") == "absolute" && tag == "span" && self.rows[parent][1] == "label" {
            return None;
        }
        let font = b.font.size;
        if tag == "#text" {
            b.text = clean(strval(&r[3]));
            if b.text.is_empty() {
                return None;
            }
        } else {
            if matches!(tag, "h1" | "h2" | "h3" | "h4" | "strong" | "b") {
                b.font.flags |= 1;
                b.font.size = match tag {
                    "h1" => 40.,
                    "h2" => 29.,
                    "h3" => 22.,
                    _ => font,
                }
            }
            if tag == "a" {
                b.href = strval(&a["href"]).to_owned();
                b.font.flags |= 2;
            }
            if tag == "button" || a.get("data-link").is_some() {
                b.uid = strval(&a["data-frost"]).parse().unwrap_or(0);
                b.href.clear();
                b.font.flags &= !2;
            }
            if tag == "a" && get("color").is_empty() && b.font.fg == "#20252b" {
                b.font.fg = "#1364b5".into()
            }
            if tag == "button" {
                st.align_items = Some(AlignItems::Center);
                st.justify_content = Some(JustifyContent::Center);
                st.min_size.height = length(30_f32);
                b.font.flags |= 4;
            }
            if matches!(tag, "input" | "textarea") {
                b.uid = strval(&a["data-frost"]).parse().unwrap_or(0);
                b.kind = if a["type"] == "password" { 2 } else { 1 };
                b.text = strval(&a["value"]).into();
                b.hint = strval(&a["placeholder"]).into();
                if b.hint.trim().is_empty() {
                    b.hint = self.children[parent]
                        .iter()
                        .filter(|&&k| {
                            self.rows[k][1] == "span"
                                && strval(&self.rows[k][2]["style"]).contains("position:absolute")
                        })
                        .find_map(|&k| {
                            self.children[k]
                                .first()
                                .map(|&j| strval(&self.rows[j][3]).to_owned())
                        })
                        .unwrap_or_default();
                }
                st.min_size.height = length(36_f32);
                st.size.width = percent(1_f32)
            }
            if tag == "select" {
                b.text = self.children[i]
                    .iter()
                    .find(|&&j| {
                        self.rows[j][2].get("selected").is_some()
                            || self.rows[j][2]["value"] == a["data-current-lang"]
                    })
                    .or(self.children[i].first())
                    .and_then(|&j| self.children[j].first())
                    .map(|&j| format!("{}  ▾", clean(strval(&self.rows[j][3]))))
                    .unwrap_or_default();
                b.bg = "#e9edf1".into();
            }
            if matches!(tag, "svg" | "canvas" | "video") {
                let (w, h) = match tag {
                    "svg" => (24., 24.),
                    "video" => (480., 270.),
                    _ => (300., 150.),
                };
                let dim = |key: &str, default: f32| {
                    strval(&a[key])
                        .trim_end_matches("px")
                        .parse::<f32>()
                        .unwrap_or(default)
                        .clamp(1., 4096.)
                };
                st.size.width = length(dim("width", w));
                st.size.height = length(dim("height", h));
                st.max_size.width = percent(1_f32);
                if tag == "video" {
                    b.kind = 5;
                    b.hint = strval(&a["src"]).into();
                } else {
                    b.kind = 4;
                    b.hint = strval(&r[3]).into();
                    if tag == "svg" {
                        for k in ["fill", "stroke"] {
                            let value = get(k);
                            if !value.is_empty()
                                && a.get(k).is_none()
                                && value
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || b"#(),. %".contains(&c))
                            {
                                b.hint =
                                    b.hint
                                        .replacen("<svg ", &format!("<svg {k}=\"{value}\" "), 1);
                            }
                        }
                    }
                }
            }
            if tag == "img" {
                b.kind = 3;
                b.href = strval(&a["src"]).into();
                st.size.width = length(64_f32);
                st.size.height = length(64_f32);
            }
            if tag == "br" {
                st.size.width = percent(1_f32);
                st.size.height = length(2_f32)
            }
            if matches!(
                tag,
                "label"
                    | "span"
                    | "p"
                    | "a"
                    | "li"
                    | "small"
                    | "strong"
                    | "button"
                    | "h1"
                    | "h2"
                    | "h3"
            ) && get("display") != "block"
            {
                st.flex_direction = FlexDirection::Row;
                st.flex_wrap = FlexWrap::Wrap;
                st.gap.width = length(4_f32);
                st.align_items = Some(AlignItems::Center);
            }
            if matches!(get("display"), "flex" | "inline-flex") {
                st.flex_direction = FlexDirection::Row;
                st.flex_wrap = FlexWrap::NoWrap;
                st.gap.width = length(0_f32);
                st.align_items = None;
            }
            if get("display") == "grid" {
                st.display = Display::Grid;
                st.grid_template_columns = tracks(get("grid-template-columns"));
                st.grid_template_rows = tracks(get("grid-template-rows"));
                b.areas = get("grid-template-areas").into();
            }
            if !get("grid-area").is_empty() {
                grid_area(&self.boxes[parent].areas, get("grid-area"), &mut st)
            }
            if tag == "body" {
                st.size.width = percent(1_f32);
                st.min_size.height = length(self.height)
            }
            if depth > 0 && self.boxes[parent].areas.is_empty() {
                st.flex_shrink = 1.
            }
            if matches!(tag, "ul" | "ol") {
                st.padding.left = length(12_f32)
            }
            if get("display") == "flex" && get("flex-direction").starts_with("column") {
                st.flex_direction = FlexDirection::Column
            }
            for decl in css.split(';') {
                let Some((k, v)) = decl.split_once(':') else {
                    continue;
                };
                let v = v.trim();
                let n = px(v, font).unwrap_or(0.);
                match k.trim() {
                    "font-size" => {
                        if n > 0. {
                            b.font.size = n.clamp(10., 82.)
                        }
                    }
                    "font-weight" => {
                        if matches!(v, "bold" | "600" | "700" | "800" | "900") {
                            b.font.flags |= 1
                        } else {
                            b.font.flags &= !1
                        }
                    }
                    "text-decoration" if v == "none" => b.font.flags &= !2,
                    "text-transform" => b.font.upper = v == "uppercase",
                    "text-align" => {
                        b.font.flags &= !12;
                        b.font.flags |= match v {
                            "center" => 4,
                            "right" => 8,
                            _ => 0,
                        };
                    }
                    "color" if !matches!(v, "inherit" | "currentColor") => b.font.fg = v.into(),
                    "background" | "background-color" if v != "transparent" && v != "none" => {
                        b.bg = v.into()
                    }
                    "border-radius" => {
                        b.radius = px(
                            v.split_whitespace().find(|s| *s != "0").unwrap_or("0"),
                            font,
                        )
                        .unwrap_or(0.) as i32
                    }
                    "width" => st.size.width = dimension(v, font),
                    "height" => st.size.height = dimension(v, font),
                    "min-width" => st.min_size.width = dimension(v, font),
                    "min-height" => st.min_size.height = dimension(v, font),
                    "max-width" => st.max_size.width = dimension(v, font),
                    "max-height" => st.max_size.height = dimension(v, font),
                    "margin" => {
                        let [top, right, bottom, left] = sides(v).map(|s| dimension(s, font));
                        st.margin = Rect {
                            top,
                            right,
                            bottom,
                            left,
                        }
                    }
                    "padding" => {
                        let [top, right, bottom, left] =
                            sides(v).map(|s| length(px(s, font).unwrap_or(0.).max(0.)));
                        st.padding = Rect {
                            top,
                            right,
                            bottom,
                            left,
                        }
                    }
                    "padding-left" => st.padding.left = length(n),
                    "padding-right" => st.padding.right = length(n),
                    "padding-top" => st.padding.top = length(n),
                    "padding-bottom" => st.padding.bottom = length(n),
                    "margin-left" => st.margin.left = dimension(v, font),
                    "margin-right" => st.margin.right = dimension(v, font),
                    "margin-top" => st.margin.top = dimension(v, font),
                    "margin-bottom" => st.margin.bottom = dimension(v, font),
                    "gap" => {
                        st.gap = Size {
                            width: length(n),
                            height: length(n),
                        }
                    }
                    "row-gap" => st.gap.height = length(n),
                    "column-gap" => st.gap.width = length(n),
                    "flex-direction" => {
                        st.flex_direction = match v {
                            "column" => FlexDirection::Column,
                            "row-reverse" => FlexDirection::RowReverse,
                            "column-reverse" => FlexDirection::ColumnReverse,
                            _ => FlexDirection::Row,
                        }
                    }
                    "flex-wrap" => {
                        st.flex_wrap = if v == "wrap" {
                            FlexWrap::Wrap
                        } else {
                            FlexWrap::NoWrap
                        }
                    }
                    "flex" | "flex-grow" => {
                        st.flex_grow = if v == "auto" {
                            1.
                        } else {
                            v.split_whitespace()
                                .next()
                                .and_then(|v| v.parse::<f32>().ok())
                                .filter(|x| x.is_finite())
                                .unwrap_or(0.)
                                .clamp(0., 100.)
                        };
                        if v == "none" {
                            st.flex_shrink = 0.
                        } else if k == "flex" && st.flex_grow > 0. && v != "auto" {
                            st.flex_basis = length(0_f32);
                            st.flex_shrink = 1.
                        }
                    }
                    "flex-shrink" if v == "0" => st.flex_shrink = 0.,
                    "align-items" => st.align_items = align(v),
                    "align-self" => st.align_self = align(v),
                    "justify-items" => st.justify_items = align(v),
                    "place-items" => {
                        st.align_items = align(v);
                        st.justify_items = align(v)
                    }
                    "justify-content" => {
                        st.justify_content = match v {
                            "center" => Some(JustifyContent::Center),
                            "flex-end" | "end" => Some(JustifyContent::FlexEnd),
                            "space-between" => Some(JustifyContent::SpaceBetween),
                            "space-around" => Some(JustifyContent::SpaceAround),
                            _ => None,
                        }
                    }
                    "overflow-y" | "overflow" if matches!(v, "auto" | "scroll") => {
                        b.scroll = true;
                        b.end = a["data-frost-end"] == "1";
                        st.min_size.height = length(0_f32);
                        st.overflow.y = taffy::style::Overflow::Scroll;
                    }
                    _ => {}
                }
            }
            if get("width").is_empty()
                && get("max-width").ends_with("px")
                && get("margin").ends_with("auto")
            {
                st.size.width = percent(1_f32);
            }
            if get("place-items") == "center" {
                b.font.flags |= 4
            }
            if tag == "body" && get("height").is_empty() {
                st.size.height = auto();
            }
            if tag == "main" && get("height").is_empty() && get("min-height").is_empty() {
                st.flex_basis = auto();
                st.flex_shrink = 0.;
            }
            if b.kind == 3 && get("height") == "100%" && get("width") == "100%" {
                if b.radius == 0 {
                    b.radius = self.boxes[parent].radius;
                }
                st.size.width = percent(1_f32);
                st.size.height = percent(1_f32);
            }
            if b.uid > 0 && tag == "button" && self.children[i].is_empty() {
                b.text = strval(&a["aria-label"]).into();
                b.font.size = 12.;
            }
            if b.text.is_empty() && a.get("data-icon").is_some() && self.children[i].is_empty() {
                b.text = match strval(&a["data-icon"]) {
                    "chat" => "◫",
                    "send" => "➤",
                    "home" => "⌂",
                    "person" => "♙",
                    "settings" => "⚙",
                    "logout" => "↪",
                    "heart" => "♡",
                    "menu" => "☰",
                    "trash" => "×",
                    "link" => "↗",
                    _ => "",
                }
                .into();
            }
            if b.font.flags & 4 != 0
                && st.flex_direction == FlexDirection::Row
                && st.justify_content.is_none()
            {
                st.justify_content = Some(JustifyContent::Center)
            }
            if b.kind == 3 && get("height").is_empty() {
                st.size.height = st.size.width
            }
            if b.kind == 0 && b.text.is_empty() && self.children[i].len() == 1 {
                let child = &self.rows[self.children[i][0]];
                if child[1] == "#text" {
                    b.text = clean(strval(&child[3]));
                }
            }
        }
        if b.font.upper {
            b.text = b.text.to_uppercase()
        }
        if b.font.fg == "inherit" {
            b.font.fg = "#20252b".into()
        }
        let leaf = !b.text.is_empty() || b.kind != 0;
        self.boxes[i] = b;
        if leaf {
            return self.tree.new_leaf_with_context(st, i).ok();
        }
        let mut ids = vec![];
        for j in self.children[i].clone() {
            if let Some(id) = self.build(j, i, depth + 1) {
                ids.push(id)
            }
        }
        let id = self.tree.new_with_children(st, &ids).ok()?;
        self.tree.set_node_context(id, Some(i)).ok()?;
        Some(id)
    }
}
impl Scene<'_> {
    fn paint(&self, ui: Ptr, id: NodeId, left: f32, top: f32) {
        let l = self.tree.layout(id).unwrap();
        let b = &self.boxes[*self.tree.get_node_context(id).unwrap()];
        let x = left + l.location.x;
        let y = top + l.location.y;
        let w = l.size.width;
        let h = l.size.height;
        if w <= 0. || h <= 0. || x.abs() > 120000. || y.abs() > 120000. {
            return;
        }
        let text = c(&b.text);
        let fg = c(&b.font.fg);
        let bg = c(&b.bg);
        let url = c(&b.href);
        let hint = c(&b.hint);
        let mut p = Paint {
            x: x as i32,
            y: y as i32,
            w: w.min(16000.) as i32,
            h: h.min(120000.) as i32,
            size: b.font.size as i32,
            radius: b.radius,
            flags: b.font.flags,
            id: b.uid,
            text: text.as_ptr(),
            fg: fg.as_ptr(),
            bg: bg.as_ptr(),
            url: url.as_ptr(),
            hint: hint.as_ptr(),
        };
        // Paint backgrounds before entering a scrolling child coordinate system.
        let content = p.text;
        p.text = c"".as_ptr();
        unsafe { scene_item(ui, &p) }
        if !b.text.is_empty() || b.kind > 0 {
            p.text = content;
            p.bg = c"".as_ptr();
            p.flags |= 16 | (b.kind << 8);
            if b.kind == 0 {
                p.x += l.padding.left as i32;
                p.y += l.padding.top as i32;
                p.w -= (l.padding.left + l.padding.right) as i32;
                p.h -= (l.padding.top + l.padding.bottom) as i32;
            }
            if p.w > 0 && p.h > 0 {
                unsafe { scene_item(ui, &p) }
            }
        }
        let children = self.tree.children(id).unwrap();
        if b.scroll {
            p.flags = 32;
            p.id = b.end as u32;
            unsafe { scene_item(ui, &p) }
        }
        for child in children {
            self.paint(
                ui,
                child,
                if b.scroll { 0. } else { x },
                if b.scroll { 0. } else { y },
            )
        }
        if b.scroll {
            p.flags = 64;
            unsafe { scene_item(ui, &p) }
        }
    }
}
pub fn draw(ui: Ptr, rows: &[V]) -> bool {
    if rows.is_empty()
        || rows.len() > 3000
        || !rows.iter().any(|r| {
            let css = strval(&r[2]["style"]);
            css.contains("display:flex")
                || css.contains("display:grid")
                || matches!(strval(&r[1]), "svg" | "canvas" | "video")
        })
    {
        return false;
    }
    let w = unsafe { viewport(ui, 0) }.clamp(300, 8192);
    let h = unsafe { viewport(ui, 1) }.clamp(180, 8192);
    let mut scene = Scene {
        rows,
        children: vec![vec![]; rows.len()],
        tree: TaffyTree::new(),
        boxes: (0..rows.len()).map(|_| BoxNode::default()).collect(),
        height: h as f32,
    };
    for (i, r) in rows.iter().enumerate().skip(1) {
        let parent = r[0].as_u64().unwrap_or_default() as usize;
        if parent == 0 || parent > i {
            return false;
        }
        if r[1] != "#text" || !strval(&r[3]).trim().is_empty() {
            scene.children[parent - 1].push(i)
        }
    }
    let Some(root) = scene.build(0, 0, 0) else {
        return false;
    };
    let space = Size {
        width: AvailableSpace::Definite(w as f32),
        height: AvailableSpace::Definite(h as f32),
    };
    if scene
        .tree
        .compute_layout_with_measure(root, space, |known, av, _, ctx, _| {
            let Some(i) = ctx else { return Size::ZERO };
            let b = &scene.boxes[*i];
            let width = known.width.unwrap_or(match av.width {
                AvailableSpace::Definite(n) => n,
                AvailableSpace::MinContent => 1.,
                _ => 16000.,
            });
            let mut extent = [0, 0];
            if b.kind == 0 && !b.text.is_empty() {
                unsafe {
                    text_extent(
                        ui,
                        c(&b.text).as_ptr(),
                        b.font.size as i32,
                        b.font.flags,
                        width.clamp(1., 16000.) as i32,
                        extent.as_mut_ptr(),
                    )
                }
            }
            Size {
                width: known.width.unwrap_or(extent[0] as f32),
                height: known.height.unwrap_or(extent[1] as f32),
            }
        })
        .is_err()
    {
        return false;
    }
    unsafe { scene_open(ui, w, h) }
    scene.paint(ui, root, 0., 0.);
    unsafe { scene_close(ui) }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sidebar_spans_rows_and_content_gets_remaining_space() {
        let mut tree = TaffyTree::<()>::new();
        let mut make = |name: &str| {
            let mut style = Style::default();
            grid_area("\"side title\" \"side main\"", name, &mut style);
            tree.new_leaf(style).unwrap()
        };
        let title = make("title");
        let side = make("side");
        let main = make("main");
        let root = tree
            .new_with_children(
                Style {
                    display: Display::Grid,
                    size: Size {
                        width: length(1000_f32),
                        height: length(600_f32),
                    },
                    grid_template_columns: tracks("300px 1fr"),
                    grid_template_rows: tracks("64px 1fr"),
                    ..Default::default()
                },
                &[title, side, main],
            )
            .unwrap();
        tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let l = tree.layout(main).unwrap();
        assert_eq!(
            (l.location.x, l.location.y, l.size.width, l.size.height),
            (300., 64., 700., 536.)
        );
        assert_eq!(tree.layout(side).unwrap().size.height, 600.);
    }
    #[test]
    fn flex_row_preserves_gap_and_proportions() {
        let rows = serde_json::json!([[0,"div",{"style":"display:flex;width:720px;gap:20px"},""],[1,"div",{"style":"flex:2"},""],[1,"div",{"style":"flex:3"},""]]);
        let mut scene = Scene {
            rows: rows.as_array().unwrap(),
            children: vec![vec![1, 2], vec![], vec![]],
            tree: TaffyTree::new(),
            boxes: (0..3).map(|_| BoxNode::default()).collect(),
            height: 500.,
        };
        let root = scene.build(0, 0, 0).unwrap();
        scene.tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let ids = scene.tree.children(root).unwrap();
        assert_eq!(scene.tree.layout(ids[0]).unwrap().size.width, 280.);
        assert_eq!(scene.tree.layout(ids[1]).unwrap().location.x, 300.);
    }
}
