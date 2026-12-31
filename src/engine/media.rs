//! Native MediaSource handles. Media bytes never pass through a JS string.
use super::*;
use crate::mse::command;

pub(super) struct TrackGroup {
    source: u32,
    element: u32,
    tracks: Vec<u32>,
    updating: Vec<u32>,
    published: bool,
    started: bool,
}

impl Dom {
    pub(super) fn media_active(&self) -> bool {
        self.media
            .iter()
            .any(|g| g.started || !g.updating.is_empty())
    }

    pub(super) fn response_text(&mut self, id: u32) -> String {
        let body = self.buffers.remove(&id).unwrap_or_default();
        String::from_utf8_lossy(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body)).into_owned()
    }
    pub(super) fn track_group(&self, id: u32) -> Option<(u32, &TrackGroup)> {
        self.media
            .iter()
            .enumerate()
            .find(|(_, group)| {
                group.element == id || group.source == id || group.tracks.contains(&id)
            })
            .map(|(index, group)| (index as u32 + 1, group))
    }
    pub(super) fn media_property(&self, i: u32, key: &str) -> Option<Js> {
        let tag = self.node(i).tag.as_str();
        Some(match (tag, key) {
            ("#response", "arrayBuffer") => Builtin("web:arrayBuffer"),
            ("#media", "addSourceBuffer") => Builtin("web:addSourceBuffer"),
            ("#media", "endOfStream") => Builtin("web:endOfStream"),
            ("#buffer", "appendBuffer") => Builtin("web:appendBuffer"),
            ("#buffer", "updating") => Bool(self.track_group(i)?.1.updating.contains(&i)),
            ("video" | "audio", "readyState") if self.track_group(i).is_none() => Number(0.),
            ("#media", "readyState") => {
                let (_, g) = self.track_group(i)?;
                Text(
                    if g.element == 0 {
                        "closed"
                    } else if self.node(i).values.contains_key("ended") {
                        "ended"
                    } else {
                        "open"
                    }
                    .into(),
                )
            }
            ("video" | "audio", "play") => Builtin("web:play"),
            ("video" | "audio", "pause") => Builtin("web:pause"),
            ("video" | "audio", "paused") => {
                Bool(self.node(i).values.get("paused") != Some(&Bool(false)))
            }
            ("video" | "audio", "currentTime") => {
                Number(self.track_group(i).map_or(0., |(slot, _)| {
                    command("time", slot, 0, "", &[], 0., 0.).max(0.)
                }))
            }
            ("video", "videoWidth" | "videoHeight") => {
                let size = self.track_group(i).map_or(0, |(slot, _)| {
                    command("dimensions", slot, 0, "", &[], 0., 0.).max(0.) as u32
                });
                Number(if key == "videoWidth" {
                    size >> 16
                } else {
                    size & 65535
                } as f64)
            }
            _ => return None,
        })
    }

    pub(super) fn media_set(&mut self, i: u32, key: &str, value: &Js) -> Result<bool> {
        if !matches!(self.node(i).tag.as_str(), "video" | "audio" | "#media") {
            return Ok(false);
        }
        if key == "src" && self.node(i).tag != "#media" {
            let url = value.text()?;
            let group = self
                .media
                .iter()
                .position(|g| g.published && url == self.node(g.source).data);
            let Some(index) = group else { return Ok(false) };
            if self.media[index].element != 0 || self.track_group(i).is_some() {
                return Err("already attached".into());
            }
            if command("open", index as u32 + 1, 0, "", &[], 0., 0.) != 1. {
                return Err("media pipeline unavailable".into());
            }
            self.media[index].element = i;
            let source = self.media[index].source;
            self.node_mut(i).attrs.insert("src".into(), json!(url));
            self.event(source, "sourceopen", false);
            self.dirty = true;
            return Ok(true);
        }
        let Some((id, _)) = self.track_group(i) else {
            return Ok(false);
        };
        let (op, number) = match key {
            "currentTime" => ("seek", value.number()?),
            "volume" => ("volume", value.number()?),
            "duration" if self.node(i).tag == "#media" => ("duration", value.number()?),
            "muted" => ("mute", u8::from(value.truth()) as f64),
            _ => return Ok(false),
        };
        if command(op, id, 0, "", &[], number, 0.) != 1. {
            return Err(format!("media {op} failed"));
        }
        self.node_mut(i).values.insert(key.into(), value.clone());
        Ok(true)
    }

    pub(super) fn media_call(&mut self, i: u32, op: &str, args: &[Js]) -> Result<Js> {
        if op == "supports" {
            return Ok(Bool(
                command("supports", 0, 0, &arg(args, 0)?, &[], 0., 0.) == 1.,
            ));
        }
        if op == "MediaSource" {
            if self.media.len() >= 4 {
                return Err("media element quota".into());
            }
            let source = self.create("#media", "")?;
            self.media.push(TrackGroup {
                source,
                element: 0,
                tracks: vec![],
                updating: vec![],
                published: false,
                started: false,
            });
            return Ok(Host(source));
        }
        if op == "revokeObjectURL" {
            let url = arg(args, 0)?;
            if let Some(idx) = self
                .media
                .iter()
                .position(|g| self.node(g.source).data == url)
            {
                self.media[idx].published = false
            }
            return Ok(Undefined);
        }
        if op == "createObjectURL" {
            let Some(&Host(source)) = args.first() else {
                return Err("expected MediaSource".into());
            };
            let index = self
                .media
                .iter()
                .position(|g| g.source == source)
                .ok_or("expected MediaSource")?;
            let uri = format!(
                "blob:{}/{}",
                self.url.origin().ascii_serialization(),
                source
            );
            self.media[index].published = true;
            self.node_mut(source).data = uri.clone();
            return Ok(Text(uri));
        }
        if op == "arrayBuffer" {
            if self.body_locked(i) || !self.buffers.contains_key(&i) {
                let promise = self.create("#promise", "")?;
                self.resolve(promise, Err("TypeError: body already consumed".into()))?;
                return Ok(Host(promise));
            }
            let data = self.buffers.remove(&i).unwrap();
            let bytes = self.create("#arraybuffer", "")?;
            self.node_mut(bytes)
                .values
                .insert("byteLength".into(), Number(data.len() as f64));
            self.node_mut(i)
                .values
                .insert("bodyUsed".into(), Bool(true));
            self.buffers.insert(bytes, data);
            let promise = self.create("#promise", "")?;
            self.resolve(promise, Ok(Host(bytes)))?;
            return Ok(Host(promise));
        }
        let (slot, source) = self.track_group(i).ok_or("media source detached")?;
        let index = (slot - 1) as usize;
        if source.element == 0 {
            return Err("InvalidStateError".into());
        }
        match op {
            "addSourceBuffer" if i == source.source => {
                let mime = arg(args, 0)?;
                let track = source.tracks.len() as i32;
                if command("add", slot, track, &mime, &[], 0., 0.) != 1. {
                    return Err("unsupported media track".into());
                }
                let buffer = self.create("#buffer", "")?;
                self.media[index].tracks.push(buffer);
                Ok(Host(buffer))
            }
            "appendBuffer" => {
                let track = source
                    .tracks
                    .iter()
                    .position(|&id| id == i)
                    .ok_or("missing source buffer")?;
                let Some(&Host(bytes)) = args.first() else {
                    return Err("expected ArrayBuffer".into());
                };
                if bytes >= STYLE
                    || !matches!(self.node(bytes).tag.as_str(), "#arraybuffer" | "#bytes")
                    || source.updating.contains(&i)
                {
                    return Err("invalid append".into());
                }
                let data = self.bytes(bytes).ok_or("detached ArrayBuffer")?;
                if command("append", slot, track as i32, "", data, 0., 0.) != 1. {
                    return Err("media append failed".into());
                }
                self.media[index].updating.push(i);
                self.event(i, "updatestart", false);
                Ok(Undefined)
            }
            "endOfStream" if source.source == i => {
                if !source.updating.is_empty() || command("end", slot, 0, "", &[], 0., 0.) != 1. {
                    return Err("media end failed".into());
                }
                self.node_mut(i).values.insert("ended".into(), Bool(true));
                self.event(i, "sourceended", false);
                Ok(Undefined)
            }
            "play" | "pause" if source.element == i => {
                if command(op, slot, 0, "", &[], 0., 0.) != 1. {
                    return Err(format!("media {op} failed"));
                }
                self.media[index].started = op == "play";
                self.node_mut(i)
                    .values
                    .insert("paused".into(), Bool(op == "pause"));
                self.dirty = true;
                self.event(i, op, false);
                if op == "play" {
                    let pending = self.create("#promise", "")?;
                    self.node_mut(i)
                        .values
                        .insert("pendingPlay".into(), Host(pending));
                    Ok(Host(pending))
                } else {
                    Ok(Undefined)
                }
            }
            _ => Err("invalid media receiver".into()),
        }
    }

    pub(super) fn toggle_media(&mut self, target: u64) {
        let group = match target {
            1..=4 => self.media.get(target as usize - 1),
            0 | 5 | 6 => self
                .media
                .iter()
                .filter(|g| g.element != 0 && self.find(DOCUMENT, |id| id == g.element) != 0)
                .max_by_key(|g| g.started),
            _ => None,
        };
        let Some(group) = group.filter(|g| g.element != 0) else {
            return;
        };
        let element = group.element;
        let result = if target >= 5 {
            let time = self
                .media_property(element, "currentTime")
                .unwrap_or(Number(0.))
                .number()
                .unwrap_or_default();
            let offset = if target == 5 { -5. } else { 5. };
            self.media_set(element, "currentTime", &Number((time + offset).max(0.)))
                .map(|_| Undefined)
        } else {
            self.media_call(element, if group.started { "pause" } else { "play" }, &[])
        };
        if let Err(e) = result {
            self.logs.push(e)
        }
    }

    pub(super) fn media_events(&mut self) {
        for index in 0..self.media.len() {
            let slot = index as u32 + 1;
            let group = &mut self.media[index];
            let element = group.element;
            if element == 0 {
                continue;
            }
            let mut done = vec![];
            group.updating.retain(|id| {
                let Some(track) = group.tracks.iter().position(|key| key == id) else {
                    return false;
                };
                if command("busy", slot, track as i32, "", &[], 0., 0.) > 0. {
                    true
                } else {
                    done.push(*id);
                    false
                }
            });
            let running = group.started;
            for id in done {
                self.event(id, "update", false);
                self.event(id, "updateend", false);
            }
            if running && command("time", slot, 0, "", &[], 0., 0.) > 0. {
                if let Some(Host(promise)) = self.node_mut(element).values.remove("pendingPlay") {
                    let _ = self.resolve(promise, Ok(Undefined));
                    self.event(element, "playing", false)
                }
            }
        }
        unsafe { crate::mse::media_present() }
    }
}
