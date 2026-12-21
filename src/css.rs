use scraper::{Html, Selector};
use serde_json::Value;
use std::fmt::Write;
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_:".contains(&c))
}
pub fn apply(tree: &mut Value, css: &str, dark: bool, viewport: u32) {
    let Some(rows) = tree.as_array_mut() else {
        return;
    };
    // Rebuild a selector tree after JS mutations. Only structural attributes are used.
    let mut html = String::new();
    let mut open = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let parent = row[0].as_u64().unwrap_or_default() as usize;
        while open.last().is_some_and(|&(id, _)| id != parent) {
            let (_, name) = open.pop().unwrap();
            write!(html, "</{name}>").unwrap()
        }
        let tag = row[1].as_str().unwrap_or("");
        if !valid(tag) {
            continue;
        }
        write!(html, "<{tag} data-idx=\"{i}\"").unwrap();
        if let Some(attrs) = row[2].as_object() {
            for (k, v) in attrs {
                if valid(k) {
                    write!(html, " {k}=\"{}\"", escape(v.as_str().unwrap_or(""))).unwrap()
                }
            }
        }
        html.push('>');
        if !matches!(
            tag,
            "br" | "img" | "hr" | "input" | "meta" | "link" | "source"
        ) {
            open.push((i + 1, tag))
        }
    }
    let doc = Html::parse_document(&html);
    let mut rest = css;
    let mut clean = String::new();
    while let Some((a, b)) = rest.split_once("/*") {
        clean.push_str(a);
        rest = b.split_once("*/").map_or("", |(_, x)| x)
    }
    clean.push_str(rest);
    let css = &clean;
    let mut rules = vec![];
    let mut blocks = vec![];
    collect(css, dark, viewport, 0, &mut blocks);
    let mut roots = String::new();
    for (selector, body) in blocks {
        let style = declarations(body);
        if style.is_empty() {
            continue;
        }
        for k in split(selector, true).into_iter().take(32) {
            let k = k.trim();
            if k.len() > 256 || rules.len() >= 2048 {
                continue;
            }
            if matches!(k, ":root" | "html") {
                roots.push_str(&style);
            }
            if let Ok(sel) = Selector::parse(k) {
                let rank = (
                    k.matches('#').count(),
                    k.matches(['.', ':', '[']).count(),
                    k.split_whitespace()
                        .filter(|s| s.starts_with(char::is_alphabetic))
                        .count(),
                );
                rules.push((rank, sel, style.clone()))
            }
        }
    }
    rules.sort_by_key(|r| r.0);
    let mut styles = vec![String::new(); rows.len()];
    let mut budget = 8 * 1024 * 1024usize;
    for (_, sel, style) in rules {
        for e in doc.select(&sel) {
            if let Some(s) = e
                .attr("data-idx")
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|i| styles.get_mut(i))
            {
                if s.len() + style.len() < 8192 && style.len() <= budget {
                    budget -= style.len();
                    s.push_str(&style)
                }
            }
        }
    }
    let rem = roots
        .split(';')
        .rev()
        .find_map(|s| {
            let v = s.strip_prefix("font-size:")?;
            v.strip_suffix('%')
                .and_then(|n| n.parse::<f32>().ok())
                .map(|n| 16. * n / 100.)
                .or_else(|| crate::layout::px(v, 16.))
        })
        .unwrap_or(16.)
        .clamp(8., 32.);
    let mut vars = vec![std::rc::Rc::new(std::collections::BTreeMap::new())];
    update_vars(&mut vars[0], &roots);
    for (r, mut style) in rows.iter_mut().zip(styles) {
        let parent = r[0].as_u64().unwrap_or(0) as usize;
        let mut env = vars.get(parent).unwrap_or(&vars[0]).clone();
        if r[1] != "#text" && r[2].is_object() {
            style.push_str(&declarations(r[2]["style"].as_str().unwrap_or("")));
            update_vars(&mut env, &style);
            let mut out = String::new();
            for priority in [false, true] {
                for d in style.split(';') {
                    let Some((k, v)) = d.split_once(':') else {
                        continue;
                    };
                    if k.starts_with("--") || v.ends_with("!important") != priority {
                        continue;
                    }
                    if let Some(val) = expand(v.trim_end_matches("!important").trim(), &env) {
                        if val.len() <= 256 {
                            if val.contains("rem") {
                                let converted = val
                                    .split_whitespace()
                                    .map(|s| {
                                        match s
                                            .strip_suffix("rem")
                                            .and_then(|n| n.parse::<f32>().ok())
                                        {
                                            Some(n) => format!("{}px", n * rem),
                                            None => s.to_owned(),
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                write!(out, "{k}:{converted};").unwrap()
                            } else {
                                write!(out, "{k}:{val};").unwrap()
                            }
                        }
                    }
                }
            }
            r[2]["style"] = Value::String(out);
        }
        vars.push(env)
    }
}
use cssparser::{Parser, ParserInput, Token};
type Vars = std::collections::BTreeMap<String, String>;
fn update_vars(env: &mut std::rc::Rc<Vars>, style: &str) {
    for d in style.split(';') {
        if let Some((k, v)) = d.split_once(':') {
            if k.starts_with("--") && env.len() < 1024 {
                std::rc::Rc::make_mut(env).insert(k.into(), v.into());
            }
        }
    }
}
fn expand(value: &str, env: &Vars) -> Option<String> {
    let mut out = value.to_owned();
    for _ in 0..12 {
        let Some(i) = out.rfind("var(") else {
            return Some(out);
        };
        let end = i + 4 + out[i + 4..].find(')')?;
        let expr = &out[i + 4..end];
        let (key, fallback) = expr
            .split_once(',')
            .map_or((expr, None), |(k, v)| (k, Some(v.trim())));
        let repl = env
            .get(key.trim())
            .map(String::as_str)
            .or(fallback)?
            .to_owned();
        out.replace_range(i..=end, &repl);
        if out.len() > 1024 {
            return None;
        }
    }
    None
}
// CSS tokens skip quoted strings and balanced blocks, including commas inside :is() and var().
fn split(input: &str, comma: bool) -> Vec<&str> {
    let mut src = ParserInput::new(input);
    let mut p = Parser::new(&mut src);
    let mut start = 0;
    let mut result = vec![];
    loop {
        match p.next_including_whitespace_and_comments() {
            Err(_) => break,
            Ok(Token::Comma) if comma => {}
            Ok(Token::Semicolon) if !comma => {}
            _ => continue,
        }
        result.push(&input[start..p.position().byte_index() - 1]);
        start = p.position().byte_index();
    }
    result.push(&input[start..]);
    result
}
fn declarations(input: &str) -> String {
    let mut out = String::new();
    for d in split(input, false) {
        let Some((k, v)) = d.split_once(':') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k.len() > 96 || v.len() > 512 || v.contains(';') {
            continue;
        }
        if k.starts_with("--")
            || matches!(
                k,
                "font-size"
                    | "font-weight"
                    | "font-style"
                    | "color"
                    | "fill"
                    | "stroke"
                    | "display"
                    | "text-align"
                    | "text-decoration"
                    | "background-color"
                    | "background"
                    | "border-radius"
                    | "padding"
                    | "align-self"
                    | "white-space"
                    | "align-items"
                    | "place-items"
                    | "justify-content"
                    | "justify-items"
                    | "flex-direction"
                    | "margin"
                    | "margin-inline"
                    | "margin-left"
                    | "margin-right"
                    | "width"
                    | "max-width"
                    | "place-content"
                    | "grid-template-columns"
                    | "grid-template-rows"
                    | "grid-template-areas"
                    | "grid-area"
                    | "height"
                    | "min-width"
                    | "min-height"
                    | "max-height"
                    | "gap"
                    | "row-gap"
                    | "column-gap"
                    | "flex-wrap"
                    | "flex"
                    | "flex-grow"
                    | "flex-shrink"
                    | "flex-basis"
                    | "overflow-y"
                    | "overflow"
                    | "margin-top"
                    | "margin-bottom"
                    | "padding-top"
                    | "padding-left"
                    | "padding-right"
                    | "padding-bottom"
                    | "text-transform"
                    | "line-height"
                    | "position"
                    | "opacity"
            )
        {
            write!(out, "{k}:{v};").unwrap()
        }
    }
    out
}
fn media(q: &str, dark: bool, width: u32) -> bool {
    q.split(',').any(|query| {
        let q = query
            .to_ascii_lowercase()
            .split_whitespace()
            .collect::<String>();
        q.split("and").all(|x| match x {
            "all" | "screen" | "onlyscreen" | "alland" => true,
            "(prefers-color-scheme:dark)" => dark,
            "(prefers-color-scheme:light)" => !dark,
            _ => {
                let Some((key, val)) = x.trim_matches(['(', ')']).split_once(':') else {
                    return false;
                };
                let Some(n) = crate::layout::px(val, 16.).map(|x| x as u32) else {
                    return false;
                };
                match key {
                    "max-width" => width <= n,
                    "min-width" => width >= n,
                    _ => false,
                }
            }
        })
    })
}
fn collect<'a>(
    css: &'a str,
    dark: bool,
    width: u32,
    depth: usize,
    out: &mut Vec<(&'a str, &'a str)>,
) {
    if depth > 8 {
        return;
    }
    let mut src = ParserInput::new(css);
    let mut p = Parser::new(&mut src);
    let mut start = 0;
    while out.len() < 4096 {
        match p.next_including_whitespace_and_comments() {
            Err(_) => break,
            Ok(Token::Semicolon) => start = p.position().byte_index(),
            Ok(Token::CurlyBracketBlock) => {
                let key = css[start..p.position().byte_index() - 1].trim();
                let body = p
                    .parse_nested_block::<_, _, ()>(|inner| {
                        let begin = inner.position();
                        while inner.next_including_whitespace_and_comments().is_ok() {}
                        Ok(inner.slice_from(begin))
                    })
                    .unwrap_or("");
                if let Some(q) = key.strip_prefix("@media") {
                    if media(q, dark, width) {
                        collect(body, dark, width, depth + 1, out)
                    }
                } else if key.starts_with("@layer") {
                    collect(body, dark, width, depth + 1, out)
                } else if !key.starts_with('@') {
                    out.push((key, body))
                }
                start = p.position().byte_index();
            }
            _ => {}
        }
    }
}
#[test]
fn cascade() {
    let mut rows = serde_json::json!([[0,"body",{},""],[1,"p",{"class":"note","id":"msg"},""]]);
    apply(
        &mut rows,
        "#msg{color:red} body > .note {color:blue}",
        false,
        1060,
    );
    assert_eq!(rows[1][2]["style"], "color:blue;color:red;");
}

#[test]
fn scoped_vars_priority_and_media() {
    let mut rows = serde_json::json!([[0,"body",{},""],[1,"main",{"style":"color:purple"},""]]);
    apply(
        &mut rows,
        r#"
    body {--primary:var(--fallback, green)}
    main {color:var(--primary) !important}
    @media screen and (min-width:800px) {main{max-width:480px;margin:0 auto}}
    @media (max-width:500px) {main{display:none}}
    "#,
        false,
        1024,
    );
    let css = rows[1][2]["style"].as_str().unwrap();
    assert!(css.ends_with("color:green;"));
    assert!(css.contains("max-width:480px;margin:0 auto;"));
    assert!(!css.contains("display:none"));
}
