use super::*;

fn global(name: &str) -> Option<Js> {
    Some(match name {
        "this" | "window" | "globalThis" | "self" => Host(WINDOW),
        "document" => Host(DOCUMENT),
        "console" => Host(CONSOLE),
        "location" => Host(LOCATION),
        "navigator" => Host(NAVIGATOR),
        "getComputedStyle" => Builtin("web:getComputedStyle"),
        "matchMedia" => Builtin("web:matchMedia"),
        "performance" => Host(PERFORMANCE),
        "setTimeout" => Builtin("web:setTimeout"),
        "setInterval" => Builtin("web:setInterval"),
        "clearTimeout" | "clearInterval" => Builtin("web:clearTimeout"),
        "requestAnimationFrame" => Builtin("web:requestAnimationFrame"),
        "cancelAnimationFrame" => Builtin("web:clearTimeout"),
        "queueMicrotask" => Builtin("web:queueMicrotask"),
        "addEventListener" => Builtin("web:addEventListener"),
        "removeEventListener" => Builtin("web:removeEventListener"),
        "WebSocket" => Builtin("new:WebSocket"),
        "EventSource" => Builtin("new:EventSource"),
        "Event" => Builtin("new:Event"),
        "MediaSource" => Builtin("new:MediaSource"),
        "URL" => Host(URL_API),
        "Promise" => Host(PROMISE),
        "fetch" => Builtin("web:fetch"),
        _ => return None,
    })
}

impl Host for Dom {
    fn global(&mut self, key: &str) -> Option<Js> {
        self.node(WINDOW)
            .values
            .get(key)
            .cloned()
            .or_else(|| global(key))
    }

