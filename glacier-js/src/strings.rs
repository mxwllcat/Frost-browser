//! ECMAScript replacement uses dollar substitutions and UTF-16 offsets.
use super::*;

const TEXT_LIMIT: usize = 8 * 1024 * 1024;

fn append(out: &mut String, chunk: &str) -> Result<()> {
    if out.len().saturating_add(chunk.len()) > TEXT_LIMIT {
        return Err("string size limit".into());
    }
    out.push_str(chunk);
    Ok(())
}

fn substitute(
    out: &mut String,
    template: &str,
    source: &str,
    range: std::ops::Range<usize>,
    found: Option<&regress::Match>,
) -> Result<()> {
    let mut rest = template;
    while let Some((prefix, tail)) = rest.split_once('$') {
        append(out, prefix)?;
        rest = tail;
        let Some(token) = tail.as_bytes().first() else {
            append(out, "$")?;
            break;
        };
        let mut used = 1;
        let replacement = match token {
            b'$' => "$",
            b'&' => &source[range.clone()],
            b'`' => &source[..range.start],
            b'\'' => &source[range.end..],
            b'<' if found.is_some_and(|m| m.named_groups().next().is_some())
                && tail.contains('>') =>
            {
                let (name, _) = tail[1..].split_once('>').unwrap();
                used = name.len() + 2;
                found
                    .and_then(|m| m.named_group(name))
                    .map_or("", |r| &source[r])
            }
            b'0'..=b'9' if found.is_some() => {
                let m = found.unwrap();
                let mut n = (token - b'0') as usize;
                if let Some(digit @ b'0'..=b'9') = tail.as_bytes().get(1) {
                    let pair = n * 10 + (digit - b'0') as usize;
                    if pair != 0 && pair < m.captures.len() + 1 {
                        n = pair;
                        used = 2
                    }
                }
                if n == 0 || n >= m.captures.len() + 1 {
                    used = 0;
                    "$"
                } else {
                    m.group(n).map_or("", |r| &source[r])
                }
            }
            _ => {
                used = 0;
                "$"
            }
        };
        append(out, replacement)?;
        rest = &tail[used..];
    }
    append(out, rest)
}

impl<'a, H: Host> Vm<'a, H> {
    pub(super) fn string_lookup(
        &mut self,
        source: &str,
        op: &str,
        args: Vec<Value>,
    ) -> Result<Value> {
        let pattern = args.first().cloned().unwrap_or(Undefined);
        if matches!(op, "includes" | "startsWith" | "endsWith")
            && matches!(pattern,Object(i) if self.regexes.contains_key(&i))
        {
            return self.raise("TypeError", "expected a string search value");
        }
        let needle = self.as_string(pattern)?;
        // Fast path for unbounded searches avoids two UTF-16 buffers.
        let offset = args.get(1).cloned().unwrap_or(Undefined);
        if offset == Undefined {
            let found = match op {
                "includes" => return Ok(Bool(source.contains(&needle))),
                "startsWith" => return Ok(Bool(source.starts_with(&needle))),
                "endsWith" => return Ok(Bool(source.ends_with(&needle))),
                "lastIndexOf" => source.rfind(&needle),
                _ => source.find(&needle),
            };
            return Ok(Number(
                found.map_or(-1., |pos| source[..pos].encode_utf16().count() as f64),
            ));
        }
        let units: Vec<_> = source.encode_utf16().collect();
        let needle: Vec<_> = needle.encode_utf16().collect();
        let raw = self.primitive(offset)?.number()?;
        let pos = if op == "lastIndexOf" && raw.is_nan() {
            units.len()
        } else {
            (raw as usize).min(units.len())
        };
        Ok(match op {
            "startsWith" => Bool(units[pos..].starts_with(&needle)),
            "endsWith" => Bool(units[..pos].ends_with(&needle)),
            "includes" if needle.is_empty() => Bool(true),
            _ if needle.is_empty() => Number(pos as f64),
            "lastIndexOf" => {
                let bound = units.len().min(pos + needle.len());
                Number(
                    units[..bound]
                        .windows(needle.len())
                        .rposition(|w| w == needle)
                        .map_or(-1., |i| i as f64),
                )
            }
            _ => {
                let found = units[pos..].windows(needle.len()).position(|w| w == needle);
                if op == "includes" {
                    Bool(found.is_some())
                } else {
                    Number(found.map_or(-1., |i| (pos + i) as f64))
                }
            }
        })
    }

