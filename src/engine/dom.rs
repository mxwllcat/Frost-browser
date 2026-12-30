//! Native document owned by one page worker. A stable node index survives
//! repaint and detach/reattach. Snapshot parent numbers refer to paint order.
use super::{json, Html, Row, Url, NET, V};
use glacier_js::{Host, Result, Value as Js};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use Js::*;

const WINDOW: u32 = 0;
const DOCUMENT: u32 = 1;
const CONSOLE: u32 = 2;
const LOCATION: u32 = 3;
const NAVIGATOR: u32 = 4;
const PERFORMANCE: u32 = 5;
const PROMISE: u32 = 6;
const URL_API: u32 = 7;
const STYLE: u32 = 1 << 24;
const DATA: u32 = 2 << 24;
const CLASS: u32 = 3 << 24;
const MAX_NODES: usize = 32_000;

#[derive(Default)]
struct Node {
    tag: String,
    attrs: serde_json::Map<String, V>,
    data: String,
    parent: u32,
    children: Vec<u32>,
    values: HashMap<String, Js>,
}

#[path = "dom_host.rs"]
mod host;
#[path = "media.rs"]
mod media;
use media::TrackGroup;
#[derive(Clone)]
pub struct Job {
    pub callback: Js,
    pub receiver: Js,
    pub args: Vec<Js>,
    pub continuation: Option<u32>,
}
struct Reaction {
    success: Js,
    failure: Js,
    target: u32,
}

struct Timer {
    id: u32,
    due: Instant,
    interval: Option<Duration>,
    job: Job,
}

pub struct Dom {
    media: Vec<TrackGroup>,
    buffers: HashMap<u32, Vec<u8>>,
    pub css: std::rc::Rc<super::Sheets>,
    pub measures: u32,
    nodes: Vec<Node>,
    url: Url,
    start: Instant,
    events: HashMap<(u32, String), Vec<Js>>,
    timers: Vec<Timer>,
    serial: u32,
    pub jobs: VecDeque<Job>,
    reactions: HashMap<u32, Vec<Reaction>>,
    pub logs: Vec<String>,
    pub ready: &'static str,
    pub current: Js,
    pub dirty: bool,
    pub navigation: Option<String>,
    socket: Option<(u32, String)>,
    stream: Option<(u32, String)>,
    outgoing: Vec<V>,
    ws: crate::ws::Socket,
    sse: crate::stream::Stream,
    pub online: bool,
}

fn js_node(n: u32) -> Js {
    if n == 0 {
        Null
    } else {
        Host(n)
    }
}
fn arg(args: &[Js], i: usize) -> Result<String> {
    args.get(i).unwrap_or(&Undefined).text()
}
fn data_key(name: &str) -> String {
    let mut key = String::from("data-");
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            key.push('-')
        }
        key.push(c.to_ascii_lowercase())
    }
    key
}
fn css_key(name: &str) -> String {
    if name.starts_with("--") {
        return name.into();
    }
    data_key(name)[5..].to_string()
}