    fn get(&mut self, id: u32, key: &str) -> Result<Js> {
        let i = id % STYLE;
        if id >= CLASS {
            return Ok(match key {
                "add" => Builtin("web:add"),
                "remove" => Builtin("web:discard"),
                "toggle" => Builtin("web:toggle"),
                "contains" => Builtin("web:contains"),
                "value" => Text(self.attr(i, "class").unwrap_or("").into()),
                _ => Undefined,
            });
        }
        if id >= DATA {
            return Ok(self
                .attr(i, &data_key(key))
                .map_or(Undefined, |s| Text(s.into())));
        }
        if id >= STYLE {
            return Ok(match key {
                "setProperty" => Builtin("web:setProperty"),
                "getPropertyValue" => Builtin("web:getPropertyValue"),
                "removeProperty" => Builtin("web:removeProperty"),
                "cssText" => Text(self.attr(i, "style").unwrap_or("").into()),
                _ => Text(self.style(i, &css_key(key))),
            });
        }
        if let Some(value) = self.media_property(i, key) {
            return Ok(value);
        }
        if let Some(v) = self.node(i).values.get(key) {
            return Ok(v.clone());
        }
        match i {
            URL_API => {
                return Ok(match key {
                    "createObjectURL" => Builtin("web:createObjectURL"),
                    "revokeObjectURL" => Builtin("web:revokeObjectURL"),
                    _ => Undefined,
                })
            }
            PROMISE => {
                return Ok(match key {
                    "resolve" => Builtin("web:resolve"),
                    "reject" => Builtin("web:reject"),
                    _ => Undefined,
                })
            }
            WINDOW => {
                return Ok(match key {
                    "innerWidth" => Number(NET.with_borrow(|n| n.as_ref().unwrap().media.1 as f64)),
                    "innerHeight" => Number(NET.with_borrow(|n| n.as_ref().unwrap().height as f64)),
                    _ => global(key).unwrap_or(Undefined),
                })
            }
            CONSOLE => {
                return Ok(match key {
                    "log" | "debug" | "info" | "warn" | "error" => Builtin("web:log"),
                    _ => Undefined,
                })
            }
            PERFORMANCE => {
                return Ok(if key == "now" {
                    Builtin("web:now")
                } else {
                    Undefined
                })
            }
            NAVIGATOR => {
                return Ok(match key {
                    "language" => Text("ru-RU".into()),
                    "onLine" => Bool(self.online),
                    "hardwareConcurrency" => Number(super::super::parallelism() as f64),
                    _ => Undefined,
                })
            }
            LOCATION => {
                return Ok(match key {
                    "origin" => Text(self.url.origin().ascii_serialization()),
                    "href" => Text(self.url.to_string()),
                    "protocol" => Text(format!("{}:", self.url.scheme())),
                    "host" => {
                        Text(self.url[url::Position::BeforeHost..url::Position::AfterPort].into())
                    }
                    "hostname" => Text(self.url.host_str().unwrap_or("").into()),
                    "port" => Text(self.url.port().map(|p| p.to_string()).unwrap_or_default()),
                    "search" => {
                        Text(self.url[url::Position::AfterPath..url::Position::AfterQuery].into())
                    }
                    "hash" => Text(self.url[url::Position::AfterQuery..].into()),
                    "pathname" => Text(self.url.path().into()),
                    _ => Undefined,
                })
            }
            DOCUMENT => match key {
                "documentElement" => return Ok(js_node(self.tag("html"))),
                "head" | "body" => return Ok(js_node(self.tag(key))),
                "title" => return Ok(Text(self.text(self.tag("title"))?)),
                "URL" | "baseURI" => return Ok(Text(self.url.to_string())),
                "location" => return Ok(Host(LOCATION)),
                "defaultView" => return Ok(Host(WINDOW)),
                "scripts" | "images" | "forms" | "links" => {
                    let mut nodes = Vec::new();
                    self.find(DOCUMENT, |id| {
                        let tag = self.node(id).tag.as_str();
                        if match key {
                            "scripts" => tag == "script",
                            "images" => tag == "img",
                            "forms" => tag == "form",
                            _ => matches!(tag, "a" | "area") && self.attr(id, "href").is_some(),
                        } {
                            nodes.push(id);
                        }
                        false
                    });
                    return self.collection(nodes);
                }
                "currentScript" => return Ok(self.current.clone()),
                "readyState" => return Ok(Text(self.ready.into())),
                "cookie" => {
                    return Ok(Text(NET.with_borrow_mut(|n| {
                        let n = n.as_mut().unwrap();
                        crate::profile::document(&n.base, &mut n.http, None)
                    })))
                }
                "getElementById" => return Ok(Builtin("web:getElementById")),
                "createElement" => return Ok(Builtin("web:createElement")),
                "createTextNode" => return Ok(Builtin("web:createTextNode")),
                _ => {}
            },
            _ => {}
        }
        let node = self.node(i);
        Ok(match key {
            "nodeType" => Number(match node.tag.as_str() {
                "#document" => 9.,
                "#text" => 3.,
                "#comment" => 8.,
                _ => 1.,
            }),
            "tagName" | "nodeName" => Text(node.tag.to_ascii_uppercase()),
            "getBoundingClientRect" => Builtin("web:getBoundingClientRect"),
            "clientWidth" | "offsetWidth" | "clientHeight" | "offsetHeight" => {
                let (_, r) = self.computed(i)?;
                Number(r[if key.ends_with("Width") { 2 } else { 3 }].round() as f64)
            }
            "getPropertyValue" if node.tag == "#computed" => Builtin("web:readRule"),
            "text" if matches!(node.tag.as_str(), "script" | "option" | "a" | "title") => {
                Text(self.text(i)?)
            }
            "textContent" | "innerText" => Text(self.text(i)?),
            "ownerDocument" => {
                if i == DOCUMENT {
                    Null
                } else {
                    Host(DOCUMENT)
                }
            }
            "parentNode" | "parentElement" => js_node(node.parent),
            "nextSibling" | "previousSibling" | "nextElementSibling" | "previousElementSibling" => {
                let siblings = &self.node(node.parent).children;
                let Some(pos) = siblings.iter().position(|&n| n == i) else {
                    return Ok(Null);
                };
                let valid =
                    |&&n: &&u32| !key.contains("Element") || !self.node(n).tag.starts_with('#');
                let entry = if key.starts_with("next") {
                    siblings[pos + 1..].iter().find(valid)
                } else {
                    siblings[..pos].iter().rev().find(valid)
                };
                js_node(entry.copied().unwrap_or(0))
            }
            "firstChild" => js_node(node.children.first().copied().unwrap_or(0)),
            "lastChild" => js_node(node.children.last().copied().unwrap_or(0)),
            "firstElementChild" => js_node(
                node.children
                    .iter()
                    .copied()
                    .find(|&n| !self.node(n).tag.starts_with('#'))
                    .unwrap_or(0),
            ),
            "childElementCount" => Number(
                node.children
                    .iter()
                    .filter(|&&n| !self.node(n).tag.starts_with('#'))
                    .count() as f64,
            ),
            "dataset" => Host(DATA + i),
            "style" => Host(STYLE + i),
            "classList" => Host(CLASS + i),
            "className" => Text(self.attr(i, "class").unwrap_or("").into()),
            "id" | "value" | "name" | "title" | "type" => {
                Text(self.attr(i, key).unwrap_or("").into())
            }
            "href" | "src" | "action" => Text(
                self.attr(i, key)
                    .and_then(|s| self.url.join(s).ok())
                    .map(String::from)
                    .unwrap_or_default(),
            ),
            "hidden" | "disabled" | "checked" => Bool(node.attrs.contains_key(key)),
            "querySelectorAll" => Builtin("web:querySelectorAll"),
            "children" | "childNodes" => {
                let vec = node
                    .children
                    .iter()
                    .filter(|&&id| key == "childNodes" || !self.node(id).tag.starts_with("#"))
                    .copied()
                    .collect();
                return self.collection(vec);
            }
            "querySelector" => Builtin("web:querySelector"),
            "matches" => Builtin("web:matches"),
            "closest" => Builtin("web:closest"),
            "getAttribute" => Builtin("web:getAttribute"),
            "hasAttribute" => Builtin("web:hasAttribute"),
            "setAttribute" => Builtin("web:setAttribute"),
            "removeAttribute" => Builtin("web:removeAttribute"),
            "appendChild" => Builtin("web:appendChild"),
            "removeChild" => Builtin("web:removeChild"),
            "remove" => Builtin("web:remove"),
            "append" => Builtin("web:append"),
            "replaceChildren" => Builtin("web:replaceChildren"),
            "addEventListener" => Builtin("web:addEventListener"),
            "removeEventListener" => Builtin("web:removeEventListener"),
            "item" if node.tag == "#list" => Builtin("web:item"),
            "dispatchEvent" => Builtin("web:dispatchEvent"),
            "send" if node.tag == "#socket" => Builtin("web:send"),
            "close" if matches!(node.tag.as_str(), "#socket" | "#stream") => Builtin("web:close"),
            "click" => Builtin("web:click"),
            "preventDefault" if node.tag == "#event" => Builtin("web:preventDefault"),
            "then" if node.tag == "#promise" => Builtin("web:then"),
            "catch" if node.tag == "#promise" => Builtin("web:catch"),
            "json" if node.tag == "#response" => Builtin("web:responseJson"),
            "text" if node.tag == "#response" => Builtin("web:responseText"),
            _ if node.tag == "form" => js_node(self.find(i, |n| self.attr(n, "name") == Some(key))),
            _ => Undefined,
        })
    }

