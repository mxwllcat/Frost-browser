use super::Result;

#[derive(Clone)]
pub struct Lexer<'a> {
    pub(super) src: &'a str,
    rest: &'a str,
    size: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            rest: src,
            size: src.len(),
        }
    }
    pub fn offset(&self) -> usize {
        self.size - self.rest.len()
    }

    pub fn has_line_break(&self, start: usize, len: usize) -> bool {
        self.src[start..self.offset() - len].contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    }

    /// Scan the literal after a backtick or a substitution's closing brace.
    /// Expression parsing handles all nested delimiters.
    pub fn template_chunk(&mut self) -> Result<(Vec<u16>, bool)> {
        let mut chars = self.rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '`' | '$' if c == '`' || matches!(chars.peek(), Some((_, '{'))) => {
                    let chunk = &self.rest[..i];
                    let tail = c == '`';
                    self.rest = &self.rest[i + if tail { 1 } else { 2 }..];
                    return Ok((
                        decode_units(&chunk.replace("\r\n", "\n").replace('\r', "\n"))?,
                        tail,
                    ));
                }
                _ => {}
            }
        }
        Err("unterminated template".into())
    }
    /// The parser, rather than the previous token, selects the regexp lexical goal.
    pub fn regexp(&mut self, start: usize) -> Result<(&'a str, &'a str)> {
        let bytes = &self.src[start + 1..];
        let mut class = false;
        let mut escaped = false;
        for (i, c) in bytes.char_indices() {
            if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                break;
            }
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '[' => class = true,
                ']' => class = false,
                '/' if !class => {
                    let tail = &bytes[i + 1..];
                    let len = tail
                        .find(|c: char| !c.is_alphanumeric() && c != '$' && c != '_')
                        .unwrap_or(tail.len());
                    let flags = &tail[..len];
                    if flags.len() > 8
                        || flags
                            .char_indices()
                            .any(|(i, f)| !"dgimsuvy".contains(f) || flags[..i].contains(f))
                        || flags.contains('u') && flags.contains('v')
                    {
                        return Err("invalid regexp flags".into());
                    }
                    self.rest = &tail[len..];
                    return Ok((&bytes[..i], flags));
                }
                _ => {}
            }
        }
        Err("unterminated regexp".into())
    }
    pub fn next(&mut self) -> Result<&'a str> {
        loop {
            self.rest = self
                .rest
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if self.rest.starts_with("//") {
                self.rest = self
                    .rest
                    .split_once(['\r', '\n', '\u{2028}', '\u{2029}'])
                    .map_or("", |(_, tail)| tail);
            } else if self.rest.starts_with("/*") {
                self.rest = self.rest[2..]
                    .split_once("*/")
                    .ok_or("unterminated comment")?
                    .1;
            } else {
                break;
            }
        }
        let s = self.rest;
        let Some(ch) = s.chars().next() else {
            return Ok("");
        };
        let mut end = ch.len_utf8();
        if ch == '_' || ch == '$' || ch.is_alphabetic() || ch == '\\' && s.starts_with("\\u") {
            end = 0;
            while end < s.len() {
                let suffix = &s[end..];
                let (c, size) = if suffix.starts_with("\\u") {
                    let (size, digits) = if let Some(rest) = suffix.strip_prefix("\\u{") {
                        let close = rest.find('}').ok_or("invalid identifier escape")?;
                        (close + 4, &rest[..close])
                    } else {
                        (6, suffix.get(2..6).ok_or("invalid identifier escape")?)
                    };
                    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("invalid identifier escape".into());
                    }
                    let value = u32::from_str_radix(digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or("invalid identifier code point")?;
                    (value, size)
                } else {
                    let c = suffix.chars().next().unwrap();
                    (c, c.len_utf8())
                };
                if !(c == '_'
                    || c == '$'
                    || c.is_alphabetic()
                    || end > 0 && (c.is_alphanumeric() || matches!(c, '\u{200c}' | '\u{200d}')))
                {
                    if suffix.starts_with("\\u") {
                        return Err("invalid escaped identifier character".into());
                    }
                    break;
                }
                end += size;
            }
        } else if ch == '0'
            && matches!(
                s.as_bytes().get(1),
                Some(b'x' | b'X' | b'o' | b'O' | b'b' | b'B')
            )
        {
            let radix = match s.as_bytes()[1].to_ascii_lowercase() {
                b'x' => 16,
                b'o' => 8,
                _ => 2,
            };
            end = 2 + s[2..].chars().take_while(|c| c.is_digit(radix)).count();
            if end == 2 {
                return Err("invalid radix literal".into());
            }
        } else if ch.is_ascii_digit()
            || (ch == '.' && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        {
            let bytes = s.as_bytes();
            end = 0;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1
            }
            if bytes.get(end) == Some(&b'.') {
                end += 1;
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1
                }
            }
            if matches!(bytes.get(end), Some(b'e' | b'E')) {
                end += 1;
                if matches!(bytes.get(end), Some(b'+' | b'-')) {
                    end += 1
                }
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1
                }
            }
        } else if matches!(ch, '\'' | '"') {
            let mut chars = s[1..].char_indices();
            loop {
                let (i, c) = chars.next().ok_or("unterminated string")?;
                if c == ch {
                    end = i + 2;
                    break;
                }
                if c == '\n' || c == '\r' {
                    return Err("newline in string".into());
                }
                if c == '\\' {
                    chars.next();
                }
            }
        } else {
            for op in [
                ">>>=", "<<=", ">>=", "??=", "&&=", "||=", "?.", "??", "&=", "|=", "^=", "...",
                "===", "!==", ">>>", "**=", "=>", "==", "!=", "&&", "||", "++", "--", "<=", ">=",
                "+=", "-=", "*=", "/=", "%=", "**", "<<", ">>",
            ] {
                if s.starts_with(op)
                    && !(op == "?." && s.as_bytes().get(2).is_some_and(u8::is_ascii_digit))
                {
                    end = op.len();
                    break;
                }
            }
        }
        if s.as_bytes().get(end) == Some(&b'n') && ch.is_ascii_digit() && !s[..end].contains('.') {
            end += 1;
        }
        self.rest = &s[end..];
        Ok(&s[..end])
    }
}