impl Dom {
    pub fn new(url: &Url, rows: &[Row<'_>]) -> Self {
        let mut dom = Self {
            media: vec![],
            buffers: Default::default(),
            css: Default::default(),
            measures: 0,
            nodes: (0..8).map(|_| Node::default()).collect(),
            url: url.clone(),
            start: Instant::now(),
            events: HashMap::new(),
            timers: vec![],
            serial: 0,
            jobs: VecDeque::new(),
            reactions: HashMap::new(),
            logs: vec![],
            ready: "loading",
            current: Null,
            dirty: true,
            navigation: None,
            outgoing: vec![],
            socket: None,
            stream: None,
            ws: Default::default(),
            sse: Default::default(),
            online: super::network_available(),
        };
        dom.nodes[DOCUMENT as usize].tag = "#document".into();
        dom.import(DOCUMENT, rows);
        dom
    }
    fn node(&self, id: u32) -> &Node {
        &self.nodes[id as usize]
    }
    fn node_mut(&mut self, id: u32) -> &mut Node {
        &mut self.nodes[id as usize]
    }
    fn attr(&self, id: u32, key: &str) -> Option<&str> {
        self.node(id).attrs.get(key)?.as_str()
    }
    fn create(&mut self, tag: &str, data: &str) -> Result<u32> {
        if self.nodes.len() >= MAX_NODES {
            return Err("DOM node limit".into());
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            tag: tag.to_owned(),
            data: data.to_owned(),
            ..Default::default()
        });
        Ok(id)
    }
    fn import(&mut self, parent: u32, rows: &[Row<'_>]) {
        let mut map = vec![parent];
        for &(up, tag, ref attrs, content) in rows {
            let Ok(id) = self.create(tag, content) else {
                break;
            };
            let parent = map[up];
            let node = self.node_mut(id);
            node.parent = parent;
            for (&k, &v) in attrs {
                node.attrs.insert(k.into(), V::String(v.into()));
            }
            self.node_mut(parent).children.push(id);
            map.push(id);
        }
    }
    fn detach(&mut self, id: u32) {
        let up = self.node(id).parent;
        if up != 0 {
            self.node_mut(up).children.retain(|&child| child != id);
            self.node_mut(id).parent = 0;
            self.dirty = true;
        }
    }
    fn clear(&mut self, id: u32) {
        for child in std::mem::take(&mut self.node_mut(id).children) {
            self.node_mut(child).parent = 0;
        }
        self.dirty = true;
    }
    fn append(&mut self, parent: u32, child: u32) -> Result<()> {
        if child <= DOCUMENT || parent == 0 || self.node(parent).tag.starts_with("#text") {
            return Err("HierarchyRequestError".into());
        }
        let mut up = parent;
        while up != 0 {
            if up == child {
                return Err("HierarchyRequestError".into());
            }
            up = self.node(up).parent
        }
        self.detach(child);
        self.node_mut(parent).children.push(child);
        self.node_mut(child).parent = parent;
        self.dirty = true;
        Ok(())
    }
    fn text(&self, id: u32) -> Result<String> {
        let mut text = String::new();
        let mut todo = vec![id];
        while let Some(i) = todo.pop() {
            let node = self.node(i);
            if node.tag == "#text" || i == id && node.tag == "#comment" {
                if text.len() + node.data.len() > 8 * 1024 * 1024 {
                    return Err("textContent limit".into());
                }
                text.push_str(&node.data)
            }
            todo.extend(node.children.iter().rev())
        }
        Ok(text)
    }
    fn set_text(&mut self, id: u32, text: String) -> Result<()> {
        if self.node(id).tag.starts_with('#') {
            self.node_mut(id).data = text;
        } else {
            self.clear(id);
            if !text.is_empty() {
                let child = self.create("#text", &text)?;
                self.append(id, child)?;
            }
        }
        self.dirty = true;
        Ok(())
    }
    fn matches(&self, id: u32, selector: &str) -> bool {
        let n = self.node(id);
        if n.tag.starts_with('#') {
            return false;
        }
        let s = selector.trim();
        let end = s.find(['#', '.', '[']).unwrap_or(s.len());
        let mut tail = &s[end..];
        if end > 0 && &s[..end] != "*" && !n.tag.eq_ignore_ascii_case(&s[..end]) {
            return false;
        }
        while !tail.is_empty() {
            let prefix = tail.as_bytes()[0];
            tail = &tail[1..];
            if prefix == b'[' {
                let Some((attr, more)) = tail.split_once(']') else {
                    return false;
                };
                let (name, value) = attr.split_once('=').map_or((attr, None), |(k, v)| {
                    (k, Some(v.trim_matches(['\'', '"'])))
                });
                if !n.attrs.contains_key(name) || value.is_some() && self.attr(id, name) != value {
                    return false;
                }
                tail = more;
            } else {
                let end = tail.find(['#', '.', '[']).unwrap_or(tail.len());
                let key = &tail[..end];
                if key.is_empty() {
                    return false;
                }
                let ok = match prefix {
                    b'.' => self
                        .attr(id, "class")
                        .is_some_and(|s| s.split_ascii_whitespace().any(|k| k == key)),
                    b'#' => self.attr(id, "id") == Some(key),
                    _ => false,
                };
                if !ok {
                    return false;
                }
                tail = &tail[end..];
            }
        }
        !s.is_empty()
    }
    fn collection(&mut self, ids: Vec<u32>) -> Result<Js> {
        if self.nodes.len() + ids.len() > MAX_NODES || ids.len() > 8192 {
            return Err("collection limit".into());
        }
        let list = self.create("#list", "")?;
        self.node_mut(list)
            .values
            .insert("length".into(), Number(ids.len() as f64));
        for (index, id) in ids.into_iter().enumerate() {
            self.node_mut(list)
                .values
                .insert(index.to_string(), Host(id));
        }
        Ok(Host(list))
    }
    fn find(&self, base: u32, mut test: impl FnMut(u32) -> bool) -> u32 {
        let mut todo: Vec<_> = self.node(base).children.iter().rev().copied().collect();
        while let Some(id) = todo.pop() {
            if test(id) {
                return id;
            }
            if self.node(id).tag != "template" {
                todo.extend(self.node(id).children.iter().rev())
            }
        }
        0
    }
    fn tag(&self, tag: &str) -> u32 {
        self.find(DOCUMENT, |i| self.node(i).tag == tag)
    }
    pub fn script(&self, index: usize) -> Js {
        let mut n = 0;
        js_node(self.find(DOCUMENT, |i| {
            if self.node(i).tag == "script" {
                n += 1;
                n == index
            } else {
                false
            }
        }))
    }
    pub fn set_title(&mut self, title: String) -> Result<()> {
        let mut id = self.tag("title");
        if id == 0 {
            id = self.create("title", "")?;
            self.append(self.tag("head"), id)?;
        }
        self.set_text(id, title)
    }
    pub fn title(&self) -> String {
        self.text(self.tag("title")).unwrap_or_default()
    }
    pub fn catalog(&mut self, feed: &str) -> std::io::Result<()> {
        let body = self.tag("body");
        for item in feed.split("<entry>").skip(1).take(100) {
            let doc = Html::parse_document(item);
            let Some(title) = doc.select(&super::Selector::parse("title").unwrap()).next() else {
                continue;
            };
            let Some(href) = doc
                .select(&super::Selector::parse("link[type='text/html']").unwrap())
                .next()
                .and_then(|e| e.attr("href"))
            else {
                continue;
            };
            let Ok(a) = self.create("a", "") else { break };
            let Ok(p) = self.create("p", "") else { break };
            self.node_mut(a).attrs.insert("href".into(), json!(href));
            let _ = self.set_text(a, title.text().collect());
            let _ = self.append(p, a);
            let _ = self.append(body, p);
        }
        Ok(())
    }
    fn computed(&mut self, element: u32) -> Result<(String, [f32; 4])> {
        if self.measures >= 64 {
            return Err("layout query limit".into());
        }
        self.measures += 1;
        let dirty = self.dirty;
        let (mut tree, sheets) = self.frame();
        self.dirty = dirty;
        let (dark, width, motion, height) = NET.with_borrow(|n| {
            let n = n.as_ref().unwrap();
            (n.media.0, n.media.1, n.media.2, n.height)
        });
        let rules = super::sheet_rules(&self.css, &sheets);
        crate::css::apply_document(
            &mut tree[1],
            &rules,
            dark,
            width,
            motion,
            &sheets[0]["root"],
        );
        let rows = tree[1].as_array().unwrap();
        let key = element.to_string();
        let Some(pos) = rows.iter().position(|r| r[2]["data-frost"] == key) else {
            return Ok((String::new(), [0.; 4]));
        };
        let rects = crate::layout::rectangles(rows, width.min(8192) as i32, height);
        Ok((
            rows[pos][2]["style"].as_str().unwrap_or("").into(),
            rects[pos],
        ))
    }
    pub fn frame(&mut self) -> (V, V) {
        let mut out = vec![];
        let mut sheets = vec![json!({"root":self.node(self.tag("html")).attrs})];
        let body = self.tag("body");
        let mut todo = vec![(DOCUMENT, 0, 0)];
        while let Some((id, parent, depth)) = todo.pop() {
            let node = self.node(id);
            let name = node.tag.as_str();
            if depth > 96 || out.len() >= 16000 {
                continue;
            }
            if matches!(name, "style" | "link") {
                if !node.attrs.contains_key("disabled")
                    && self
                        .attr(id, "media")
                        .is_none_or(|s| super::media_matches(s))
                {
                    if name == "style" {
                        sheets.push(json!(self.text(id).unwrap_or_default()))
                    } else if self
                        .attr(id, "rel")
                        .is_some_and(|s| s.eq_ignore_ascii_case("stylesheet"))
                    {
                        if let Some(href) = self.attr(id, "href") {
                            sheets.push(json!({"href":href}))
                        }
                    }
                }
                continue;
            }
            if matches!(name, "#comment" | "script" | "template" | "noscript") {
                continue;
            }
            let mut up = parent;
            if id == body || parent != 0 {
                let mut a = node.attrs.clone();
                if name != "#text" {
                    a.insert("data-frost".into(), json!(id.to_string()));
                    a.entry("style").or_insert(json!(""));
                }
                if matches!(name, "video" | "audio") && self.attr(id, "src").is_none() {
                    if let Some(src) =
                        self.attr(self.find(id, |i| self.node(i).tag == "source"), "src")
                    {
                        a.insert("src".into(), json!(src));
                    }
                }
                if let Some((id, _)) = self.track_group(id) {
                    a.insert("src".into(), json!(format!("blob:glacier/{id}")));
                    if node.values.get("paused") != Some(&Bool(false)) {
                        a.insert("data-frost-paused".into(), json!(""));
                    }
                }
                out.push(json!([parent, name, a, node.data]));
                up = out.len();
            }
            todo.extend(node.children.iter().rev().map(|&k| (k, up, depth + 1)));
        }
        let title = self.text(self.tag("title")).unwrap_or_default();
        self.dirty = false;
        (json!([title, out, [], 0]), V::Array(sheets))
    }
    pub fn event(&mut self, id: u32, name: &str, bubbles: bool) {
        if id as usize >= self.nodes.len() {
            return;
        }
        if !self.events.keys().any(|key| key.1 == name)
            && !self
                .nodes
                .iter()
                .any(|n| n.values.contains_key(&format!("on{name}")))
        {
            return;
        }
        let event = self.create("#event", "").unwrap_or(0);
        if event == 0 {
            return;
        }
        self.emit(id, name, bubbles, event);
    }
    fn emit(&mut self, id: u32, name: &str, bubbles: bool, event: u32) {
        let mut parent = id;
        self.node_mut(event)
            .values
            .insert("type".into(), Text(name.into()));
        self.node_mut(event)
            .values
            .insert("target".into(), Host(id));
        loop {
            if let Some(callbacks) = self.events.get(&(parent, name.into())) {
                for f in callbacks {
                    if self.jobs.len() < 1024 {
                        self.jobs.push_back(Job {
                            continuation: None,
                            callback: f.clone(),
                            receiver: Host(parent),
                            args: vec![Host(event)],
                        })
                    }
                }
            }
            if let Some(callback) = self.node(parent).values.get(&format!("on{name}")).cloned() {
                if self.jobs.len() < 1024 {
                    self.jobs.push_back(Job {
                        continuation: None,
                        callback,
                        receiver: Host(parent),
                        args: vec![Host(event)],
                    })
                }
            }
            if !bubbles || parent == 0 {
                break;
            }
            parent = self.node(parent).parent;
        }
    }
    fn resolve(&mut self, mut id: u32, mut result: Result<Js>) -> Result<()> {
        // Iterative propagation also handles long chains without handlers.
        let mut todo = vec![];
        loop {
            if let Ok(Host(other)) = &result {
                if self.node(*other).tag == "#promise" {
                    if id == *other {
                        result = Err("cyclic promise".into())
                    } else {
                        self.subscribe(
                            *other,
                            Reaction {
                                success: Undefined,
                                failure: Undefined,
                                target: id,
                            },
                        )?;
                        if let Some((next, value)) = todo.pop() {
                            id = next;
                            result = value;
                            continue;
                        }
                        break;
                    }
                }
            }
            let (field, value) = match result {
                Ok(v) => ("result", v),
                Err(message) => ("error", Text(message)),
            };
            self.node_mut(id).values.insert(field.into(), value.clone());
            for handler in self.reactions.remove(&id).unwrap_or_default() {
                let callback = if field == "result" {
                    handler.success
                } else {
                    handler.failure
                };
                if matches!(callback, Object(_) | Builtin(_)) {
                    if self.jobs.len() >= 1024 {
                        return Err("microtask limit".into());
                    }
                    self.jobs.push_back(Job {
                        callback,
                        receiver: Undefined,
                        args: vec![value.clone()],
                        continuation: Some(handler.target),
                    });
                } else if field == "result" {
                    todo.push((handler.target, Ok(value.clone())))
                } else {
                    todo.push((handler.target, Err(value.text()?)))
                }
            }
            let Some((next, value)) = todo.pop() else {
                break;
            };
            id = next;
            result = value;
        }
        Ok(())
    }
    fn subscribe(&mut self, source: u32, handler: Reaction) -> Result<()> {
        let settled = self
            .node(source)
            .values
            .get("result")
            .cloned()
            .map(Ok)
            .or_else(|| {
                self.node(source)
                    .values
                    .get("error")
                    .and_then(|v| v.text().ok())
                    .map(Err)
            });
        if let Some(result) = settled {
            let callback = if result.is_ok() {
                handler.success
            } else {
                handler.failure
            };
            if !matches!(callback, Object(_) | Builtin(_)) {
                return self.resolve(handler.target, result);
            }
            if self.jobs.len() >= 1024 {
                return Err("microtask limit".into());
            }
            self.jobs.push_back(Job {
                callback,
                receiver: Undefined,
                args: vec![result.unwrap_or_else(Text)],
                continuation: Some(handler.target),
            });
        } else {
            self.reactions.entry(source).or_default().push(handler)
        }
        Ok(())
    }
    pub fn complete(&mut self, next: Option<u32>, result: Result<Js>) {
        let res = if let Some(id) = next {
            self.resolve(id, result)
        } else {
            result.map(|_| ())
        };
        if let Err(e) = res {
            if self.logs.len() < 256 {
                self.logs.push(format!("callback · {e}"))
            }
        }
    }
    pub fn network_events(&mut self) {
        self.media_events();
        if let Some((id, url)) = self.socket.clone() {
            let spec = json!([id, url, std::mem::take(&mut self.outgoing)]);
            let ok = self.ws.update(&self.url, &spec);
            if !ok {
                self.event(id, "error", false);
                self.socket = None;
            }
        } else {
            self.ws.update(&self.url, &V::Null);
        }
        if let Some((id, url)) = self.stream.clone() {
            if !NET.with_borrow_mut(|n| {
                self.sse
                    .update(&json!([id, url]), &self.url, &mut n.as_mut().unwrap().http)
            }) {
                self.event(id, "error", false);
                self.stream = None;
            }
        } else {
            NET.with_borrow_mut(|n| {
                self.sse
                    .update(&V::Null, &self.url, &mut n.as_mut().unwrap().http)
            });
        }
        let mut messages = self.ws.drain();
        messages.extend(self.sse.drain());
        for packet in messages {
            let id = packet[0].as_u64().unwrap_or_default() as u32;
            let source = self.stream.as_ref().is_some_and(|(key, _)| *key == id);
            if !source && !self.socket.as_ref().is_some_and(|(key, _)| *key == id) {
                continue;
            }
            let kind = packet[1].as_str().unwrap_or_default();
            if kind == "closed" {
                self.stream = None;
                continue;
            }
            let name = if source {
                packet[2].as_str().unwrap_or(kind)
            } else {
                kind
            };
            let Ok(event) = self.create("#event", "") else {
                break;
            };
            let data = packet[if source { 3 } else { 2 }].as_str().unwrap_or("");
            self.node_mut(event)
                .values
                .insert("data".into(), Text(data.into()));
            if source {
                self.node_mut(event).values.insert(
                    "lastEventId".into(),
                    Text(packet[4].as_str().unwrap_or("").into()),
                );
            }
            if kind == "open" || kind == "close" {
                self.node_mut(id).values.insert(
                    "readyState".into(),
                    Number(if kind == "open" { 1.0 } else { 3.0 }),
                );
            }
            if kind == "close" {
                self.socket = None
            }
            self.emit(id, name, false, event);
        }
    }

    pub fn action(&mut self, cmd: &V) {
        if let Some(target) = cmd["toggle"].as_u64() {
            self.toggle_media(target)
        }
        if let Some(fields) = cmd["fields"].as_object() {
            for (key, value) in fields {
                let Some(i) = key
                    .parse::<u32>()
                    .ok()
                    .filter(|&i| (i as usize) < self.nodes.len())
                else {
                    continue;
                };
                if matches!(self.node(i).tag.as_str(), "input" | "textarea")
                    && self.attr(i, "value") != value.as_str()
                {
                    self.node_mut(i).attrs.insert("value".into(), value.clone());
                    self.event(i, "input", true);
                    self.dirty = true
                }
            }
        }
        let id = cmd["id"].as_u64().unwrap_or_default() as u32;
        if id > 0 && (id as usize) < self.nodes.len() {
            self.event(id, "click", true);
            if matches!(self.node(id).tag.as_str(), "button" | "input") {
                let mut up = self.node(id).parent;
                while up > 0 {
                    if self.node(up).tag == "form" {
                        self.event(up, "submit", true);
                        break;
                    }
                    up = self.node(up).parent;
                }
            }
        }
        let now = Instant::now();
        for timer in &mut self.timers {
            if timer.due <= now && self.jobs.len() < 1024 {
                self.jobs.push_back(Job {
                    continuation: None,
                    callback: timer.job.callback.clone(),
                    receiver: Host(WINDOW),
                    args: timer.job.args.clone(),
                });
                timer.due = now + timer.interval.unwrap_or_default();
            }
        }
        self.timers.retain(|t| t.interval.is_some() || t.due > now);
    }
    pub fn delay(&self) -> u64 {
        if !self.jobs.is_empty() {
            return 1;
        }
        let mut next = self
            .timers
            .iter()
            .map(|t| {
                t.due
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, 60000) as u64
            })
            .min();
        if self.socket.is_some() || self.stream.is_some() {
            next = Some(next.unwrap_or(16).min(16));
        }
        if self.media_active() {
            next = Some(next.unwrap_or(32).min(32));
        }
        next.unwrap_or(0)
    }
    fn style(&self, i: u32, property: &str) -> String {
        self.attr(i, "style")
            .unwrap_or("")
            .split(';')
            .filter_map(|s| s.split_once(':'))
            .filter(|(k, _)| k.trim() == property)
            .map(|(_, v)| v.trim())
            .last()
            .unwrap_or("")
            .to_string()
    }
}