    fn set(&mut self, id: u32, key: &str, value: Js) -> Result<()> {
        let i = id % STYLE;
        self.dirty = true;
        if id < STYLE && self.media_set(i, key, &value)? {
            return Ok(());
        }
        if id >= CLASS && key == "value" {
            return self.set(i, "className", value);
        }
        if id >= DATA {
            if key
                .as_bytes()
                .windows(2)
                .any(|p| p[0] == b'-' && p[1].is_ascii_lowercase())
            {
                return Err("invalid dataset key".into());
            }
            self.node_mut(i)
                .attrs
                .insert(data_key(key), json!(value.text()?));
            return Ok(());
        }
        if id >= STYLE {
            if key == "cssText" {
                return self.set(i, "style", value);
            }
            let property = css_key(key);
            let mut style = self
                .attr(i, "style")
                .unwrap_or("")
                .split(';')
                .filter(|s| {
                    !s.trim().is_empty()
                        && !s.split_once(':').is_some_and(|(k, _)| k.trim() == property)
                })
                .collect::<Vec<_>>()
                .join(";");
            let text = value.text()?;
            if !text.is_empty() {
                style.push_str(&format!(";{property}:{text};"));
            }
            self.node_mut(i)
                .attrs
                .insert("style".into(), json!(style.trim_start_matches(';')));
            return Ok(());
        }
        match (i, key) {
            (DOCUMENT, "cookie") => {
                let text = value.text()?;
                NET.with_borrow_mut(|n| {
                    let n = n.as_mut().unwrap();
                    crate::profile::document(&n.base, &mut n.http, Some(text));
                });
            }
            (DOCUMENT, "title") => self.set_title(value.text()?)?,
            (_, "text")
                if matches!(
                    self.node(i).tag.as_str(),
                    "script" | "option" | "a" | "title"
                ) =>
            {
                self.set_text(i, value.text()?)?
            }
            (_, "textContent" | "innerText") => self.set_text(
                i,
                if value == Null {
                    String::new()
                } else {
                    value.text()?
                },
            )?,
            (_, "innerHTML") => {
                let html = value.text()?;
                let doc = Html::parse_fragment(&html);
                let mut rows = vec![];
                for n in doc.root_element().children() {
                    if let Some(t) = n.value().as_text() {
                        rows.push((0, "#text", Default::default(), &**t))
                    } else if let Some(e) = scraper::ElementRef::wrap(n) {
                        super::super::tree(e, 0, &mut rows, 0)
                    }
                }
                self.clear(i);
                self.import(i, &rows);
            }
            (_, "hidden" | "disabled" | "checked") => {
                if value.truth() {
                    self.node_mut(i).attrs.insert(key.into(), json!(""));
                } else {
                    self.node_mut(i).attrs.remove(key);
                }
            }
            (LOCATION, "href") | (WINDOW, "location") => {
                let u = self.url.join(&value.text()?).map_err(|e| e.to_string())?;
                if u.origin() != self.url.origin()
                    || !matches!(u.scheme(), "http" | "https")
                    || !u.username().is_empty()
                    || u.password().is_some()
                {
                    return Err("navigation denied".into());
                }
                self.navigation = Some(u.to_string())
            }
            (
                _,
                "id" | "className" | "value" | "name" | "href" | "src" | "type" | "title" | "rel"
                | "style",
            ) => {
                let key = if key == "className" { "class" } else { key };
                self.node_mut(i)
                    .attrs
                    .insert(key.into(), json!(value.text()?));
            }
            _ => {
                self.node_mut(i).values.insert(key.into(), value);
            }
        }
        Ok(())
    }

