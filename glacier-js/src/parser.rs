use super::{
    lexer::{string, Lexer},
    Result,
};
pub(crate) type Id = usize;

pub(crate) enum Node<'a> {
    Number(f64),
    Text(String),
    Units(Vec<u16>),
    Template(Vec<Id>),
    Bool(bool),
    Null,
    Name(&'a str),
    Array(Vec<Id>),
    Object(Vec<(String, Id)>),
    Member(Id, Id),
    Construct(Id, Vec<Id>),
    Arrow(Vec<&'a str>, Id),
    Function(Vec<&'a str>, Option<&'a str>, Id, std::ops::Range<usize>),
    Async(Id),
    Getter(Id),
    AsyncGenerator(Id),
    Yield(Id),
    Iterate(&'a str, &'a str, Id, Id, bool),
    Await(Id),
    Spread(Id),
    Unpack(Vec<(&'a str, &'a str)>, Id),
    Call(Id, Vec<Id>),
    Unary(&'a str, Id),
    Binary(&'a str, Id, Id),
    Conditional(Id, Id, Id),
    Assign(&'a str, Id, Id),
    Update(Id, f64, bool),
    Block(Vec<Id>),
    Declare(&'a str, Vec<(&'a str, Option<Id>)>),
    If(Id, Id, Option<Id>),
    Loop(Option<Id>, Option<Id>, Option<Id>, Id),
    Return(Option<Id>),
    Throw(Id),
    Try(Id, Option<(&'a str, Id)>, Option<Id>),
    Empty,
}

pub struct Import<'a> {
    pub specifier: String,
    pub(crate) names: Vec<(&'a str, &'a str)>,
}

pub struct Program<'a> {
    pub imports: Vec<Import<'a>>,
    pub(crate) exports: Vec<(&'a str, &'a str)>,
    pub(crate) nodes: Vec<Node<'a>>,
    pub(crate) root: Id,
    pub(crate) top_level_await: bool,
    pub(crate) source: &'a str,
}

struct Parser<'a> {
    imports: Vec<Import<'a>>,
    exports: Vec<(&'a str, &'a str)>,
    module: bool,
    lexer: Lexer<'a>,
    token: &'a str,
    nodes: Vec<Node<'a>>,
    depth: usize,
    functions: usize,
    top_level_await: bool,
    asynchronous: bool,
    generator: bool,
    newline: bool,
    last_end: usize,
    max_nodes: usize,
}

fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c == '$' || c.is_alphabetic())
}

pub fn parse(src: &str) -> Result<Program<'_>> {
    parse_limited(src, usize::MAX)
}
pub fn parse_limited(src: &str, max_nodes: usize) -> Result<Program<'_>> {
    parse_source(src, max_nodes, false)
}
pub fn parse_module(src: &str, max_nodes: usize) -> Result<Program<'_>> {
    parse_source(src, max_nodes, true)
}
fn parse_source(src: &str, max_nodes: usize, module: bool) -> Result<Program<'_>> {
    let mut p = Parser {
        module,
        imports: vec![],
        exports: vec![],
        lexer: Lexer::new(src),
        token: "",
        nodes: Vec::new(),
        depth: 0,
        functions: 0,
        top_level_await: false,
        asynchronous: module,
        generator: false,
        newline: false,
        last_end: 0,
        max_nodes,
    };
    p.advance()?;
    let root = p
        .list("", true)
        .map_err(|msg| format!("{msg} at byte {}", p.lexer.offset() - p.token.len()))?;
    Ok(Program {
        imports: p.imports,
        top_level_await: p.top_level_await,
        exports: p.exports,
        source: src,
        nodes: p.nodes,
        root,
    })
}

