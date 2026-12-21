use super::{c_char, CString, Flow, Ptr};
use std::collections::HashMap;
extern "C" {
    fn page_title(ui: Ptr, value: *const c_char);
    fn trace_line(ui: Ptr, value: *const c_char);
}
fn log(ui: Ptr, s: &str) {
    let value = CString::new(s).unwrap();
    unsafe { trace_line(ui, value.as_ptr()) }
}
fn decode(s: &str) -> String {
    let mut out = String::new();
    for (i, p) in s.split('&').enumerate() {
        if i == 0 {
            out.push_str(p);
            continue;
        }
        if let Some((name, rest)) = p.split_once(';').filter(|(k, _)| k.len() <= 12) {
            let ch = match name {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "copy" => Some('©'),
                _ => name
                    .strip_prefix('#')
                    .and_then(|n| {
                        if let Some(h) = n.strip_prefix(['x', 'X']) {
                            u32::from_str_radix(h, 16).ok()
                        } else {
                            n.parse().ok()
                        }
                    })
                    .and_then(char::from_u32)
                    .filter(|c| *c != '\0'),
            };
            if let Some(c) = ch {
                out.push(c);
                out.push_str(rest);
                continue;
            }
        }
        out.push('&');
        out.push_str(p);
    }
    out
}
#[derive(Default, Debug)]
struct Tag {
    name: String,
    id: String,
    class: String,
    style: String,
    url: String,
    hidden: bool,
}
fn tag(raw: &str) -> Tag {
    let mut words = raw
        .trim_start()
        .splitn(2, |c: char| c.is_ascii_whitespace() || c == '/');
    let mut t = Tag {
        name: words.next().unwrap().to_ascii_lowercase(),
        ..Tag::default()
    };
    let mut s = words.next().unwrap_or("").trim_start();
    while !s.is_empty() {
        let n = s
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(s.len());
        if n == 0 {
            break;
        }
        let key = s[..n].to_ascii_lowercase();
        s = s[n..].trim_start();
        let mut val = "";
        if let Some(rest) = s.strip_prefix('=') {
            s = rest.trim_start();
            if let Some(q @ ('\'' | '"')) = s.chars().next() {
                s = &s[1..];
                let Some((a, b)) = s.split_once(q) else { break };
                val = a;
                s = b;
            } else {
                let end = s.find(char::is_whitespace).unwrap_or(s.len());
                val = &s[..end];
                s = &s[end..];
            }
        }
        s = s.trim_start();
        match key.as_str() {
            "hidden" => t.hidden = true,
            "id" => t.id = decode(val),
            "class" => t.class = decode(val),
            "style" => t.style = decode(val),
            "src" if t.name == "img" => t.url = decode(val),
            "href" if t.name == "a" => t.url = decode(val),
            _ => {}
        }
    }
    if t.hidden {
        t.style.push_str(";display:none")
    }
    if t.url.len() > 4096 {
        t.url.clear()
    }
    t
}
#[derive(Debug)]
enum Node<'a> {
    Start(Tag),
    End,
    Text(&'a str),
    Raw(String, &'a str),
}
fn parse(mut input: &str) -> Vec<Node<'_>> {
    let mut nodes = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    while !input.is_empty() && nodes.len() < 24000 {
        if let Some(rest) = input.strip_prefix("<!--") {
            input = rest.split_once("-->").map_or("", |(_, r)| r);
            continue;
        }
        let Some(rest) = input.strip_prefix('<') else {
            let i = input.find('<').unwrap_or(input.len());
            nodes.push(Node::Text(&input[..i]));
            input = &input[i..];
            continue;
        };
        input = rest;
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)) {
            nodes.push(Node::Text("<"));
            continue;
        }
        let mut quote = None;
        let Some(end) = rest.find(|c| {
            if quote == Some(c) {
                quote = None
            } else if quote.is_none() {
                if c == '>' {
                    return true;
                }
                if c == '"' || c == '\'' {
                    quote = Some(c)
                }
            }
            false
        }) else {
            break;
        };
        let raw = &rest[..end];
        input = &rest[end + 1..];
        if raw.starts_with(['!', '?']) {
            continue;
        }
        if let Some(close) = raw.strip_prefix('/') {
            if let Some(i) = stack
                .iter()
                .rposition(|n| n.eq_ignore_ascii_case(close.trim()))
            {
                while stack.len() > i {
                    stack.pop();
                    nodes.push(Node::End)
                }
            }
            continue;
        }
        let t = tag(raw);
        if matches!(
            t.name.as_str(),
            "script" | "style" | "title" | "svg" | "template" | "iframe"
        ) {
            let close = format!("</{}", t.name);
            let Some(i) = input
                .as_bytes()
                .windows(close.len())
                .position(|w| w.eq_ignore_ascii_case(close.as_bytes()))
            else {
                break;
            };
            if matches!(t.name.as_str(), "style" | "title" | "script") {
                nodes.push(Node::Raw(t.name, &input[..i]))
            }
            input = input[i..].split_once('>').map_or("", |(_, r)| r);
            continue;
        }
        if matches!(t.name.as_str(), "p" | "li" | "td" | "tr") && stack.last() == Some(&t.name) {
            stack.pop();
            nodes.push(Node::End)
        }
        if stack.len() >= 128 {
            break;
        }
        let void = matches!(
            t.name.as_str(),
            "br" | "img"
                | "meta"
                | "link"
                | "hr"
                | "area"
                | "base"
                | "input"
                | "embed"
                | "source"
                | "track"
                | "wbr"
                | "col"
                | "param"
        );
        if !void {
            stack.push(t.name.clone())
        }
        nodes.push(Node::Start(t));
        if void {
            nodes.push(Node::End)
        }
    }
    nodes
}
// Only accept literal strings. No eval, host bindings or arbitrary code.
fn literal(s: &str) -> Option<&str> {
    let s = s.trim();
    let q = s.chars().next()?;
    if !matches!(q, '\'' | '"') {
        return None;
    }
    s.strip_prefix(q)?
        .strip_suffix(q)
        .filter(|v| !v.contains([q, '\\', '\n']))
}
fn assignment(s: &str) -> Option<(&str, &str)> {
    let (target, value) = s.split_once('=')?;
    let id = target
        .trim()
        .strip_prefix("document.getElementById(")?
        .strip_suffix(").textContent")?;
    Some((literal(id)?, literal(value)?))
}
#[no_mangle]
unsafe extern "C" fn render(ui: Ptr, bytes: *const u8, len: usize) {
    let html = String::from_utf8_lossy(std::slice::from_raw_parts(bytes, len)).replace('\0', "�");
    let nodes = parse(&html);
    let mut flow = Flow::default();
    let mut updates = HashMap::new();
    let mut skipped = 0;
    let mut scripts = 0;
    for node in &nodes {
        if let Node::Raw(kind, s) = node {
            match kind.as_str() {
                "title" => {
                    let title = CString::new(decode(s)).unwrap();
                    page_title(ui, title.as_ptr())
                }
                "style" => flow.event(ui, 3, [s, "", "", "", ""]),
                "script" if s.len() <= 8192 && scripts < 128 => {
                    scripts += 1;
                    // Reject a whole script if it contains unsupported control flow.
                    let mut commands = Vec::new();
                    for stmt in s.split(';').map(str::trim).filter(|v| !v.is_empty()) {
                        if let Some((id, v)) = assignment(stmt) {
                            commands.push((Some(id), v))
                        } else if let Some(v) = stmt
                            .strip_prefix("console.log(")
                            .and_then(|v| v.strip_suffix(')'))
                            .and_then(literal)
                        {
                            commands.push((None, v))
                        } else {
                            commands.clear();
                            skipped += 1;
                            break;
                        }
                    }
                    for (id, v) in commands {
                        if let Some(k) = id {
                            if !k.is_empty() {
                                updates.insert(k, v);
                            }
                        } else {
                            log(ui, v)
                        }
                    }
                }
                _ => skipped += 1,
            }
        }
    }
    log(
        ui,
        &format!(
            "HTML · {} событий   CSS · {} правил   JS · пропущено {} блоков",
            nodes.len(),
            flow.rules.len(),
            skipped
        ),
    );
    let mut skip = 0;
    for node in nodes {
        match node {
            Node::Start(_) if skip > 0 => skip += 1,
            Node::Start(t) => {
                flow.event(ui, 0, [&t.name, &t.id, &t.class, &t.style, &t.url]);
                if let Some(v) = updates.remove(t.id.as_str()) {
                    flow.event(ui, 1, [v, "", "", "", ""]);
                    skip = 1;
                }
            }
            Node::End if skip > 1 => skip -= 1,
            Node::End => {
                skip = 0;
                flow.event(ui, 2, [""; 5])
            }
            Node::Text(s) if skip == 0 => flow.event(ui, 1, [&decode(s), "", "", "", ""]),
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entities() {
        assert_eq!(decode("Я &amp; &#x41; &#0;"), "Я & A &#0;")
    }
    #[test]
    fn nested() {
        let nodes = parse("<P><!--test--><a HREF='/?a=1&amp;b=2' title='>'>тест</P>");
        assert_eq!(nodes.len(), 5);
        assert!(matches!(&nodes[1],Node::Start(t) if t.url=="/?a=1&b=2"));
    }
    #[test]
    fn scripts() {
        assert_eq!(
            assignment("document.getElementById('a').textContent = 'ok'"),
            Some(("a", "ok"))
        );
        assert_eq!(
            assignment("document.getElementById('a').textContent = run()"),
            None
        )
    }
    #[test]
    fn raw() {
        assert!(matches!(
            parse("<SCRIPT>a < b</script>")[0],
            Node::Raw(_, "a < b")
        ))
    }
}