    fn invoke(&mut self, receiver: Option<u32>, name: &str, args: &[Js]) -> Result<Js> {
        let id = receiver.unwrap_or(WINDOW);
        let i = id % STYLE;
        let first = args.first().cloned().unwrap_or(Undefined);
        Ok(match name {
            "MediaSource" | "supports" | "createObjectURL" | "revokeObjectURL"
            | "addSourceBuffer" | "appendBuffer" | "endOfStream" | "play" | "pause"
            | "arrayBuffer" => return self.media_call(i, name, args),
            "item" => self
                .node(i)
                .values
                .get(&arg(args, 0)?)
                .cloned()
                .unwrap_or(Null),
            "getComputedStyle" => {
                let Host(element) = first else {
                    return Err("expected element".into());
                };
                if element < 7 || element >= STYLE {
                    return Err("expected element".into());
                }
                let (decls, _) = self.computed(element)?;
                let result = self.create("#computed", "")?;
                for part in decls.split(';') {
                    if let Some((key, value)) = part.split_once(':') {
                        let key = key.trim();
                        let mut camel = String::new();
                        let mut up = false;
                        for c in key.chars() {
                            if c == '-' {
                                up = true
                            } else {
                                camel.push(if up { c.to_ascii_uppercase() } else { c });
                                up = false
                            }
                        }
                        let v = Text(value.trim().into());
                        self.node_mut(result).values.insert(key.into(), v.clone());
                        self.node_mut(result).values.insert(camel, v);
                    }
                }
                Host(result)
            }
            "readRule" => self
                .node(i)
                .values
                .get(&arg(args, 0)?)
                .cloned()
                .unwrap_or_else(|| Text(String::new())),
            "getBoundingClientRect" => {
                let (_, [x, y, w, h]) = self.computed(i)?;
                let result = self.create("#rect", "")?;
                for (k, v) in [
                    ("x", x),
                    ("left", x),
                    ("y", y),
                    ("top", y),
                    ("width", w),
                    ("height", h),
                    ("right", x + w),
                    ("bottom", y + h),
                ] {
                    self.node_mut(result)
                        .values
                        .insert(k.into(), Number(v as f64));
                }
                Host(result)
            }
            "matchMedia" => {
                let q = arg(args, 0)?;
                let matcher = self.create("#match", "")?;
                self.node_mut(matcher)
                    .values
                    .insert("matches".into(), Bool(super::super::media_matches(&q)));
                self.node_mut(matcher)
                    .values
                    .insert("media".into(), Text(q));
                Host(matcher)
            }
            "getElementById" => {
                let key = arg(args, 0)?;
                js_node(self.find(i, |n| self.attr(n, "id") == Some(&key)))
            }
            "querySelector" => {
                let q = arg(args, 0)?;
                js_node(self.find(i, |n| q.split(',').any(|s| self.matches(n, s))))
            }
            "querySelectorAll" => {
                let q = arg(args, 0)?;
                let mut found = vec![];
                self.find(i, |node| {
                    if q.split(',').any(|s| self.matches(node, s)) {
                        found.push(node)
                    }
                    false
                });
                self.collection(found)?
            }
            "closest" => {
                let selector = arg(args, 0)?;
                let mut n = i;
                while n != 0 && !self.matches(n, &selector) {
                    n = self.node(n).parent
                }
                js_node(n)
            }
            "matches" => Bool(self.matches(i, &arg(args, 0)?)),
            "createElement" => {
                let tag = arg(args, 0)?.to_ascii_lowercase();
                if tag.is_empty()
                    || !tag
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_:".contains(&c))
                {
                    return Err("invalid element".into());
                }
                Host(self.create(&tag, "")?)
            }
            "createTextNode" => Host(self.create("#text", &arg(args, 0)?)?),
            "getAttribute" => self
                .attr(i, &arg(args, 0)?.to_ascii_lowercase())
                .map_or(Null, |v| Text(v.into())),
            "hasAttribute" => Bool(
                self.node(i)
                    .attrs
                    .contains_key(&arg(args, 0)?.to_ascii_lowercase()),
            ),
            "setAttribute" | "removeAttribute" => {
                let key = arg(args, 0)?.to_ascii_lowercase();
                if name == "setAttribute" {
                    if key == "src"
                        && self.media_set(i, &key, &args.get(1).cloned().unwrap_or(Undefined))?
                    {
                        return Ok(Undefined);
                    }
                    self.node_mut(i).attrs.insert(key, json!(arg(args, 1)?));
                } else {
                    self.node_mut(i).attrs.remove(&key);
                }
                self.dirty = true;
                Undefined
            }
            "appendChild" | "removeChild" => {
                let Host(child) = first else {
                    return Err("expected node".into());
                };
                if child < 6 || child >= STYLE {
                    return Err("invalid node".into());
                }
                if name == "removeChild" {
                    if self.node(child).parent != i {
                        return Err("NotFoundError".into());
                    }
                    self.detach(child);
                } else {
                    self.append(i, child)?
                }
                first
            }
            "remove" => {
                self.detach(i);
                Undefined
            }
            "append" | "replaceChildren" => {
                if name == "replaceChildren" {
                    self.clear(i)
                }
                for item in args {
                    let child = match item {
                        Host(id) if (6..STYLE).contains(id) => *id,
                        _ => self.create("#text", &item.text()?)?,
                    };
                    self.append(i, child)?;
                }
                Undefined
            }
            "add" | "discard" | "toggle" | "contains" => {
                let mut tokens = self
                    .attr(i, "class")
                    .unwrap_or("")
                    .split_ascii_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let token = arg(args, 0)?;
                let has = tokens.contains(&token);
                if name == "contains" {
                    return Ok(Bool(has));
                }
                let add = name == "add" || name == "toggle" && args.get(1).map_or(!has, Js::truth);
                if add && !has {
                    tokens.push(token.clone())
                }
                if !add {
                    tokens.retain(|v| v != &token)
                }
                self.set(i, "className", Text(tokens.join(" ")))?;
                if name == "toggle" {
                    Bool(add)
                } else {
                    Undefined
                }
            }
            "setProperty" | "removeProperty" | "getPropertyValue" => {
                let key = arg(args, 0)?;
                let old = self.style(i, &key);
                if name != "getPropertyValue" {
                    self.set(
                        id,
                        &key,
                        Text(if name == "removeProperty" {
                            String::new()
                        } else {
                            arg(args, 1)?
                        }),
                    )?;
                }
                if name == "setProperty" {
                    Undefined
                } else {
                    Text(old)
                }
            }
            "log" => {
                if self.logs.len() < 256 {
                    self.logs.push(
                        args.iter()
                            .map(|x| x.text().unwrap_or_else(|_| "[object]".into()))
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(4096)
                            .collect(),
                    )
                }
                Undefined
            }
            "now" => Number(self.start.elapsed().as_secs_f64() * 1000.),
            "click" => {
                self.event(i, "click", true);
                Undefined
            }
            "preventDefault" => {
                self.node_mut(i)
                    .values
                    .insert("defaultPrevented".into(), Bool(true));
                Undefined
            }
            "addEventListener" | "removeEventListener" => {
                let key = (i, arg(args, 0)?);
                if let Some(v @ Object(_)) = args.get(1) {
                    let list = self.events.entry(key).or_default();
                    if name == "addEventListener" {
                        if list.len() < 128 && !list.contains(v) {
                            list.push(v.clone())
                        }
                    } else {
                        list.retain(|x| x != v)
                    }
                }
                Undefined
            }
            "queueMicrotask" => {
                if self.jobs.len() >= 1024 {
                    return Err("job limit".into());
                }
                self.jobs.push_back(Job {
                    continuation: None,
                    callback: first,
                    receiver: Undefined,
                    args: vec![],
                });
                Undefined
            }
            "setTimeout" | "setInterval" | "requestAnimationFrame" => {
                if self.timers.len() >= 512 {
                    return Err("timer limit".into());
                }
                let delay = if name == "requestAnimationFrame" {
                    16
                } else {
                    args.get(1).unwrap_or(&Undefined).number()? as u64
                };
                self.serial += 1;
                self.timers.push(Timer {
                    id: self.serial,
                    due: Instant::now() + Duration::from_millis(delay.min(i32::MAX as u64)),
                    interval: (name == "setInterval")
                        .then_some(Duration::from_millis(delay.clamp(4, i32::MAX as u64))),
                    job: Job {
                        continuation: None,
                        callback: first,
                        receiver: Host(WINDOW),
                        args: args.get(2..).unwrap_or_default().into(),
                    },
                });
                Number(self.serial as f64)
            }
            "clearTimeout" => {
                let n = first.number()? as u32;
                self.timers.retain(|t| t.id != n);
                Undefined
            }
            "Event" => {
                let event = self.create("#event", "")?;
                self.node_mut(event)
                    .values
                    .insert("type".into(), Text(arg(args, 0)?));
                Host(event)
            }
            "dispatchEvent" => {
                let Host(event) = first else {
                    return Err("expected Event".into());
                };
                if event >= STYLE || self.node(event).tag != "#event" {
                    return Err("expected Event".into());
                }
                let name = self
                    .node(event)
                    .values
                    .get("type")
                    .ok_or("missing event type")?
                    .text()?;
                self.emit(i, &name, false, event);
                Bool(self.node(event).values.get("defaultPrevented") != Some(&Bool(true)))
            }
            "WebSocket" | "EventSource" => {
                if args.len() != 1 {
                    return Err("unsupported transport options".into());
                }
                let url = arg(args, 0)?;
                let ws = name == "WebSocket";
                let channel = if ws { &self.socket } else { &self.stream };
                if channel.is_some() {
                    return Err("one active connection per API per page".into());
                }
                let target = self.create(if ws { "#socket" } else { "#stream" }, "")?;
                let spec = Some((target, url.clone()));
                if ws {
                    self.socket = spec
                } else {
                    self.stream = spec
                }
                self.node_mut(target).values.insert("url".into(), Text(url));
                self.node_mut(target)
                    .values
                    .insert("readyState".into(), Number(0.));
                Host(target)
            }
            "send" => {
                let data = arg(args, 0)?;
                if self.node(i).values.get("readyState") != Some(&Number(1.)) {
                    return Err("InvalidStateError".into());
                }
                if data.len() > 65536 || self.outgoing.len() >= 32 {
                    return Err("outgoing message limit".into());
                }
                self.outgoing.push(json!(data));
                Undefined
            }
            "close" => {
                if self.socket.as_ref().is_some_and(|(id, _)| *id == i) {
                    self.node_mut(i)
                        .values
                        .insert("readyState".into(), Number(2.));
                    self.outgoing.push(V::Null);
                }
                if self.stream.as_ref().is_some_and(|(id, _)| *id == i) {
                    self.stream = None;
                    self.node_mut(i)
                        .values
                        .insert("readyState".into(), Number(2.));
                }
                Undefined
            }
            "resolve" | "reject" => {
                if name == "resolve"
                    && matches!(first,Host(key) if key<STYLE && self.node(key).tag=="#promise")
                {
                    return Ok(first);
                }
                let promise = self.create("#promise", "")?;
                let result = if name == "resolve" {
                    Ok(first)
                } else {
                    Err(first.text()?)
                };
                self.resolve(promise, result)?;
                Host(promise)
            }
            "fetch" => {
                if args.len() != 1 {
                    return Err("fetch options unsupported".into());
                }
                let promise = self.create("#promise", "")?;
                match super::super::transfer(
                    &arg(args, 0)?,
                    "GET",
                    b"",
                    super::super::Resource::Fetch,
                    super::super::Mode::SameOrigin,
                    &[],
                )
                .ok()
                {
                    Some((code, body, _)) => {
                        let response = self.create("#response", "")?;
                        self.buffers.insert(response, body);
                        self.node_mut(response)
                            .values
                            .insert("bodyUsed".into(), Bool(false));
                        self.node_mut(response)
                            .values
                            .insert("status".into(), Number(code as f64));
                        self.node_mut(response)
                            .values
                            .insert("ok".into(), Bool((200..300).contains(&code)));
                        self.node_mut(promise)
                            .values
                            .insert("result".into(), Host(response));
                    }
                    None => {
                        self.node_mut(promise)
                            .values
                            .insert("error".into(), Text("fetch rejected".into()));
                    }
                }
                Host(promise)
            }
            "consume" => {
                if self.node(i).tag != "#response"
                    || self.node(i).values.get("bodyUsed") == Some(&Bool(true))
                {
                    return Err("body already consumed".into());
                }
                self.node_mut(i)
                    .values
                    .insert("bodyUsed".into(), Bool(true));
                Text(self.response_text(i))
            }
            "responseText" => {
                let promise = self.create("#promise", "")?;
                if self.node(i).values.get("bodyUsed") == Some(&Bool(true)) {
                    self.resolve(promise, Err("response body already consumed".into()))?;
                    return Ok(Host(promise));
                }
                self.node_mut(i)
                    .values
                    .insert("bodyUsed".into(), Bool(true));
                let body = self.response_text(i);
                self.node_mut(promise)
                    .values
                    .insert("result".into(), Text(body));
                Host(promise)
            }
            "then" | "catch" => {
                let target = self.create("#promise", "")?;
                let (success, failure) = if name == "catch" {
                    (Undefined, first)
                } else {
                    (first, args.get(1).cloned().unwrap_or(Undefined))
                };
                self.subscribe(
                    i,
                    Reaction {
                        success,
                        failure,
                        target,
                    },
                )?;
                Host(target)
            }
            _ => return Err(format!("unsupported operation {name}")),
        })
    }
}
