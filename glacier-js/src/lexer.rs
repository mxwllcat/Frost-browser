use super::Result;

pub struct Lexer<'a> {
    src: &'a str,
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
        if ch == '_' || ch == '$' || ch.is_alphabetic() {
            end = s
                .find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
                .unwrap_or(s.len());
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
                "===", "!==", ">>>", "**=", "=>", "==", "!=", "&&", "||", "++", "--", "<=", ">=",
                "+=", "-=", "*=", "/=", "%=", "**", "<<", ">>",
            ] {
                if s.starts_with(op) {
                    end = op.len();
                    break;
                }
            }
        }
        self.rest = &s[end..];
        Ok(&s[..end])
    }
}

pub fn string(token: &str) -> Result<String> {
    let mut chars = token[1..token.len() - 1].chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next().ok_or("missing escape")? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0b',
            'f' => '\x0c',
            'b' => '\x08',
            '0' => '\0',
            escape @ ('u' | 'x') => {
                let mut value = 0;
                for _ in 0..if escape == 'u' { 4 } else { 2 } {
                    value = value * 16
                        + chars
                            .next()
                            .and_then(|v| v.to_digit(16))
                            .ok_or("bad escape")?;
                }
                char::from_u32(value).ok_or("unsupported surrogate")?
            }
            c if c.is_ascii_digit() => return Err("legacy escape".into()),
            c => c,
        })
    }
    Ok(out)
}
