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
        self.typed_view(source, offset, length, "Uint8Array")
    }
    fn typed_view(&mut self, source: u32, offset: usize, length: usize, kind: &str) -> Result<Js> {
        let width = Self::element_size(kind);
        if offset % width != 0 || length % width != 0 {
            return Err("unaligned typed array".into());
        }
        let end = offset.checked_add(length).ok_or("offset limit")?;
        if end > self.buffers.get(&source).ok_or("invalid buffer")?.len() {
            return Err("invalid offset".into());
        }
        let id = self.create("#bytes", kind)?;
        self.node_mut(id).values.extend([
            ("BYTES_PER_ELEMENT".into(), Number(width as f64)),
            ("length".into(), Number((length / width) as f64)),
            ("byteLength".into(), Number(length as f64)),
            ("byteOffset".into(), Number(offset as f64)),
            ("buffer".into(), Host(source)),
        ]);
        self.views.insert(id, (source, offset..end));
        Ok(Host(id))
    }
    fn element_size(kind: &str) -> usize {
        match kind {
            "Int16Array" | "Uint16Array" => 2,
            "Int32Array" | "Uint32Array" | "Float32Array" => 4,
            "Float64Array" => 8,
            _ => 1,
        }
    }
    pub(super) fn element(&self, id: u32, index: usize) -> Js {
        let kind = self.node(id).data.as_str();
        let size = Self::element_size(kind);
        let Some(chunk) = self.bytes(id).and_then(|b| b.chunks_exact(size).nth(index)) else {
            return Undefined;
        };
        Number(match kind {
            "Int8Array" => (chunk[0] as i8) as f64,
            "Uint16Array" => u16::from_ne_bytes(chunk.try_into().unwrap()) as f64,
            "Int16Array" => i16::from_ne_bytes(chunk.try_into().unwrap()) as f64,
            "Int32Array" => i32::from_ne_bytes(chunk.try_into().unwrap()) as f64,
            "Uint32Array" => u32::from_ne_bytes(chunk.try_into().unwrap()) as f64,
            "Float32Array" => f32::from_ne_bytes(chunk.try_into().unwrap()) as f64,
            "Float64Array" => f64::from_ne_bytes(chunk.try_into().unwrap()),
            _ => chunk[0] as f64,
        })
    }
    pub(super) fn put_element(&mut self, id: u32, index: usize, n: f64) -> Result<()> {
        let kind = self.node(id).data.as_str();
        let size = Self::element_size(kind);
        let bits = match kind {
            "Float64Array" => n.to_bits().to_ne_bytes().to_vec(),
            "Float32Array" => (n as f32).to_ne_bytes().to_vec(),
            "Uint8ClampedArray" => vec![n.clamp(0., 255.).round_ties_even() as u8],
            _ => {
                let raw = n.trunc().rem_euclid(4294967296.) as u32;
                match size {
                    1 => vec![raw as u8],
                    2 => (raw as u16).to_ne_bytes().to_vec(),
                    _ => raw.to_ne_bytes().to_vec(),
                }
            }
        };
        if let Some(view) = self
            .bytes_mut(id)
            .and_then(|data| data.chunks_exact_mut(size).nth(index))
        {
            view.copy_from_slice(&bits);
        }
        Ok(())
    }
    pub(super) fn typed_array(&mut self, kind: &str, args: &[Js]) -> Result<Js> {
        let width = Self::element_size(kind);
        let input = args.first().unwrap_or(&Undefined);
        if let Host(buffer) = *input {
            if self.node(buffer).tag == "#arraybuffer" {
                let len = self.bytes(buffer).ok_or("invalid buffer")?.len();
                let offset = args.get(1).map_or(Ok(0.), Js::number)?.trunc();
                if offset < 0. || offset > len as f64 {
                    return Err("invalid offset".into());
                }
                let offset = offset as usize;
                let size = match args.get(2) {
                    None | Some(Undefined) => (len - offset) as f64,
                    Some(n) => n.number()?.trunc() * width as f64,
                };
                if size < 0. || size > (len - offset) as f64 {
                    return Err("invalid byte length".into());
                }
                return self.typed_view(buffer, offset, size as usize, kind);
            }
        }
        let count = match input {
            Host(source) if self.views.contains_key(source) => {
                self.bytes(*source).unwrap().len() / Self::element_size(&self.node(*source).data)
            }
            _ => {
                let count = input.number()?.trunc();
                if count < 0. || count > 1048576. {
                    return Err("invalid typed array length".into());
                }
                count as usize
            }
        };
        if count > 1048576 {
            return Err("typed array length limit".into());
        }
        let bytes = count * width;
        let buffer = self.create("#arraybuffer", "")?;
        self.store_bytes(buffer, vec![0; bytes])?;
        self.node_mut(buffer)
            .values
            .insert("byteLength".into(), Number(bytes as f64));
        let result = self.typed_view(buffer, 0, bytes, kind)?;
        if let (Host(src), Host(dest)) = (input, &result) {
            for index in 0..count {
                self.put_element(*dest, index, self.element(*src, index).number()?)?
            }
        }
        Ok(result)
    }
    pub(super) fn data_view(&mut self, args: &[Js]) -> Result<Js> {
        let Some(&Host(buffer)) = args.first() else {
            return Err("TypeError: DataView needs an ArrayBuffer".into());
        };
        if self.node(buffer).tag != "#arraybuffer" {
            return Err("TypeError: expected ArrayBuffer".into());
        }
        let n = self.bytes(buffer).ok_or("missing buffer")?.len();
        let start = args.get(1).map_or(Ok(0.), Js::number)?.trunc();
        if start < 0. || start > n as f64 {
            return Err("RangeError: invalid byte offset".into());
        }
        let start = start as usize;
        let size = match args.get(2) {
            None | Some(Undefined) => (n - start) as f64,
            Some(x) => x.number()?.trunc(),
        };
        if size < 0. || size > (n - start) as f64 {
            return Err("RangeError: invalid byte length".into());
        }
        let len = size as usize;
        let view = self.create("#dataview", "")?;
        self.node_mut(view).values.extend([
            ("byteLength".into(), Number(len as f64)),
            ("byteOffset".into(), Number(start as f64)),
            ("buffer".into(), Host(buffer)),
        ]);
        self.views.insert(view, (buffer, start..start + len));
        Ok(Host(view))
    }
    pub(super) fn data_access(&mut self, i: u32, op: &str, args: &[Js]) -> Result<Js> {
        if self.node(i).tag != "#dataview" {
            return Err("TypeError: invalid DataView receiver".into());
        }
        let write = op.starts_with("set");
        let kind = &op[3..];
        let width = match kind {
            "Int8" | "Uint8" => 1,
            "Uint16" | "Int16" => 2,
            "Float64" => 8,
            _ => 4,
        };
        let raw = args.first().map_or(Ok(0.), Js::number)?.trunc();
        if raw < 0. || raw > u32::MAX as f64 {
            return Err("RangeError: invalid offset".into());
        }
        let little = args.get(if write { 2 } else { 1 }).is_some_and(Js::truth);
        let chunk = self
            .bytes_mut(i)
            .and_then(|b| b.get_mut(raw as usize..))
            .and_then(|b| b.get_mut(..width))
            .ok_or("RangeError: view offset")?;
        if write {
            let value = args.get(1).map_or(Ok(f64::NAN), Js::number)?;
            let bits = match kind {
                "Float64" => value.to_bits(),
                "Float32" => (value as f32).to_bits() as u64,
                _ => value.trunc().rem_euclid(4294967296.) as u32 as u64,
            };
            for (p, byte) in chunk.iter_mut().enumerate() {
                let digit = if little { p } else { width - 1 - p };
                *byte = (bits >> (8 * digit)) as u8;
            }
            return Ok(Undefined);
        }
        let mut bits = 0u64;
        for (p, byte) in chunk.iter().enumerate() {
            let digit = if little { p } else { width - 1 - p };
            bits |= (*byte as u64) << (8 * digit)
        }
        Ok(Number(match kind {
            "Int8" => bits as i8 as f64,
            "Int16" => bits as i16 as f64,
            "Int32" => bits as i32 as f64,
            "Float64" => f64::from_bits(bits),
            "Float32" => f32::from_bits(bits as u32) as f64,
            _ => bits as f64,
        }))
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
            ("#dataview", key) => match key {
                "getInt8" => Builtin("web:dataView.getInt8"),
                "getUint8" => Builtin("web:dataView.getUint8"),
                "getInt16" => Builtin("web:dataView.getInt16"),
                "getUint16" => Builtin("web:dataView.getUint16"),
                "getInt32" => Builtin("web:dataView.getInt32"),
                "getUint32" => Builtin("web:dataView.getUint32"),
                "getFloat32" => Builtin("web:dataView.getFloat32"),
                "getFloat64" => Builtin("web:dataView.getFloat64"),
                "setInt8" => Builtin("web:dataView.setInt8"),
                "setUint8" => Builtin("web:dataView.setUint8"),
                "setInt16" => Builtin("web:dataView.setInt16"),
                "setUint16" => Builtin("web:dataView.setUint16"),
                "setInt32" => Builtin("web:dataView.setInt32"),
                "setUint32" => Builtin("web:dataView.setUint32"),
                "setFloat32" => Builtin("web:dataView.setFloat32"),
                "setFloat64" => Builtin("web:dataView.setFloat64"),
                _ => return None,
            },
            ("#arraybuffer", "slice") => Builtin("web:bufferSlice"),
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

    fn deliver_read(&mut self, promise: u32, chunk: Option<Js>) -> Result<()> {
        let record = self.create("#readResult", "")?;
        self.node_mut(record).values.extend([
            ("done".into(), Bool(chunk.is_none())),
            ("value".into(), chunk.unwrap_or(Undefined)),
        ]);
        self.resolve(promise, Ok(Host(record)))
    }

    fn convert_stream(
        &mut self,
        decoder: u32,
        mut chunks: VecDeque<Js>,
        closed: bool,
    ) -> Result<VecDeque<Js>> {
        let encode = self.node(decoder).tag == "#encoderStream";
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
        if !encode && closed {
            let last = self.decode(decoder, &[], false)?;
            if last != Text(String::new()) {
                output.push_back(last)
            }
        }

        Ok(output)
    }

    // A transform may receive an empty prefix of a multibyte character.
    // Keep outstanding reads pending until data or completion reaches them.
    fn push_stream(
        &mut self,
        mut stream: u32,
        mut chunks: VecDeque<Js>,
        closed: bool,
    ) -> Result<()> {
        while let Some(&(transform, next)) = self.stream_pipes.get(&stream) {
            chunks = self.convert_stream(transform, chunks, closed)?;
            if closed {
                self.node_mut(stream)
                    .values
                    .insert("closed".into(), Bool(true));
                self.stream_pipes.remove(&stream);
            }
            stream = next;
        }
        let queue = self.streams.get_mut(&stream).ok_or("stream used")?;
        if queue.len() + chunks.len() > 1024 {
            return Err("stream queue limit".into());
        }
        queue.append(&mut chunks);
        if closed {
            self.node_mut(stream)
                .values
                .insert("closed".into(), Bool(true));
        }
        while !self.streams[&stream].is_empty() || closed {
            let Some(request) = self
                .stream_waiters
                .get_mut(&stream)
                .and_then(|q| q.pop_front())
            else {
                break;
            };
            let value = self.streams.get_mut(&stream).unwrap().pop_front();
            self.deliver_read(request, value)?;
        }
        Ok(())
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
            "bufferSlice" => {
                let source = self.bytes(i).ok_or("invalid buffer")?;
                let start = position(args.first(), 0, source.len())?;
                let end = position(args.get(1), source.len(), source.len())?.max(start);
                let data = source[start..end].to_vec();
                let id = self.create("#arraybuffer", "")?;
                self.store_bytes(id, data)?;
                self.node_mut(id)
                    .values
                    .insert("byteLength".into(), Number((end - start) as f64));
                Host(id)
            }
            "subarray" | "byteSlice" => {
                let (buffer, range) = self.views.get(&i).ok_or("invalid byte view")?.clone();
                let kind = self.node(i).data.clone();
                let width = Self::element_size(&kind);
                let count = range.len() / width;
                let start = position(args.first(), 0, count)? * width;
                let end = position(args.get(1), count, count)?
                    .saturating_mul(width)
                    .max(start);
                if name == "byteSlice" {
                    let data = self.bytes(i).ok_or("invalid view")?[start..end].to_vec();
                    let copy = self.create("#arraybuffer", "")?;
                    self.store_bytes(copy, data)?;
                    self.node_mut(copy)
                        .values
                        .insert("byteLength".into(), Number((end - start) as f64));
                    self.typed_view(copy, 0, end - start, &kind)?
                } else {
                    self.typed_view(buffer, range.start + start, end - start, &kind)?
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
                let end = name == "streamClose";
                let chunks = if end {
                    VecDeque::new()
                } else {
                    VecDeque::from([first])
                };
                self.push_stream(parent, chunks, end)?;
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
                let closed = self.node(i).tag == "#body"
                    || self.node(i).values.get("closed") == Some(&Bool(true));
                if self.node(decoder).values.get("inUse") == Some(&Bool(true)) {
                    return Err("transform already used".into());
                }
                self.node_mut(decoder)
                    .values
                    .insert("inUse".into(), Bool(true));
                let chunks = if self.node(i).tag == "#body" {
                    let owner = self.node(i).parent;
                    let data = self.buffers.remove(&owner).ok_or("body consumed")?;
                    self.node_mut(owner)
                        .values
                        .insert("bodyUsed".into(), Bool(true));
                    VecDeque::from([self.byte_view(data)?])
                } else {
                    self.streams.remove(&i).ok_or("stream used")?
                };
                self.node_mut(i).values.insert("locked".into(), Bool(true));
                let stream = self.create("#readable", "")?;
                self.streams.insert(stream, VecDeque::new());
                if !closed {
                    self.stream_pipes.insert(i, (decoder, stream));
                }
                let output = self.convert_stream(decoder, chunks, closed)?;
                self.push_stream(stream, output, closed)?;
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
                let promise = self.create("#promise", "")?;
                if chunk.is_some() || self.node(stream).values.get("closed") == Some(&Bool(true)) {
                    self.deliver_read(promise, chunk)?;
                } else {
                    let waiting = self.stream_waiters.entry(stream).or_default();
                    if waiting.len() >= 1024 {
                        return Err("stream read limit".into());
                    }
                    waiting.push_back(promise)
                }
                Host(promise)
            }
            _ => return Err("invalid binary operation".into()),
        })
    }
}