impl<'a> Parser<'a> {
    fn add(&mut self, node: Node<'a>) -> Id {
        let id = self.nodes.len();
        self.nodes.push(node);
        id
    }
    fn advance(&mut self) -> Result<&'a str> {
        if self.nodes.len() >= self.max_nodes {
            return Err("syntax tree limit".into());
        }
        let prev = self.token;
        let end = self.lexer.offset();
        self.last_end = end;
        self.token = self.lexer.next()?;
        self.newline = self.lexer.has_line_break(end, self.token.len());
        Ok(prev)
    }
    fn take(&mut self, s: &str) -> Result<bool> {
        if self.token != s {
            return Ok(false);
        }
        self.advance()?;
        Ok(true)
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        if self.take(s)? {
            Ok(())
        } else {
            Err(format!("expected {s:?}, got {:?}", self.token))
        }
    }
    fn name(&mut self) -> Result<&'a str> {
        if !identifier(self.token) {
            return Err("expected identifier".into());
        }
        self.advance()
    }
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= 64 {
            return Err("parser depth limit".into());
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }
    fn list(&mut self, end: &str, directives: bool) -> Result<Id> {
        let mut items = vec![];
        while self.token != end {
            if self.module && end.is_empty() && matches!(self.token, "import" | "export") {
                items.push(self.module_item()?)
            } else {
                items.push(self.statement()?);
            }
        }
        if directives {
            for &id in &items {
                match &self.nodes[id] {
                    Node::Text(s) if s == "use strict" => {
                        return Err("strict mode unsupported".into())
                    }
                    Node::Text(_) => continue,
                    _ => break,
                }
            }
        }
        self.expect(end)?;
        Ok(self.add(Node::Block(items)))
    }
    fn parens(&mut self) -> Result<Id> {
        self.expect("(")?;
        let value = self.expr(1)?;
        self.expect(")")?;
        Ok(value)
    }
    fn module_item(&mut self) -> Result<Id> {
        let kind = self.advance()?;
        if kind == "export" && self.token != "{" {
            if !matches!(self.token, "function" | "const" | "let" | "var") {
                return Err("unsupported export".into());
            }
            let declaration = self.statement()?;
            let Node::Declare(_, vars) = &self.nodes[declaration] else {
                return Err("expected declaration".into());
            };
            self.exports
                .extend(vars.iter().map(|(name, _)| (*name, *name)));
            return Ok(declaration);
        }
        let mut names = vec![];
        if self.take("{")? {
            while self.token != "}" {
                let name = self.name()?;
                let rename = if self.take("as")? { self.name()? } else { name };
                names.push((name, rename));
                if !self.take(",")? {
                    break;
                }
            }
            self.expect("}")?;
            if kind == "import" {
                self.expect("from")?
            }
        } else if kind == "export" {
            return Err("missing export list".into());
        }
        if kind == "import" {
            if !self.token.starts_with(['\'', '"']) {
                return Err("expected module specifier".into());
            }
            let specifier = string(self.advance()?)?;
            self.imports.push(Import { specifier, names });
        } else {
            self.exports.extend(names);
        }
        if !self.take(";")? && !self.newline && !self.token.is_empty() {
            return Err("missing semicolon".into());
        }
        Ok(self.add(Node::Empty))
    }
    fn statement(&mut self) -> Result<Id> {
        self.nested(|p| p.statement_inner())
    }
    fn statement_inner(&mut self) -> Result<Id> {
        let start = self.lexer.offset() - self.token.len();
        let async_decl = self.token == "async" && self.peek_function()?;
        if async_decl {
            self.advance()?;
        }
        let kind = self.token;
        let node = match kind {
            ";" => {
                self.advance()?;
                Node::Empty
            }
            "{" => {
                self.advance()?;
                return self.list("}", false);
            }
            "if" => {
                self.advance()?;
                let condition = self.parens()?;
                let yes = self.statement()?;
                let no = if self.take("else")? {
                    Some(self.statement()?)
                } else {
                    None
                };
                Node::If(condition, yes, no)
            }
            "try" => {
                self.advance()?;
                self.expect("{")?;
                let body = self.list("}", false)?;
                let handler = if self.take("catch")? {
                    self.expect("(")?;
                    let name = self.name()?;
                    self.expect(")")?;
                    self.expect("{")?;
                    Some((name, self.list("}", false)?))
                } else {
                    None
                };
                let cleanup = if self.take("finally")? {
                    self.expect("{")?;
                    Some(self.list("}", false)?)
                } else {
                    None
                };
                if handler.is_none() && cleanup.is_none() {
                    return Err("missing catch or finally".into());
                }
                Node::Try(body, handler, cleanup)
            }
            "while" => {
                self.advance()?;
                Node::Loop(None, Some(self.parens()?), None, self.statement()?)
            }
            "for" => {
                self.advance()?;
                let asynchronous = self.asynchronous && self.take("await")?;
                self.top_level_await |= asynchronous && self.functions == 0;
                self.expect("(")?;
                if matches!(self.token, "let" | "const" | "var") {
                    let mut lookahead = self.lexer.clone();
                    let name = lookahead.next()?;
                    if identifier(name) && lookahead.next()? == "of" {
                        let kind = self.advance()?;
                        let name = self.name()?;
                        self.expect("of")?;
                        let source = self.expr(1)?;
                        self.expect(")")?;
                        let body = self.statement()?;
                        return Ok(self.add(Node::Iterate(kind, name, source, body, asynchronous)));
                    }
                }
                if asynchronous {
                    return Err("expected for-await-of binding".into());
                }
                let init = if self.take(";")? {
                    None
                } else if matches!(self.token, "var" | "let" | "const") {
                    Some(self.statement()?)
                } else {
                    let value = self.expr(1)?;
                    self.expect(";")?;
                    Some(value)
                };
                let test = if self.token != ";" {
                    Some(self.expr(1)?)
                } else {
                    None
                };
                self.expect(";")?;
                let update = if self.token != ")" {
                    Some(self.expr(1)?)
                } else {
                    None
                };
                self.expect(")")?;
                Node::Loop(init, test, update, self.statement()?)
            }
            "function" => {
                self.advance()?;
                let generator = async_decl && self.take("*")?;
                let name = self.name()?;
                let func = self.function(start, async_decl, generator)?;
                Node::Declare(kind, vec![(name, Some(func))])
            }
            _ => {
                let value = match kind {
                    "var" | "let" | "const" => {
                        self.advance()?;
                        if self.take("{")? {
                            let mut keys = vec![];
                            while self.token != "}" {
                                let field = self.name()?;
                                let local = if self.take(":")? { self.name()? } else { field };
                                keys.push((field, local));
                                if !self.take(",")? {
                                    break;
                                }
                            }
                            self.expect("}")?;
                            self.expect("=")?;
                            let value = self.expr(1)?;
                            self.take(";")?;
                            return Ok(self.add(Node::Unpack(keys, value)));
                        }
                        let mut vars = vec![];
                        loop {
                            let name = self.name()?;
                            let value = if self.take("=")? {
                                Some(self.expr(1)?)
                            } else if kind == "const" {
                                return Err("missing initializer".into());
                            } else {
                                None
                            };
                            vars.push((name, value));
                            if !self.take(",")? {
                                break;
                            }
                        }
                        self.add(Node::Declare(kind, vars))
                    }
                    "return" if self.functions > 0 => {
                        self.advance()?;
                        let value = if self.newline || matches!(self.token, ";" | "}" | "") {
                            None
                        } else {
                            Some(self.expr(1)?)
                        };
                        self.add(Node::Return(value))
                    }
                    "throw" => {
                        self.advance()?;
                        if self.newline {
                            return Err("newline after throw".into());
                        }
                        let e = self.expr(1)?;
                        self.add(Node::Throw(e))
                    }
                    _ => self.expr(1)?,
                };
                if !self.take(";")? && !self.newline && !matches!(self.token, "}" | "") {
                    return Err("missing semicolon".into());
                }
                return Ok(value);
            }
        };
        Ok(self.add(node))
    }
    fn peek_function(&self) -> Result<bool> {
        let mut lexer = self.lexer.clone();
        let token = lexer.next()?;
        Ok(token == "function" && !lexer.has_line_break(self.lexer.offset(), token.len()))
    }
    fn arrow(&mut self, params: Vec<&'a str>, asynchronous: bool) -> Result<Id> {
        let previous = std::mem::replace(&mut self.asynchronous, asynchronous);
        let body = if self.take("{")? {
            self.functions += 1;
            let block = self.list("}", true)?;
            self.functions -= 1;
            block
        } else {
            self.functions += 1;
            let value = self.expr(1)?;
            self.functions -= 1;
            self.add(Node::Return(Some(value)))
        };
        self.asynchronous = previous;
        let function = self.add(Node::Arrow(params, body));
        Ok(if asynchronous {
            self.add(Node::Async(function))
        } else {
            function
        })
    }

    fn function(&mut self, start: usize, asynchronous: bool, generator: bool) -> Result<Id> {
        let saved = std::mem::replace(&mut self.generator, generator);
        let previous = std::mem::replace(&mut self.asynchronous, asynchronous);
        self.expect("(")?;
        let mut rest = None;
        let mut args = vec![];
        while self.token != ")" {
            if self.take("...")? {
                let name = self.name()?;
                if args.contains(&name) {
                    return Err("duplicate rest parameter".into());
                }
                rest = Some(name);
                break;
            }
            args.push(self.name()?);
            if !self.take(",")? {
                break;
            }
        }
        self.expect(")")?;
        self.expect("{")?;
        self.functions += 1;
        let body = self.list("}", true)?;
        self.functions -= 1;
        self.asynchronous = previous;
        let function = self.add(Node::Function(args, rest, body, start..self.last_end));
        self.generator = saved;
        Ok(if generator {
            self.add(Node::AsyncGenerator(function))
        } else if asynchronous {
            self.add(Node::Async(function))
        } else {
            function
        })
    }
    fn args(&mut self, end: &str) -> Result<Vec<Id>> {
        let mut args = vec![];
        while self.token != end {
            args.push(self.expr(1)?);
            if !self.take(",")? {
                break;
            }
        }
        self.expect(end)?;
        Ok(args)
    }
    fn expr(&mut self, min: u8) -> Result<Id> {
        self.nested(|p| p.expression(min))
    }
    fn expression(&mut self, min: u8) -> Result<Id> {
        let start = self.lexer.offset() - self.token.len();
        if self.token == "`" {
            let mut parts = vec![];
            loop {
                let (chunk, end) = self.lexer.template_chunk()?;
                if !chunk.is_empty() {
                    parts.push(self.add(Node::Units(chunk)))
                }
                self.advance()?;
                if end {
                    break;
                }
                parts.push(self.expr(0)?);
                if self.token != "}" {
                    return Err("unterminated template expression".into());
                }
            }
            let template = self.add(Node::Template(parts));
            return self.tail(template, min);
        }
        let token = self.advance()?;
        let node = match token {
            "..." => Node::Spread(self.expr(1)?),
            "yield" if self.generator => {
                if self.token == "*" {
                    return Err("delegated yield not supported".into());
                }
                let value = if self.newline || matches!(self.token, "}" | ";") {
                    self.add(Node::Name("undefined"))
                } else {
                    self.expr(1)?
                };
                Node::Yield(value)
            }
            "await" if self.asynchronous => {
                self.top_level_await |= self.functions == 0;
                Node::Await(self.expr(14)?)
            }
            "async" if !self.newline && self.token == "function" => {
                self.advance()?;
                let generator = self.take("*")?;
                if self.token != "(" {
                    self.name()?;
                }
                let id = self.function(start, true, generator)?;
                return self.tail(id, min);
            }
            "async" if !self.newline && self.token == "(" => {
                self.advance()?;
                let params = self.args(")")?;
                if self.take("=>")? {
                    let names = params
                        .into_iter()
                        .map(|id| match self.nodes[id] {
                            Node::Name(n) => Ok(n),
                            _ => Err("invalid arrow parameter".to_string()),
                        })
                        .collect::<Result<_>>()?;
                    return self.arrow(names, true);
                }
                let callee = self.add(Node::Name("async"));
                Node::Call(callee, params)
            }
            "async"
                if !self.newline
                    && self.token != "=>"
                    && self
                        .token
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$') =>
            {
                let name = self.name()?;
                self.expect("=>")?;
                return self.arrow(vec![name], true);
            }
            "true" | "false" => Node::Bool(token == "true"),
            "null" => Node::Null,
            "function" => {
                let id = self.function(start, false, false)?;
                return self.tail(id, min);
            }
            "(" => {
                let args = self.args(")")?;
                if !self.newline && self.take("=>")? {
                    let names = args
                        .into_iter()
                        .map(|id| match self.nodes[id] {
                            Node::Name(name) => Ok(name),
                            _ => Err("invalid arrow parameter".to_string()),
                        })
                        .collect::<Result<_>>()?;
                    return self.arrow(names, false);
                }
                if args.len() != 1 {
                    return Err("expected one expression".into());
                }
                return self.tail(args[0], min);
            }
            name if identifier(name) && self.token == "=>" && !self.newline => {
                self.advance()?;
                return self.arrow(vec![name], false);
            }
            "[" => Node::Array(self.args("]")?),
            "{" => {
                let mut fields = vec![];
                while self.token != "}" {
                    let key = self.advance()?;
                    let raw = key;
                    let key = if key.starts_with(['\'', '"']) {
                        string(key)?
                    } else if identifier(key) || key.parse::<u32>().is_ok() {
                        key.into()
                    } else {
                        return Err("object key".into());
                    };
                    if key == "get" && identifier(self.token) {
                        let name = self.name()?;
                        let method = self.function(start, false, false)?;
                        if !matches!(&self.nodes[method],Node::Function(params,None,_,_) if params.is_empty())
                        {
                            return Err("getter parameters".into());
                        }
                        let accessor = self.add(Node::Getter(method));
                        fields.push((name.into(), accessor));
                        if !self.take(",")? {
                            break;
                        }
                        continue;
                    }
                    let value = if self.take(":")? {
                        self.expr(1)?
                    } else if self.token == "(" {
                        self.function(start, false, false)?
                    } else if identifier(raw) {
                        self.add(Node::Name(raw))
                    } else {
                        return Err("expected property value".into());
                    };
                    fields.push((key, value));
                    if !self.take(",")? {
                        break;
                    }
                }
                self.expect("}")?;
                Node::Object(fields)
            }
            "!" | "-" | "+" | "~" | "typeof" | "void" => Node::Unary(token, self.expr(14)?),
            "++" | "--" => Node::Update(self.expr(14)?, if token == "++" { 1. } else { -1. }, true),
            "import" if self.module => {
                self.expect(".")?;
                self.expect("meta")?;
                Node::Name("import.meta")
            }
            "new" => {
                let mut ctor = self.expr(17)?;
                while self.take(".")? {
                    let key = self.name()?;
                    let field = self.add(Node::Text(key.into()));
                    ctor = self.add(Node::Member(ctor, field));
                }
                let args = if self.take("(")? {
                    self.args(")")?
                } else {
                    vec![]
                };
                Node::Construct(ctor, args)
            }
            "return" | "class" | "delete" | "switch" | "break" | "continue" | "try" | "super"
            | "in" | "import" | "export" | "yield" | "with" | "do" | "let" | "const" | "var"
            | "else" | "throw" | "if" | "for" | "while" => {
                return Err(format!("unexpected {token}"))
            }
            _ if token.starts_with(['\'', '"']) => {
                let units = super::lexer::string_units(token)?;
                match String::from_utf16(&units) {
                    Ok(text) => Node::Text(text),
                    Err(_) => Node::Units(units),
                }
            }
            _ if identifier(token) => Node::Name(token),
            _ if token.starts_with('0')
                && matches!(
                    token.as_bytes().get(1),
                    Some(b'x' | b'X' | b'o' | b'O' | b'b' | b'B')
                ) =>
            {
                let radix = match token.as_bytes()[1].to_ascii_lowercase() {
                    b'x' => 16,
                    b'o' => 8,
                    _ => 2,
                };
                Node::Number(token[2..].chars().fold(0., |acc, c| {
                    acc * radix as f64 + c.to_digit(radix).unwrap_or_default() as f64
                }))
            }
            _ => Node::Number(token.parse().map_err(|_| format!("unexpected {token:?}"))?),
        };
        let id = self.add(node);
        self.tail(id, min)
    }
    fn tail(&mut self, mut left: Id, min: u8) -> Result<Id> {
        loop {
            let op = self.token;
            let precedence = match op {
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" => 1,
                "?" => 2,
                "||" => 3,
                "&&" => 4,
                "|" => 5,
                "^" => 6,
                "&" => 7,
                "==" | "!=" | "===" | "!==" => 8,
                "<" | ">" | "<=" | ">=" | "instanceof" => 9,
                "<<" | ">>" | ">>>" => 10,
                "+" | "-" => 11,
                "*" | "/" | "%" => 12,
                "**" => 13,
                "++" | "--" => 15,
                "(" | "." | "[" => 16,
                _ => break,
            };
            if precedence < min || self.newline && matches!(op, "++" | "--") {
                break;
            }
            self.advance()?;
            let node = match op {
                "(" => Node::Call(left, self.args(")")?),
                "." => {
                    let key = self.name()?;
                    let id = self.add(Node::Text(key.into()));
                    Node::Member(left, id)
                }
                "[" => {
                    let key = self.expr(1)?;
                    self.expect("]")?;
                    Node::Member(left, key)
                }
                "++" | "--" => Node::Update(left, if op == "++" { 1. } else { -1. }, false),
                "?" => {
                    let yes = self.expr(1)?;
                    self.expect(":")?;
                    Node::Conditional(left, yes, self.expr(1)?)
                }
                _ if precedence == 1 => Node::Assign(op, left, self.expr(1)?),
                _ => Node::Binary(
                    op,
                    left,
                    self.expr(if op == "**" { 13 } else { precedence + 1 })?,
                ),
            };
            left = self.add(node);
        }
        Ok(left)
    }
}
