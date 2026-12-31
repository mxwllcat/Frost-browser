//! Byte-oriented DOM APIs. Views keep their backing buffer alive and Blob
//! takes an immutable copy. The byte limit covers all outstanding bodies.
use super::*;

fn position(value: Option<&Js>, default: usize, len: usize) -> Result<usize> {
    let Some(n) = value.filter(|v| **v != Undefined) else {
        return Ok(default);
    };
    let n = n.number()?.trunc();
    Ok(if n < 0. {
        len.saturating_sub((-n) as usize)
    } else {
        (n as usize).min(len)
    })
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let n = u32::from_be_bytes([
            0,
            group[0],
            *group.get(1).unwrap_or(&0),
            *group.get(2).unwrap_or(&0),
        ]);
        for k in 0..4 {
            result.push(if k > group.len() {
                '='
            } else {
                ALPHABET[((n >> (18 - 6 * k)) & 63) as usize] as char
            })
        }
    }
    result
}
impl Dom {
    pub(super) fn store_bytes(&mut self, id: u32, data: Vec<u8>) -> Result<()> {
        if self
            .buffers
            .values()
            .map(Vec::len)
            .sum::<usize>()
            .saturating_add(data.len())
            > 48 * 1024 * 1024
        {
            return Err("buffer quota exceeded".into());
        }
        self.buffers.insert(id, data);
        Ok(())
    }
    pub(super) fn bytes(&self, id: u32) -> Option<&[u8]> {
        if let Some((source, range)) = self.views.get(&id) {
            self.buffers.get(source)?.get(range.clone())
        } else {
            self.buffers.get(&id).map(Vec::as_slice)
        }
    }
    pub(super) fn bytes_mut(&mut self, id: u32) -> Option<&mut [u8]> {
        let (source, range) = self.views.get(&id)?;
        self.buffers.get_mut(source)?.get_mut(range.clone())
    }
    pub(super) fn view(&mut self, source: u32, offset: usize, length: usize) -> Result<Js> {
        let end = offset.checked_add(length).ok_or("offset limit")?;
        if end > self.buffers.get(&source).ok_or("invalid buffer")?.len() {
            return Err("invalid offset".into());
        }
        let id = self.create("#bytes", "")?;
        self.node_mut(id).values.extend([
            ("length".into(), Number(length as f64)),
            ("byteLength".into(), Number(length as f64)),
            ("byteOffset".into(), Number(offset as f64)),
            ("buffer".into(), Host(source)),
        ]);
        self.views.insert(id, (source, offset..end));
        Ok(Host(id))
    }
    pub(super) fn byte_view(&mut self, bytes: Vec<u8>) -> Result<Js> {
        let buffer = self.create("#arraybuffer", "")?;
        let size = bytes.len();
        self.node_mut(buffer)
            .values
            .insert("byteLength".into(), Number(size as f64));
        self.store_bytes(buffer, bytes)?;
        self.view(buffer, 0, size)
    }
    pub(super) fn binary_member(&self, id: u32, key: &str) -> Option<Js> {
        Some(match (self.node(id).tag.as_str(), key) {
            ("#bytes", "subarray") => Builtin("web:subarray"),
            ("#bytes", "slice") => Builtin("web:byteSlice"),
            ("#blob", "arrayBuffer") => Builtin("web:blobBuffer"),
            ("#blob", "text") => Builtin("web:blobText"),
            ("#encoder", "encode") => Builtin("web:encode"),
            ("#decoder", "decode") => Builtin("web:decode"),
            ("#controllerStream", "enqueue") => Builtin("web:enqueue"),
            ("#controllerStream", "close") => Builtin("web:streamClose"),
            ("#readable", "getReader") => Builtin("web:streamReader"),
            ("#readable" | "#body", "pipeThrough") => Builtin("web:pipeThrough"),
            ("#streamReader", "read") => Builtin("web:streamRead"),
            _ => return None,
        })
    }
    fn decode(&mut self, i: u32, bytes: &[u8], stream: bool) -> Result<Js> {
        let mut data = self.decoders.remove(&i).unwrap_or_default();
        let initial = self.node(i).values.get("started") != Some(&Bool(true));
        data.extend_from_slice(bytes);
        if stream {
            if let Err(e) = std::str::from_utf8(&data) {
                if e.error_len().is_none() {
                    self.decoders.insert(i, data.split_off(e.valid_up_to()));
                }
            }
        }
        let started = stream && (!data.is_empty() || !initial);
        self.node_mut(i)
            .values
            .insert("started".into(), Bool(started));
        let content = if initial && self.node(i).values.get("ignoreBOM") != Some(&Bool(true)) {
            data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)
        } else {
            &data
        };
        if self.node(i).values.get("fatal") == Some(&Bool(true))
            && !content.is_empty()
            && std::str::from_utf8(content).is_err()
        {
            return Err("TypeError: invalid UTF-8".into());
        }
        Ok(Text(String::from_utf8_lossy(content).into_owned()))
    }

    pub(super) fn binary_operation(&mut self, i: u32, name: &str, args: &[Js]) -> Result<Js> {
        let first = args.first().cloned().unwrap_or(Undefined);
        Ok(match name {
            "Blob" => {
                let mut bytes = vec![];
                let media = arg(args, 0)?;
                let media = if media.bytes().all(|c| (32..127).contains(&c)) {
                    media.to_ascii_lowercase()
                } else {
                    String::new()
                };
                for part in args.iter().skip(1) {
                    match part {
                        Host(id) => {
                            bytes.extend_from_slice(self.bytes(*id).ok_or("invalid binary part")?)
                        }
                        value => bytes.extend_from_slice(value.text()?.as_bytes()),
                    }
                    if bytes.len() > 8 * 1024 * 1024 {
                        return Err("Blob size limit".into());
                    }
                }
                let blob = self.create("#blob", &media)?;
                self.node_mut(blob).values.extend([
                    ("type".into(), Text(media)),
                    ("size".into(), Number(bytes.len() as f64)),
                ]);
                self.store_bytes(blob, bytes)?;
                Host(blob)
            }
            "blobText" | "blobBuffer" => {
                let promise = self.create("#promise", "")?;
                let data = self.bytes(i).ok_or("invalid Blob")?.to_owned();
                let result = if name == "blobText" {
                    Text(String::from_utf8_lossy(&data).into_owned())
                } else {
                    let array = self.create("#arraybuffer", "")?;
                    self.node_mut(array)
                        .values
                        .insert("byteLength".into(), Number(data.len() as f64));
                    self.store_bytes(array, data)?;
                    Host(array)
                };
                self.resolve(promise, Ok(result))?;
                Host(promise)
            }
            "subarray" | "byteSlice" => {
                let (buffer, range) = self.views.get(&i).ok_or("invalid byte view")?.clone();
                let start = position(args.first(), 0, range.len())?;
                let end = position(args.get(1), range.len(), range.len())?.max(start);
                if name == "byteSlice" {
                    self.byte_view(self.bytes(i).ok_or("invalid view")?[start..end].to_vec())?
                } else {
                    self.view(buffer, range.start + start, end - start)?
                }
            }
            "atob" => {
                let input = first.text()?;
                if input.len() > 8 * 1024 * 1024 {
                    return Err("base64 length limit".into());
                }
                let bytes = data_url::forgiving_base64::decode_to_vec(input.as_bytes())
                    .map_err(|_| "invalid base64")?;
                Text(bytes.into_iter().map(char::from).collect())
            }
            "btoa" => {
                let input = first.text()?;
                if input.len() > 4 * 1024 * 1024 {
                    return Err("base64 length limit".into());
                }
                let data = input
                    .chars()
                    .map(|c| u8::try_from(c).map_err(|_| "non-byte character"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Text(base64(&data))
            }
            "TextEncoder" | "TextDecoder" | "TextDecoderStream" | "TextEncoderStream" => {
                let encoding = args
                    .first()
                    .filter(|v| **v != Undefined)
                    .map_or(Ok("utf-8".to_string()), Js::text)?;
                if !matches!(name, "TextEncoder" | "TextEncoderStream")
                    && !matches!(
                        encoding.trim().to_ascii_lowercase().as_str(),
                        "utf-8" | "utf8" | "unicode-1-1-utf-8"
                    )
                {
                    return Err("unsupported encoding".into());
                }
                let tag = match name {
                    "TextEncoder" => "#encoder",
                    "TextEncoderStream" => "#encoderStream",
                    "TextDecoder" => "#decoder",
                    _ => "#decoderStream",
                };
                let id = self.create(tag, "")?;
                self.node_mut(id).values.extend([
                    ("encoding".into(), Text("utf-8".into())),
                    ("fatal".into(), Bool(args.get(1).is_some_and(Js::truth))),
                    ("ignoreBOM".into(), Bool(args.get(2).is_some_and(Js::truth))),
                ]);
                Host(id)
            }
            "encode" => self.byte_view(if first == Undefined {
                vec![]
            } else {
                first.text()?.into_bytes()
            })?,
            "decode" => {
                let input = match first {
                    Undefined => vec![],
                    Host(key) => self.bytes(key).ok_or("TypeError: expected bytes")?.to_vec(),
                    _ => return Err("TypeError: expected bytes".into()),
                };
                self.decode(i, &input, args.get(1).is_some_and(Js::truth))?
            }
            "ReadableStream" => {
                let stream = self.create("#readable", "")?;
                self.streams.insert(stream, Default::default());
                self.node_mut(stream)
                    .values
                    .insert("locked".into(), Bool(false));
                let control = self.create("#controllerStream", "")?;
                self.node_mut(control).parent = stream;
                self.node_mut(stream)
                    .values
                    .insert("controller".into(), Host(control));
                Host(stream)
            }
            "controller" => self
                .node(i)
                .values
                .get("controller")
                .cloned()
                .ok_or("invalid stream")?,
            "enqueue" | "streamClose" => {
                if self.node(i).tag != "#controllerStream" {
                    return Err("invalid controller".into());
                }
                let parent = self.node(i).parent;
                if self.node(parent).values.get("closed") == Some(&Bool(true)) {
                    return Err("TypeError: stream closed".into());
                }
                if name == "streamClose" {
                    self.node_mut(parent)
                        .values
                        .insert("closed".into(), Bool(true));
                } else {
                    let queue = self.streams.get_mut(&parent).ok_or("missing stream")?;
                    if queue.len() >= 1024 {
                        return Err("stream queue limit".into());
                    }
                    queue.push_back(first)
                }
                Undefined
            }
            "pipeThrough" => {
                let Host(decoder) = first else {
                    return Err("TypeError: expected transform".into());
                };
                if decoder >= STYLE
                    || !matches!(
                        self.node(decoder).tag.as_str(),
                        "#decoderStream" | "#encoderStream"
                    )
                    || self.node(i).values.get("locked") == Some(&Bool(true))
                {
                    return Err("TypeError: invalid stream".into());
                }
                let encode = self.node(decoder).tag == "#encoderStream";
                let mut chunks = if self.node(i).tag == "#body" {
                    let owner = self.node(i).parent;
                    let data = self.buffers.remove(&owner).ok_or("body consumed")?;
                    self.node_mut(owner)
                        .values
                        .insert("bodyUsed".into(), Bool(true));
                    VecDeque::from([self.byte_view(data)?])
                } else {
                    if self.node(i).values.get("closed") != Some(&Bool(true)) {
                        return Err("open transform input unsupported".into());
                    }
                    self.streams.remove(&i).ok_or("stream used")?
                };
                self.node_mut(i).values.insert("locked".into(), Bool(true));
                let stream = self.create("#readable", "")?;
                let mut output = VecDeque::new();
                while let Some(chunk) = chunks.pop_front() {
                    if encode {
                        let bytes = chunk.text()?.into_bytes();
                        if !bytes.is_empty() {
                            output.push_back(self.byte_view(bytes)?)
                        }
                        continue;
                    }
                    let Host(key) = chunk else {
                        return Err("TypeError: expected bytes".into());
                    };
                    let bytes = self.bytes(key).ok_or("TypeError: expected bytes")?.to_vec();
                    let text = self.decode(decoder, &bytes, true)?;
                    if text != Text(String::new()) {
                        output.push_back(text)
                    }
                }
                if !encode {
                    let last = self.decode(decoder, &[], false)?;
                    if last != Text(String::new()) {
                        output.push_back(last)
                    }
                }
                self.streams.insert(stream, output);
                self.node_mut(stream)
                    .values
                    .insert("closed".into(), Bool(true));
                Host(stream)
            }
            "streamReader" => {
                if self.node(i).values.get("locked") == Some(&Bool(true)) {
                    return Err("TypeError: stream locked".into());
                }
                let reader = self.create("#streamReader", "")?;
                self.node_mut(reader).parent = i;
                self.node_mut(i).values.insert("locked".into(), Bool(true));
                Host(reader)
            }
            "streamRead" => {
                let stream = self.node(i).parent;
                let chunk = self
                    .streams
                    .get_mut(&stream)
                    .ok_or("missing stream")?
                    .pop_front();
                if chunk.is_none() && self.node(stream).values.get("closed") != Some(&Bool(true)) {
                    return Err("open stream needs pull".into());
                }
                let record = self.create("#readResult", "")?;
                self.node_mut(record)
                    .values
                    .insert("done".into(), Bool(chunk.is_none()));
                if let Some(value) = chunk {
                    self.node_mut(record).values.insert("value".into(), value);
                }
                let promise = self.create("#promise", "")?;
                self.resolve(promise, Ok(Host(record)))?;
                Host(promise)
            }
            _ => return Err("invalid binary operation".into()),
        })
    }
}