pub fn string(token: &str) -> Result<String> {
    String::from_utf16(&string_units(token)?).map_err(|_| "invalid UTF-16 in key".into())
}

pub fn string_units(token: &str) -> Result<Vec<u16>> {
    decode_units(&token[1..token.len() - 1])
}

pub(super) fn identifier_text(raw: &str) -> Result<String> {
    if raw.contains('\\') {
        String::from_utf16(&decode_units(raw)?).map_err(|_| "invalid identifier".into())
    } else {
        Ok(raw.to_owned())
    }
}
fn decode_units(raw: &str) -> Result<Vec<u16>> {
    let mut chars = raw.chars().peekable();
    let mut units = Vec::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            continue;
        }
        let decoded = match chars.next().ok_or("missing escape")? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0b',
            'f' => '\x0c',
            'b' => '\x08',
            '0' => '\0',
            '\r' => {
                chars.next_if_eq(&'\n');
                continue;
            }
            '\n' | '\u{2028}' | '\u{2029}' => continue,
            esc @ ('u' | 'x') => {
                let mut n = 0;
                if esc == 'u' && chars.next_if_eq(&'{').is_some() {
                    let mut digits = 0;
                    while let Some(c) = chars.next_if(|v| *v != '}') {
                        n = n * 16 + c.to_digit(16).ok_or("invalid Unicode escape")?;
                        if n > 0x10ffff {
                            return Err("invalid Unicode code point".into());
                        }
                        digits += 1
                    }
                    if digits == 0 || chars.next() != Some('}') {
                        return Err("invalid Unicode escape".into());
                    }
                } else {
                    for _ in 0..if esc == 'u' { 4 } else { 2 } {
                        n = n * 16
                            + chars
                                .next()
                                .and_then(|v| v.to_digit(16))
                                .ok_or("invalid escape")?;
                    }
                }
                if n <= 0xffff {
                    units.push(n as u16);
                    continue;
                }
                char::from_u32(n).ok_or("invalid Unicode code point")?
            }
            c if c.is_ascii_digit() => return Err("legacy escape".into()),
            c => c,
        };
        units.extend_from_slice(decoded.encode_utf16(&mut [0; 2]));
    }
    Ok(units)
}
