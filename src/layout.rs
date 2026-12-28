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
    clip: [i32; 4],
    cover: i32,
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
fn flex_number(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.)
}
fn apply_flex(style: &mut Style, value: &str, font: f32) {
    let parts: Vec<_> = value.split_whitespace().collect();
    let (grow, shrink, basis) = match parts.as_slice() {
        ["none"] => (0., 0., auto()),
        ["initial"] => (0., 1., auto()),
        [basis] if flex_number(basis).is_none() => (1., 1., dimension(basis, font)),
        [grow, rest @ ..] => {
            let Some(grow) = flex_number(grow) else {
                return;
            };
            match rest {
                [] => (grow, 1., percent(0_f32)),
                [v] => match flex_number(v) {
                    Some(shrink) => (grow, shrink, percent(0_f32)),
                    None => (grow, 1., dimension(v, font)),
                },
                [shrink, basis] => {
                    let Some(shrink) = flex_number(shrink) else {
                        return;
                    };
                    (grow, shrink, dimension(basis, font))
                }
                _ => return,
            }
        }
        _ => return,
    };
    style.flex_grow = grow;
    style.flex_shrink = shrink;
    style.flex_basis = basis;
}
#[test]
fn flex_keeps_basis_when_growth_is_zero() {
    let mut style = Style::default();
    apply_flex(&mut style, "0 1 560px", 16.);
    assert_eq!(style.flex_grow, 0.);
    assert_eq!(style.flex_basis, length(560_f32));
    apply_flex(&mut style, "2 0 50%", 16.);
    assert_eq!(style.flex_shrink, 0.);
    assert_eq!(style.flex_basis, percent(0.5_f32));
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
fn padding_value(v: &str, font: f32) -> LengthPercentage {
    if let Some(p) = v
        .strip_suffix('%')
        .and_then(|p| p.parse::<f32>().ok())
        .filter(|p| p.is_finite())
    {
        percent((p / 100.).clamp(0., 10.))
    } else {
        length(px(v, font).unwrap_or(0.).max(0.))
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
    nowrap: bool,
}
#[derive(Default)]
struct BoxNode {
    font: Font,
    text: String,
    bg: String,
    href: String,
    hint: String,
    columns: usize,
    flex_row: bool,
    flex_container: bool,
    video_height: f32,
    translation: [f32; 4],
    clip_x: bool,
    clip_y: bool,
    cover: bool,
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
fn translation(value: &str, font: f32) -> [f32; 4] {
    let Some((name, args)) = value.strip_suffix(')').and_then(|v| v.split_once('(')) else {
        return [0.; 4];
    };
    let axis = |v: &str| {
        let v = v.trim();
        let pct = v
            .strip_suffix('%')
            .and_then(|p| p.parse::<f32>().ok())
            .filter(|p| p.is_finite())
            .unwrap_or_default();
        (
            px(v, font).unwrap_or_default(),
            (pct / 100.).clamp(-100., 100.),
        )
    };
    let ((x, w), (y, h)) = match name {
        "translateY" => ((0., 0.), axis(args)),
        "translateX" => (axis(args), (0., 0.)),
        "translate" => {
            let (x, y) = args.split_once(',').unwrap_or((args, "0"));
            (axis(x), axis(y))
        }
        _ => return [0.; 4],
    };
    [x, w, y, h]
}
impl BoxNode {
    fn origin(&self, l: &Layout, left: f32, top: f32) -> (f32, f32) {
        let [x, w, y, h] = self.translation;
        (
            left + l.location.x + x + w * l.size.width,
            top + l.location.y + y + h * l.size.height,
        )
    }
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
        // Positioned descendants do not take a share of the flex line.
        // Taffy uses the containing box for both absolute and fixed here.
        if matches!(get("position"), "absolute" | "fixed") {
            st.position = Position::Absolute;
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
                b.columns = strval(&a["size"])
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .unwrap_or(20);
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
            if matches!(tag, "svg" | "canvas" | "video" | "audio") {
                let (w, h) = match tag {
                    "svg" => (24., 24.),
                    "video" => (480., 270.),
                    "audio" => (300., 44.),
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
                if matches!(tag, "audio" | "video") {
                    b.kind = 5;
                    if strval(&a["src"]).starts_with("blob:glacier/") {
                        b.uid = (a.get("controls").is_some() as u32)
                            | (u32::from(a.get("data-frost-paused").is_some()) << 1)
                    }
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
                let mut src = strval(&a["src"]);
                if src.is_empty() {
                    src = strval(&a["srcset"])
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(',');
                }
                b.href = src.into();
                let dimension_attr = |key: &str| {
                    strval(&a[key])
                        .parse::<u32>()
                        .ok()
                        .map(|n| n.min(8192) as f32)
                };
                let width =
                    dimension_attr("width").unwrap_or(if b.href.is_empty() { 0. } else { 64. });
                st.size.width = length(width);
                st.size.height = length(dimension_attr("height").unwrap_or(width));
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
            // Approximate a single inline formatting line without turning
            // block children into flex items when white-space is inherited.
            let inline_line = matches!(get("display"), "" | "block" | "inline-block" | "inline")
                && (get("white-space") == "nowrap"
                    || (get("white-space").is_empty() && b.font.nowrap))
                && self.children[i].iter().all(|&j| {
                    let child = &self.rows[j];
                    let display = strval(&child[2]["style"])
                        .split(';')
                        .rev()
                        .filter_map(|s| s.split_once(':'))
                        .find(|(k, _)| k.trim() == "display")
                        .map(|(_, v)| v.trim());
                    match display {
                        Some(v) => v.starts_with("inline") || v == "none",
                        None => matches!(
                            strval(&child[1]),
                            "#text"
                                | "span"
                                | "img"
                                | "a"
                                | "strong"
                                | "em"
                                | "small"
                                | "b"
                                | "i"
                                | "button"
                                | "input"
                        ),
                    }
                });
            if inline_line || matches!(get("display"), "flex" | "inline-flex") {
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
            b.flex_container = matches!(get("display"), "flex" | "inline-flex");
            let flex_item = depth > 0 && self.boxes[parent].flex_container;
            let mut mask = None;
            for decl in css.split(';') {
                let Some((k, v)) = decl.split_once(':') else {
                    continue;
                };
                let v = v.trim();
                let n = px(v, font).unwrap_or(0.);
                match k.trim() {
                    "mask" | "mask-image" => {
                        mask = v
                            .strip_prefix("url(")
                            .and_then(|v| v.split_once(')'))
                            .map(|(url, _)| url.trim().trim_matches(['\'', '"']));
                    }
                    "transform" => b.translation = translation(v, font),
                    "aspect-ratio" => {
                        let (w, h) = v.split_once('/').unwrap_or((v, "1"));
                        st.aspect_ratio = flex_number(w.trim())
                            .zip(flex_number(h.trim()))
                            .map(|(w, h)| w / h)
                            .filter(|r| r.is_finite() && *r > 0.);
                    }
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
                    "white-space" => b.font.nowrap = matches!(v, "nowrap" | "pre"),
                    "text-transform" => b.font.upper = v == "uppercase",
                    "text-align" => {
                        b.font.flags &= !12;
                        b.font.flags |= match v {
                            "center" => 4,
                            "right" => 8,
                            _ => 0,
                        };
                    }
                    "color" if v != "inherit" && !v.eq_ignore_ascii_case("currentcolor") => {
                        b.font.fg = v.into()
                    }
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
                    "inset" if !get("position").is_empty() => {
                        let [top, right, bottom, left] = sides(v).map(|s| dimension(s, font));
                        st.inset = Rect {
                            top,
                            right,
                            bottom,
                            left,
                        }
                    }
                    "left" if !get("position").is_empty() => st.inset.left = dimension(v, font),
                    "right" if !get("position").is_empty() => st.inset.right = dimension(v, font),
                    "top" if !get("position").is_empty() => st.inset.top = dimension(v, font),
                    "bottom" if !get("position").is_empty() => st.inset.bottom = dimension(v, font),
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
                        let [top, right, bottom, left] = sides(v).map(|s| padding_value(s, font));
                        st.padding = Rect {
                            top,
                            right,
                            bottom,
                            left,
                        }
                    }
                    "padding-left" => st.padding.left = padding_value(v, font),
                    "padding-right" => st.padding.right = padding_value(v, font),
                    "padding-top" => st.padding.top = padding_value(v, font),
                    "padding-bottom" => st.padding.bottom = padding_value(v, font),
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
                    "flex-direction" if b.flex_container || st.display == Display::Grid => {
                        st.flex_direction = match v {
                            "column" => FlexDirection::Column,
                            "row-reverse" => FlexDirection::RowReverse,
                            "column-reverse" => FlexDirection::ColumnReverse,
                            _ => FlexDirection::Row,
                        }
                    }
                    "flex-wrap" if b.flex_container || st.display == Display::Grid => {
                        st.flex_wrap = if v == "wrap" {
                            FlexWrap::Wrap
                        } else {
                            FlexWrap::NoWrap
                        }
                    }
                    "flex" if flex_item => apply_flex(&mut st, v, font),
                    "flex-basis" if flex_item => st.flex_basis = dimension(v, font),
                    "flex-grow" if flex_item => {
                        if let Some(value) = flex_number(v) {
                            st.flex_grow = value
                        }
                    }
                    "flex-shrink" if flex_item => {
                        if let Some(value) = flex_number(v) {
                            st.flex_shrink = value
                        }
                    }
                    "align-items" if b.flex_container || st.display == Display::Grid => {
                        st.align_items = align(v)
                    }
                    "align-self" if flex_item => st.align_self = align(v),
                    "justify-items" => st.justify_items = align(v),
                    "place-items" => {
                        st.align_items = align(v);
                        st.justify_items = align(v)
                    }
                    "justify-content" if b.flex_container || st.display == Display::Grid => {
                        st.justify_content = match v {
                            "center" => Some(JustifyContent::Center),
                            "flex-end" | "end" => Some(JustifyContent::FlexEnd),
                            "space-between" => Some(JustifyContent::SpaceBetween),
                            "space-around" => Some(JustifyContent::SpaceAround),
                            _ => None,
                        }
                    }
                    "object-fit" => b.cover = v == "cover",
                    "overflow-x" => b.clip_x = matches!(v, "hidden" | "clip"),
                    "overflow-y" | "overflow" if tag != "body" => {
                        // A later declaration can undo scrolling. Do not retain a
                        // zero-height clipping layer from an overridden rule.
                        let axis = v.split_whitespace().last().unwrap_or("");
                        b.scroll = matches!(axis, "auto" | "scroll");
                        b.clip_y = matches!(axis, "hidden" | "clip");
                        if k.trim() == "overflow" {
                            b.clip_x =
                                matches!(v.split_whitespace().next(), Some("hidden" | "clip"));
                        }
                    }
                    _ => {}
                }
            }
            if get("box-sizing") == "content-box"
                || (get("box-sizing").is_empty()
                    && !matches!(tag, "input" | "button" | "select" | "textarea" | "table"))
            {
                st.box_sizing = BoxSizing::ContentBox;
            }
            // A single image mask on an empty box clips the solid background.
            if let Some(url) = mask.filter(|u| !u.is_empty() && !u.starts_with('#')) {
                if b.kind == 0 && self.children[i].is_empty() && !b.bg.is_empty() {
                    b.kind = 9;
                    b.hint = url.to_owned();
                    if !b.bg.eq_ignore_ascii_case("currentcolor") {
                        b.font.fg = b.bg.clone();
                    }
                    b.bg.clear();
                }
            }
            if b.scroll {
                b.end = a["data-frost-end"] == "1";
                st.overflow.y = taffy::style::Overflow::Scroll;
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
            if tag == "body" && get("min-height").is_empty() {
                st.min_size.height = length(self.height)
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
            if b.kind == 3 && get("height").is_empty() && a.get("height").is_none() {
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
        // Taffy measures an auto-sized row from its children's preferred
        // widths. Include definite flex bases in this intrinsic measurement.
        if depth > 0
            && self.boxes[parent].flex_row
            && st.size.width.is_auto()
            && st.flex_basis.into_option().is_some_and(|v| v > 0.)
        {
            st.size.width = st.flex_basis;
        }
        b.flex_row = st.display == Display::Flex
            && matches!(
                st.flex_direction,
                FlexDirection::Row | FlexDirection::RowReverse
            );
        let leaf = !b.text.is_empty() || b.kind != 0;
        self.boxes[i] = b;
        if leaf {
            if tag == "video" && self.boxes[i].hint.starts_with("blob:glacier/") {
                self.boxes[i].video_height = st.size.height.into_option().unwrap_or(270.);
            }
            return self.tree.new_leaf_with_context(st, i).ok();
        }
        let mut ids = vec![];
        for child in 0..self.children[i].len() {
            let j = self.children[i][child];
            if let Some(id) = self.build(j, i, depth + 1) {
                let intrinsic = self.boxes[j].video_height;
                self.boxes[i].video_height = self.boxes[i].video_height.max(intrinsic);
                ids.push(id)
            }
        }
        // A positioned stream can be the sole content of a stack of
        // flexible wrappers. If their percentage sizes have no definite
        // basis they collapse and clip the video. Preserve its intrinsic
        // contribution through these wrappers, stopping at sized boxes.
        let height = self.boxes[i].video_height;
        if height > 0. {
            let rule = get("height");
            if (st.size.height.is_auto() || rule.ends_with('%'))
                && (st.min_size.height.is_auto()
                    || get("min-height").ends_with('%')
                    || matches!(get("min-height"), "0" | "0px"))
                && get("max-height").is_empty()
                && !self.boxes[i].scroll
            {
                st.min_size.height = length(height);
            } else {
                self.boxes[i].video_height = 0.;
            }
        }
        let id = self.tree.new_with_children(st, &ids).ok()?;
        self.tree.set_node_context(id, Some(i)).ok()?;
        Some(id)
    }
}
impl Scene<'_> {
    const UNCLIPPED: [i32; 4] = [-120000, -120000, 240000, 240000];
    fn paint(&self, ui: Ptr, id: NodeId, left: f32, top: f32, clip: [i32; 4]) {
        let l = self.tree.layout(id).unwrap();
        let b = &self.boxes[*self.tree.get_node_context(id).unwrap()];
        let (x, y) = b.origin(l, left, top);
        let w = l.size.width;
        let h = l.size.height;
        if x.abs() > 120000. || y.abs() > 120000. {
            return;
        }
        let mut inner = clip;
        if b.clip_x {
            inner[0] = inner[0].max(x as i32);
            inner[2] = inner[2].min((x + w) as i32)
        }
        if b.clip_y {
            inner[1] = inner[1].max(y as i32);
            inner[3] = inner[3].min((y + h) as i32)
        }
        if w <= 0. || h <= 0. {
            // Absolutely positioned children can extend outside an empty wrapper.
            if !b.scroll {
                for child in self.tree.children(id).unwrap() {
                    self.paint(ui, child, x, y, inner)
                }
            }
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
            clip,
            cover: i32::from(b.cover),
            text: text.as_ptr(),
            fg: fg.as_ptr(),
            bg: bg.as_ptr(),
            url: if b.kind == 3 {
                c"".as_ptr()
            } else {
                url.as_ptr()
            },
            hint: hint.as_ptr(),
        };
        // Paint backgrounds before entering a scrolling child coordinate system.
        let content = p.text;
        p.text = c"".as_ptr();
        unsafe { scene_item(ui, &p) }
        if !b.text.is_empty() || b.kind > 0 {
            p.text = content;
            p.url = url.as_ptr();
            p.bg = c"".as_ptr();
            p.flags |= 16 | (b.kind << 8);
            if b.kind == 0 {
                if b.font.nowrap {
                    p.flags |= 128;
                }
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
                if b.scroll { Self::UNCLIPPED } else { inner },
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
        || rows.len() > 16000
        || !rows.iter().any(|r| {
            let css = strval(&r[2]["style"]);
            css.contains("display:flex")
                || css.contains("display:grid")
                || matches!(strval(&r[1]), "svg" | "canvas" | "video" | "audio")
        })
    {
        return false;
    }
    let w = unsafe { viewport(ui, 0) }.clamp(300, 8192);
    let h = unsafe { viewport(ui, 1) }.clamp(180, 8192);
    let Some((scene, root)) = layout(ui, rows, w, h) else {
        return false;
    };
    unsafe { scene_open(ui, w, h) }
    scene.paint(ui, root, 0., 0., Scene::UNCLIPPED);
    unsafe { scene_close(ui) }
    true
}

// Worker measurements share the painter's box model and text metrics.
// No GTK widgets exist in a worker. text_extent uses a Pango context there.
pub fn rectangles(rows: &[V], w: i32, h: i32) -> Vec<[f32; 4]> {
    let mut rects = vec![[0.; 4]; rows.len()];
    if let Some((scene, root)) = layout(std::ptr::null_mut(), rows, w, h) {
        let mut stack = vec![(root, 0., 0.)];
        while let Some((id, left, top)) = stack.pop() {
            let l = scene.tree.layout(id).unwrap();
            let index = *scene.tree.get_node_context(id).unwrap();
            let (x, y) = scene.boxes[index].origin(l, left, top);
            rects[index] = [x, y, l.size.width, l.size.height];
            for child in scene.tree.children(id).unwrap() {
                stack.push((child, x, y));
            }
        }
    }
    rects
}

fn layout(ui: Ptr, rows: &[V], w: i32, h: i32) -> Option<(Scene<'_>, NodeId)> {
    if rows.is_empty() {
        return None;
    }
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
            return None;
        }
        if r[1] != "#text" || !strval(&r[3]).trim().is_empty() {
            if r[1] == "#before" {
                scene.children[parent - 1].insert(0, i)
            } else {
                scene.children[parent - 1].push(i)
            }
        }
    }
    let root = scene.build(0, 0, 0)?;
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
            if b.columns > 0 && known.width.is_none() {
                // A percent width is indefinite during flex intrinsic sizing.
                // Measure one glyph instead of allocating a size-dependent string.
                unsafe {
                    text_extent(
                        ui,
                        c"0".as_ptr(),
                        b.font.size as i32,
                        b.font.flags,
                        16000,
                        extent.as_mut_ptr(),
                    )
                }
                extent[0] = extent[0].saturating_mul(b.columns.min(i32::MAX as usize) as i32);
            }
            if b.kind == 0 && !b.text.is_empty() {
                unsafe {
                    text_extent(
                        ui,
                        c(&b.text).as_ptr(),
                        b.font.size as i32,
                        b.font.flags,
                        if b.font.nowrap {
                            16000
                        } else {
                            width.clamp(1., 16000.) as i32
                        },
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
        return None;
    }
    Some((scene, root))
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

#[test]
fn absolute_layer_does_not_take_space_from_form() {
    let rows = serde_json::json!([[0,"div",{"style":"display:flex;width:640px;height:60px"},""],[1,"div",{"style":"position:absolute;left:8px;right:8px;height:60px"},""],[1,"form",{"style":"flex:1"},""],[1,"button",{"style":"width:80px"},""]]);
    let mut scene = Scene {
        rows: rows.as_array().unwrap(),
        children: vec![vec![1, 2, 3], vec![], vec![], vec![]],
        tree: TaffyTree::new(),
        boxes: (0..4).map(|_| BoxNode::default()).collect(),
        height: 500.,
    };
    let root = scene.build(0, 0, 0).unwrap();
    scene.tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let children = scene.tree.children(root).unwrap();
    assert_eq!(scene.tree.layout(children[0]).unwrap().size.width, 624.);
    assert_eq!(scene.tree.layout(children[1]).unwrap().size.width, 560.);
}

#[test]
fn nested_row_preserves_preferred_basis_and_shrinks() {
    let rows = serde_json::json!([
        [0,"div",{"style":"display:flex;width:640px"},""],
        [1,"div",{"style":"display:flex;min-width:0"},""],
        [2,"span",{"style":"flex:0 1 540px;min-width:0"},""],
        [2,"button",{"style":"width:80px;flex:none"},""]
    ]);
    let mut scene = Scene {
        rows: rows.as_array().unwrap(),
        children: vec![vec![1], vec![2, 3], vec![], vec![]],
        tree: TaffyTree::new(),
        boxes: (0..4).map(|_| BoxNode::default()).collect(),
        height: 600.,
    };
    let root = scene.build(0, 0, 0).unwrap();
    let row = scene.tree.children(root).unwrap()[0];
    let child = scene.tree.children(row).unwrap()[0];
    scene.tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(scene.tree.layout(child).unwrap().size.width, 540.);
    let mut narrow = scene.tree.style(root).unwrap().clone();
    narrow.size.width = length(400_f32);
    scene.tree.set_style(root, narrow).unwrap();
    scene.tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(scene.tree.layout(child).unwrap().size.width, 320.);
}

#[test]
fn active_video_reserves_space_in_collapsed_positioned_wrappers() {
    let mut rows = serde_json::json!([
        [0,"body",{},""],
        [1,"div",{"style":"position:relative;overflow:hidden"},""],
        [2,"div",{"style":"position:absolute;inset:0"},""],
        [3,"video",{"src":"blob:glacier/1","style":"position:absolute;bottom:0"},""],
        [1,"footer",{"style":"height:40px"},""]
    ]);
    let bounds = rectangles(rows.as_array().unwrap(), 740, 500);
    assert_eq!(bounds[1][3], 270.);
    assert_eq!(bounds[3][1], bounds[1][1]);
    assert!(bounds[4][1] >= bounds[3][1] + bounds[3][3]);
    rows[1][2]["style"] = serde_json::json!("height:0px;overflow:hidden");
    let hidden = rectangles(rows.as_array().unwrap(), 740, 500);
    assert_eq!(hidden[1][3], 0.);
}

#[test]
fn later_visible_overflow_removes_scrolling_and_preserves_intrinsic_height() {
    let rows = serde_json::json!([
        [0,"body",{},""],
        [1,"div",{"style":"overflow-y:auto;overflow-y:visible;display:flex;flex:1;flex-basis:0px"},""],
        [2,"section",{"style":"height:120px;width:180px"},""]
    ]);
    let (scene, root) = layout(std::ptr::null_mut(), rows.as_array().unwrap(), 640, 400).unwrap();
    assert!(!scene.boxes[1].scroll);
    let parent = scene.tree.children(root).unwrap()[0];
    assert!(scene.tree.layout(parent).unwrap().size.height >= 120.);
}

#[test]
fn nowrap_inline_boxes_share_a_line() {
    let rows = serde_json::json!([
        [0,"body",{},""],
        [1,"div",{"style":"display:inline-block;white-space:nowrap"},""],
        [2,"span",{"style":"display:inline-flex;width:88px;height:24px"},""],
        [2,"span",{"style":"display:inline-flex;width:64px;height:24px"},""]
    ]);
    let rects = rectangles(rows.as_array().unwrap(), 640, 400);
    assert_eq!(rects[1][3], 24.);
    assert_eq!(rects[2][1], rects[3][1]);
    assert_eq!(rects[3][0] - rects[2][0], 88.);
}

#[test]
fn overridden_flex_and_empty_before_reserve_in_flow_space() {
    let mut rows = serde_json::json!([
        [0,"body",{},""],
        [1,"div",{},""],
        [2,"header",{"style":"height:40px"},""],
        [2,"section",{},""],
        [4,"img",{"style":"position:absolute;top:50%;transform:translateY(-50%);width:100%;height:100%"},""]
    ]);
    crate::css::apply(
        &mut rows,
        r#"
        div { display:flex; flex-direction:row; display:block }
        section { flex:1; position:relative }
        section::before { content:""; display:block; padding-top:50% }
    "#,
        false,
        640,
        true,
    );
    let rects = rectangles(rows.as_array().unwrap(), 640, 400);
    assert_eq!(rects[3], [0., 40., 640., 320.]);
    assert_eq!(rects[4], rects[3]);
}