    pub(super) fn string_replace(
        &mut self,
        source: &str,
        args: Vec<Value>,
        all: bool,
    ) -> Result<Value> {
        let search = args.first().cloned().unwrap_or(Undefined);
        let replacer = args.get(1).cloned().unwrap_or(Undefined);
        let mut copy_budget = 32 * 1024 * 1024usize;
        let mut last = 0;
        let mut index = 0;
        let mut out = String::new();
        let mut sticky = false;
        let pattern = if let Object(id) = search {
            self.regexes.get(&id).cloned().map(|re| (id, re))
        } else {
            None
        };
        let literal = if pattern.is_none() {
            Some(self.as_string(search)?)
        } else {
            None
        };
        let many = if let Some((id, _)) = pattern.as_ref() {
            let global = self.property(*id, "global").truth();
            if !global && all {
                return self.raise("TypeError", "replaceAll requires a global regexp");
            }
            if global {
                self.objects[*id]
                    .fields
                    .insert("lastIndex".into(), Number(0.));
            }
            sticky = self.property(*id, "sticky").truth();
            global
        } else {
            all
        };
        let template = if self.callable(&replacer) {
            None
        } else {
            Some(self.as_string(replacer.clone())?)
        };
        let mut emit = |vm: &mut Self,
                        range: std::ops::Range<usize>,
                        m: Option<&regress::Match>|
         -> Result<()> {
            vm.fuel = vm.fuel.checked_sub(1).ok_or("replacement limit")?;
            append(&mut out, &source[last..range.start])?;
            if let Some(s) = &template {
                substitute(&mut out, s, source, range.clone(), m)?
            } else {
                copy_budget = copy_budget
                    .checked_sub(source.len())
                    .ok_or("replacement argument limit")?;
                let mut params = vec![Text(source[range.clone()].to_owned())];
                if let Some(m) = m {
                    for capture in m.groups().skip(1) {
                        params.push(capture.map_or(Undefined, |r| Text(source[r].into())))
                    }
                }
                index += source[last..range.start].encode_utf16().count();
                params.push(Number(index as f64));
                params.push(Text(source.to_string()));
                if let Some(m) = m {
                    let mut data = ObjectData::default();
                    for (name, span) in m.named_groups() {
                        data.fields.insert(
                            name.into(),
                            span.map_or(Undefined, |r| Text(source[r].into())),
                        );
                    }
                    if !data.fields.is_empty() {
                        params.push(vm.object(data))
                    }
                }
                let replacement = vm.call(replacer.clone(), params, Undefined)?;
                append(&mut out, &vm.as_string(replacement)?)?;
                index += source[range.clone()].encode_utf16().count()
            }
            last = range.end;
            Ok(())
        };
        if let Some((id, re)) = pattern {
            let begin = if sticky && !many {
                self.property(id, "lastIndex").number()? as usize
            } else {
                0
            };
            let mut cursor = 0;
            let mut offset = 0;
            for c in source.chars() {
                if offset >= begin {
                    break;
                }
                offset += c.len_utf16();
                cursor += c.len_utf8()
            }
            if sticky {
                self.objects[id]
                    .fields
                    .insert("lastIndex".into(), Number(0.));
            }
            if offset == begin {
                for m in re.find_from(source, cursor) {
                    if sticky && m.start() != cursor {
                        break;
                    }
                    cursor = m.end();
                    if sticky && !many {
                        self.objects[id].fields.insert(
                            "lastIndex".into(),
                            Number(source[..cursor].encode_utf16().count() as f64),
                        );
                    }
                    emit(self, m.range(), Some(&m))?;
                    if !many {
                        break;
                    }
                }
            }
        } else if let Some(needle) = literal {
            for (at, m) in source.match_indices(&needle) {
                emit(self, at..at + m.len(), None)?;
                if !many {
                    break;
                }
            }
        }
        append(&mut out, &source[last..])?;
        Ok(Text(out))
    }
}
