use super::{
    lexer::{string, Lexer},
    Result,
};
pub(crate) type Id = usize;

pub(crate) struct Class<'a> {
    pub name: Option<&'a str>,
    pub parent: Option<Id>,
    pub constructor: Id,
    pub implicit: bool,
    pub members: Vec<ClassMember>,
}
pub(crate) struct ClassMember {
    pub key: Id,
    pub value: Id,
    pub library: bool,
    pub method: bool,
}
// Keep validated source for cold function bodies in large documents. A
// closure can outlive its caller, so compiled code is owned by the Program.
pub(crate) struct Deferred<'a> {
    source: &'a str,
    module: bool,
    asynchronous: bool,
    generator: bool,
}
impl<'a> Deferred<'a> {
    pub fn parse(&self, limit: usize) -> Result<Program<'a>> {
        let mut p = Parser::new(self.source, limit, self.module);
        p.functions = 1;
        p.asynchronous = self.asynchronous;
        p.generator = self.generator;
        p.advance()?;
        let root = p.list("", true)?;
        if p.nodes.len() > limit {
            return Err("retained syntax tree limit".into());
        }
        Ok(p.finish(root))
    }
}
pub(crate) enum Node<'a> {
    Number(f64),
    Text(String),
    Units(Vec<u16>),
    Template(Vec<Id>),
    TemplateSite(Id, Id),
    Delegate(Id),
    BigInt(i128),
    Bool(bool),
    Class(Box<Class<'a>>),
    Private(&'a str),
    Null,
    Name(&'a str),
    Array(Vec<Id>),
    Object(Vec<(Id, Id)>),
    Chain(Id),
    Guard(Id),
    DynamicImport(Id),
    RegExp(&'a str, &'a str),
    Group(Vec<Id>),
    Keys(Id),
    Label(&'a str, Id),
    Jump(bool, Option<&'a str>),
    Switch(Id, Vec<(Option<Id>, Vec<Id>)>),
    DoWhile(Id, Id),
    Member(Id, Id),
    Construct(Id, Vec<Id>),
    Arrow(Box<[Id]>, Id),
    Function(Box<[Id]>, Option<&'a str>, Id, std::ops::Range<usize>),
    Async(Id),
    Getter(Id),
    Setter(Id),
    Named(&'a str, Id),
    AsyncGenerator(Id),
    Yield(Id),
    Iterate(&'a str, &'a str, Id, Id, bool),
    Await(Id),
    Spread(Id),
    Unpack(&'a str, Id, Id),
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
    Deferred(Box<Deferred<'a>>),
    Empty,
}

pub struct Import<'a> {
    pub specifier: String,
    pub(crate) reexport: bool,
    pub(crate) names: Vec<(&'a str, &'a str)>,
}

pub struct Program<'a> {
    /// Only these functions can reference their implicit arguments object.
    pub(crate) argument_users: Vec<Id>,
    /// Peak live syntax nodes, including temporary nodes of deferred bodies.
    pub peak_nodes: usize,
    pub imports: Vec<Import<'a>>,
    pub(crate) exports: Vec<(&'a str, &'a str)>,
    pub(crate) nodes: Vec<Node<'a>>,
    pub(crate) root: Id,
    pub(crate) top_level_await: bool,
    pub(crate) strict_bodies: Vec<Id>,
    pub(crate) source: &'a str,
}

impl Program<'_> {
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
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
    strict_bodies: Vec<Id>,
    top_level_await: bool,
    asynchronous: bool,
    generator: bool,
    newline: bool,
    last_end: usize,
    last_arguments: Option<usize>,
    argument_users: Vec<Id>,
    max_nodes: usize,
    peak_nodes: usize,
}

fn identifier(s: &str) -> bool {
    s.starts_with("\\u") || s.starts_with(|c: char| c == '_' || c == '$' || c.is_alphabetic())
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
    // A validated function may temporarily need more nodes than it
    // retains. Allow bounded scratch space without charging other scripts.
    let scratch = if src.len() > 32 * 1024 { 48_000 } else { 0 };
    let mut p = Parser::new(src, max_nodes.saturating_add(scratch), module);
    p.advance()?;
    let root = p
        .list("", true)
        .map_err(|msg| format!("{msg} at byte {}", p.lexer.offset() - p.token.len()))?;
    if p.nodes.len() > max_nodes {
        return Err("retained syntax tree limit".into());
    }
    Ok(p.finish(root))
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, max_nodes: usize, module: bool) -> Self {
        Self {
            module,
            imports: vec![],
            exports: vec![],
            lexer: Lexer::new(src),
            token: "",

            nodes: Vec::with_capacity((src.len() / 3).min(max_nodes).min(24_000)),
            depth: 0,
            functions: 0,
            strict_bodies: vec![],
            top_level_await: false,
            asynchronous: module,
            generator: false,
            newline: false,
            last_end: 0,
            last_arguments: None,
            argument_users: vec![],
            max_nodes,
            peak_nodes: 0,
        }
    }
    fn finish(mut self, root: Id) -> Program<'a> {
        self.nodes.shrink_to_fit();
        Program {
            argument_users: self.argument_users,
            peak_nodes: self.peak_nodes,
            imports: self.imports,
            strict_bodies: self.strict_bodies,
            top_level_await: self.top_level_await,
            exports: self.exports,
            source: self.lexer.src,
            nodes: self.nodes,
            root,
        }
    }
}

impl<'a> Parser<'a> {
    fn add(&mut self, node: Node<'a>) -> Id {
        let id = self.nodes.len();
        self.nodes.push(node);
        self.peak_nodes = self.peak_nodes.max(self.nodes.len());
        id
    }
    fn advance(&mut self) -> Result<&'a str> {
        if self.nodes.len() >= self.max_nodes {
            return Err("syntax tree limit".into());
        }
        let prev = self.token;
        let end = self.lexer.offset();
        // Track the last reference in lexer order. An arrow inherits the
        // surrounding arguments binding, including in deferred bodies.
        if prev == "arguments" || prev.starts_with("\\u") {
            self.last_arguments = Some(end)
        }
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
        if self.depth >= if cfg!(debug_assertions) { 64 } else { 160 } {
            return Err("parser depth limit".into());
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }
    fn list(&mut self, end: &str, directives: bool) -> Result<Id> {
        let mark = self.nodes.len();
        let strict_mark = self.strict_bodies.len();
        let begin = self.lexer.offset() - self.token.len();
        let mut items = vec![];
        while self.token != end {
            if self.module
                && end.is_empty()
                && (self.token == "export"
                    || self.token == "import" && !matches!(self.lexer.clone().next()?, "(" | "."))
            {
                items.push(self.module_item()?)
            } else {
                items.push(self.statement()?);
            }
        }
        if directives {
            for &id in &items {
                match &self.nodes[id] {
                    Node::Text(s) if s == "use strict" => {
                        self.strict_bodies.push(self.nodes.len());
                        break;
                    }
                    Node::Text(_) => continue,
                    _ => break,
                }
            }
        }
        let finish = self.lexer.offset() - self.token.len();
        // Always check syntax now. Materialize the AST again only for
        // executed functions, with a second budget for cached code.
        if directives
            && self.functions != 0
            && end == "}"
            && self.max_nodes != usize::MAX
            && self.lexer.src.len() > 32 * 1024
            && self.nodes.len() - mark > 24
        {
            let strict = self.strict_bodies.last() == Some(&self.nodes.len());
            self.nodes.truncate(mark);
            while self.argument_users.last().is_some_and(|&id| id >= mark) {
                self.argument_users.pop();
            }
            self.strict_bodies.truncate(strict_mark);
            if strict {
                self.strict_bodies.push(mark)
            }
            self.expect(end)?;
            let chunk = &self.lexer.src[begin..finish];
            return Ok(self.add(Node::Deferred(Box::new(Deferred {
                source: chunk,
                module: self.module,
                asynchronous: self.asynchronous,
                generator: self.generator,
            }))));
        }
        self.expect(end)?;
        if end.is_empty() && self.module {
            self.strict_bodies.push(self.nodes.len())
        }
        Ok(self.add(Node::Block(items)))
    }
    fn parens(&mut self) -> Result<Id> {
        self.expect("(")?;
        let value = self.expr(0)?;
        self.expect(")")?;
        Ok(value)
    }
    fn module_item(&mut self) -> Result<Id> {
        let kind = self.advance()?;
        if kind == "export" && self.take("default")? {
            let value = self.expr(1)?;
            self.exports.push(("*default*", "default"));
            if !self.take(";")?
                && !self.newline
                && !self.token.is_empty()
                && !matches!(
                    self.nodes[value],
                    Node::Function(..) | Node::Async(..) | Node::Class(..)
                )
            {
                return Err("missing semicolon".into());
            }
            return Ok(self.add(Node::Declare("const", vec![("*default*", Some(value))])));
        }
        if kind == "export" && self.token != "{" {
            if !matches!(
                self.token,
                "function" | "const" | "let" | "var" | "class" | "async"
            ) {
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
        if kind == "import" && identifier(self.token) {
            names.push(("default", self.name()?));
            if !self.take(",")? {
                self.expect("from")?
            } else if !matches!(self.token, "*" | "{") {
                return Err("expected import clause".into());
            }
        }
        if kind == "import" && self.take("*")? {
            self.expect("as")?;
            names.push(("*", self.name()?));
            self.expect("from")?;
        } else if self.take("{")? {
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
        if kind == "import" || self.take("from")? {
            if !self.token.starts_with(['\'', '"']) {
                return Err("expected module specifier".into());
            }
            let specifier = string(self.advance()?)?;
            let reexport = kind == "export";
            self.imports.push(Import {
                specifier,
                names,
                reexport,
            });
        } else {
            self.exports.extend(names);
        }
        if !self.take(";")? && !self.newline && !self.token.is_empty() {
            return Err("missing semicolon".into());
        }
        Ok(self.add(Node::Empty))
    }
    fn pattern(&mut self) -> Result<Id> {
        let token = self.advance()?;
        match token {
            "[" => {
                let fields = self.args("]")?;
                Ok(self.add(Node::Array(fields)))
            }
            "{" => {
                // Object bindings and literals share property syntax, but the
                // initializer equals belongs to the enclosing declaration.
                let mut keys = vec![];
                while self.token != "}" {
                    if self.take("...")? {
                        let key = self.add(Node::Empty);
                        let name = self.name()?;
                        let rest = self.add(Node::Name(name));
                        keys.push((key, rest));
                        break;
                    }
                    let field = self.advance()?;
                    let key = if field == "[" {
                        let k = self.expr(1)?;
                        self.expect("]")?;
                        k
                    } else {
                        self.add(Node::Text(if field.starts_with(['\'', '"']) {
                            string(field)?
                        } else {
                            field.into()
                        }))
                    };
                    let target = if self.take(":")? {
                        self.expr(1)?
                    } else {
                        let name = self.add(Node::Name(field));
                        if self.take("=")? {
                            let value = self.expr(1)?;
                            self.add(Node::Assign("=", name, value))
                        } else {
                            name
                        }
                    };
                    keys.push((key, target));
                    if !self.take(",")? {
                        break;
                    }
                }
                self.expect("}")?;
                Ok(self.add(Node::Object(keys)))
            }
            _ => Err("invalid binding pattern".into()),
        }
    }
    fn statement(&mut self) -> Result<Id> {
        self.nested(|p| p.statement_inner())
    }
    fn statement_inner(&mut self) -> Result<Id> {
        let start = self.lexer.offset() - self.token.len();
        if identifier(self.token) && self.lexer.clone().next()? == ":" {
            let label = self.advance()?;
            self.expect(":")?;
            let stmt = self.statement()?;
            return Ok(self.add(Node::Label(label, stmt)));
        }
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
                    let name = if self.take("(")? {
                        let key = self.name()?;
                        self.expect(")")?;
                        key
                    } else {
                        "*exception*"
                    };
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
            "break" | "continue" => {
                self.advance()?;
                let label = if !self.newline && identifier(self.token) {
                    Some(self.name()?)
                } else {
                    None
                };
                if !self.take(";")? && !self.newline && !matches!(self.token, "}" | "") {
                    return Err("invalid control transfer".into());
                }
                Node::Jump(kind == "continue", label)
            }
            "switch" => {
                self.advance()?;
                let value = self.parens()?;
                self.expect("{")?;
                let mut cases = vec![];
                let mut default = false;
                while self.token != "}" {
                    let key = if self.take("case")? {
                        Some(self.expr(0)?)
                    } else {
                        self.expect("default")?;
                        if default {
                            return Err("duplicate default".into());
                        }
                        default = true;
                        None
                    };
                    self.expect(":")?;
                    let mut statements = vec![];
                    while !matches!(self.token, "case" | "default" | "}") {
                        statements.push(self.statement()?)
                    }
                    cases.push((key, statements));
                }
                self.expect("}")?;
                Node::Switch(value, cases)
            }
            "do" => {
                self.advance()?;
                let body = self.statement()?;
                self.expect("while")?;
                let cond = self.parens()?;
                self.take(";")?;
                Node::DoWhile(body, cond)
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
                let declared = matches!(self.token, "var" | "let" | "const");
                let mut ahead = self.lexer.clone();
                let next = if declared { ahead.next()? } else { self.token };
                let unpack = if declared && matches!(next, "[" | "{") {
                    let mut depth = 1;
                    while depth != 0 {
                        match ahead.next()? {
                            "{" | "[" => depth += 1,
                            "}" | "]" => depth -= 1,
                            "" => return Err("invalid iteration pattern".into()),
                            _ => {}
                        }
                    }
                    true
                } else {
                    false
                };
                if (identifier(next) || unpack) && matches!(ahead.next()?, "in" | "of") {
                    let kind = if declared { self.advance()? } else { "" };
                    let keys = if unpack { Some(self.pattern()?) } else { None };
                    let name = if unpack { "*iteration*" } else { self.name()? };
                    let operation = self.advance()?;
                    if asynchronous && operation == "in" {
                        return Err("invalid for-await-in".into());
                    }
                    let mut input = self.expr(0)?;
                    if operation == "in" {
                        input = self.add(Node::Keys(input))
                    }
                    self.expect(")")?;
                    let mut body = self.statement()?;
                    if let Some(keys) = keys {
                        let init = self.add(Node::Name(name));
                        let declaration = self.add(Node::Unpack(kind, keys, init));
                        body = self.add(Node::Group(vec![declaration, body]))
                    }
                    return Ok(self.add(Node::Iterate(kind, name, input, body, asynchronous)));
                }
                if asynchronous {
                    return Err("expected for-await-of binding".into());
                }
                let init = if self.take(";")? {
                    None
                } else if matches!(self.token, "var" | "let" | "const") {
                    Some(self.statement()?)
                } else {
                    let value = self.expr(0)?;
                    self.expect(";")?;
                    Some(value)
                };
                let test = if self.token != ";" {
                    Some(self.expr(0)?)
                } else {
                    None
                };
                self.expect(";")?;
                let update = if self.token != ")" {
                    Some(self.expr(0)?)
                } else {
                    None
                };
                self.expect(")")?;
                Node::Loop(init, test, update, self.statement()?)
            }
            "class" => {
                self.advance()?;
                let name = self.name()?;
                let definition = self.class_body(Some(name), start)?;
                Node::Declare(kind, vec![(name, Some(definition))])
            }
            "function" => {
                self.advance()?;
                let generator = self.take("*")?;
                let name = self.name()?;
                let func = self.function(start, async_decl, generator)?;
                Node::Declare(kind, vec![(name, Some(func))])
            }
            _ => {
                let value = match kind {
                    "var" | "let" | "const" => {
                        self.advance()?;
                        let mut parts = vec![];
                        let mut vars = vec![];
                        loop {
                            if matches!(self.token, "{" | "[") {
                                if !vars.is_empty() {
                                    parts.push(
                                        self.add(Node::Declare(kind, std::mem::take(&mut vars))),
                                    )
                                }
                                let keys = self.pattern()?;
                                self.expect("=")?;
                                let init = self.expr(1)?;
                                parts.push(self.add(Node::Unpack(kind, keys, init)));
                                if !self.take(",")? {
                                    break;
                                }
                                continue;
                            }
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
                        if parts.is_empty() {
                            self.add(Node::Declare(kind, vars))
                        } else {
                            if !vars.is_empty() {
                                parts.push(self.add(Node::Declare(kind, vars)))
                            }
                            self.add(Node::Group(parts))
                        }
                    }
                    "return" if self.functions > 0 => {
                        self.advance()?;
                        let value = if self.newline || matches!(self.token, ";" | "}" | "") {
                            None
                        } else {
                            Some(self.expr(0)?)
                        };
                        self.add(Node::Return(value))
                    }
                    "throw" => {
                        self.advance()?;
                        if self.newline {
                            return Err("newline after throw".into());
                        }
                        let e = self.expr(0)?;
                        self.add(Node::Throw(e))
                    }
                    _ => self.expr(0)?,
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
    fn arrow(&mut self, params: Vec<Id>, asynchronous: bool) -> Result<Id> {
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
        let function = self.add(Node::Arrow(params.into_boxed_slice(), body));
        Ok(if asynchronous {
            self.add(Node::Async(function))
        } else {
            function
        })
    }

    fn member_key(&mut self) -> Result<Id> {
        if self.take("#")? {
            let name = self.name()?;
            Ok(self.add(Node::Private(name)))
        } else {
            let key = self.name()?;
            Ok(self.add(Node::Text(super::lexer::identifier_text(key)?)))
        }
    }
    fn class_body(&mut self, name: Option<&'a str>, start: usize) -> Result<Id> {
        let parent = if self.take("extends")? {
            Some(self.expr(16)?)
        } else {
            None
        };
        self.expect("{")?;
        let mut members = vec![];
        let mut constructor = None;
        while !self.take("}")? {
            if self.take(";")? {
                continue;
            }
            let pos = self.lexer.offset() - self.token.len();
            let library = self.token == "static"
                && !matches!(self.lexer.clone().next()?, "(" | "=" | ";" | "}");
            if library {
                self.advance()?;
                if self.take("{")? {
                    let block = self.list("}", false)?;
                    let key = self.add(Node::Empty);
                    members.push(ClassMember {
                        key,
                        value: block,
                        library,
                        method: false,
                    });
                    continue;
                }
            }
            let modifier = if matches!(self.token, "async" | "get" | "set")
                && !matches!(self.lexer.clone().next()?, "(" | "=" | ";" | "}")
            {
                self.advance()?
            } else {
                ""
            };
            let generator = self.take("*")?;
            let key = if self.take("[")? {
                let key = self.expr(0)?;
                self.expect("]")?;
                key
            } else if self.token.starts_with(['\'', '"']) {
                let k = string(self.advance()?)?;
                self.add(Node::Text(k))
            } else {
                self.member_key()?
            };
            let method = self.token == "(";
            let value = if method {
                let f = self.function(pos, modifier == "async", generator)?;
                if !library && matches!(&self.nodes[key],Node::Text(key)if key=="constructor") {
                    if constructor.replace(f).is_some() {
                        return Err("duplicate constructor".into());
                    }
                    continue;
                }
                match modifier {
                    "get" => self.add(Node::Getter(f)),
                    "set" => self.add(Node::Setter(f)),
                    _ => f,
                }
            } else {
                let init = if self.take("=")? {
                    self.expr(1)?
                } else {
                    self.add(Node::Empty)
                };
                if !self.take(";")? && !self.newline && self.token != "}" {
                    return Err("expected class field terminator".into());
                }
                init
            };
            members.push(ClassMember {
                key,
                value,
                library,
                method,
            })
        }
        let implicit = constructor.is_none();
        let constructor = constructor.unwrap_or_else(|| {
            let body = self.add(Node::Block(vec![]));
            self.add(Node::Function(
                Box::default(),
                None,
                body,
                start..self.last_end,
            ))
        });
        Ok(self.add(Node::Class(Box::new(Class {
            name,
            parent,
            constructor,
            implicit,
            members,
        }))))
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
                if args
                    .iter()
                    .any(|&id| matches!(self.nodes[id],Node::Name(n) if n==name))
                {
                    return Err("duplicate rest parameter".into());
                }
                rest = Some(name);
                break;
            }
            let param = self.expr(1)?;
            if !matches!(
                self.nodes[param],
                Node::Name(_) | Node::Object(_) | Node::Array(_) | Node::Assign("=", _, _)
            ) {
                return Err("invalid parameter".into());
            }
            args.push(param);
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
        if self.last_arguments.is_some_and(|end| end > start) {
            self.argument_users.push(self.nodes.len());
        }
        let function = self.add(Node::Function(
            args.into_boxed_slice(),
            rest,
            body,
            start..self.last_end,
        ));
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
            if end == "]" && self.token == "," {
                args.push(self.add(Node::Empty))
            } else {
                args.push(self.expr(1)?);
            }
            if !self.take(",")? {
                break;
            }
        }
        self.expect(end)?;
        Ok(args)
    }
    fn template(&mut self, tag: Option<Id>) -> Result<Id> {
        let mut parts = vec![];
        let mut cooked = vec![];
        let mut raw = vec![];
        loop {
            let start = self.lexer.offset();
            let (chunk, end) = self.lexer.template_chunk()?;
            if tag.is_some() {
                let finish = self.lexer.offset() - if end { 1 } else { 2 };
                raw.push(
                    self.add(Node::Text(
                        self.lexer.src[start..finish]
                            .replace("\r\n", "\n")
                            .replace('\r', "\n"),
                    )),
                );
                cooked.push(self.add(match String::from_utf16(&chunk) {
                    Ok(t) => Node::Text(t),
                    Err(_) => Node::Units(chunk),
                }));
            } else if !chunk.is_empty() {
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
        Ok(if let Some(tag) = tag {
            let raw = self.add(Node::Array(raw));
            let values = self.add(Node::Array(cooked));
            let site = self.add(Node::TemplateSite(values, raw));
            parts.insert(0, site);
            self.add(Node::Call(tag, parts))
        } else {
            self.add(Node::Template(parts))
        })
    }
    fn expr(&mut self, min: u8) -> Result<Id> {
        self.nested(|p| p.expression(min))
    }
    fn expression(&mut self, min: u8) -> Result<Id> {
        let start = self.lexer.offset() - self.token.len();
        if matches!(self.token, "/" | "/=") {
            let (pattern, flags) = self.lexer.regexp(start)?;
            self.advance()?;
            let regex = self.add(Node::RegExp(pattern, flags));
            return self.tail(regex, min);
        }
        if self.token == "`" {
            let parts = self.template(None)?;
            return self.tail(parts, min);
        }
        let token = self.advance()?;
        let node = match token {
            "..." => Node::Spread(self.expr(1)?),
            "yield" if self.generator => {
                if !self.newline && self.take("*")? {
                    let input = self.expr(1)?;
                    let delegate = self.add(Node::Delegate(input));
                    return self.tail(delegate, min);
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
                    let func = self.arrow(params, true)?;
                    return self.tail(func, min);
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
                let arg = self.add(Node::Name(name));
                let func = self.arrow(vec![arg], true)?;
                return self.tail(func, min);
            }
            "true" | "false" => Node::Bool(token == "true"),
            "null" => Node::Null,
            "class" => {
                let name = if self.token != "extends" && self.token != "{" {
                    Some(self.name()?)
                } else {
                    None
                };
                let id = self.class_body(name, start)?;
                return self.tail(id, min);
            }
            "function" => {
                let generator = self.take("*")?;
                let name = if self.token != "(" {
                    Some(self.name()?)
                } else {
                    None
                };
                let id = self.function(start, false, generator)?;
                let id = if let Some(name) = name {
                    self.add(Node::Named(name, id))
                } else {
                    id
                };
                return self.tail(id, min);
            }
            "(" => {
                let args = self.args(")")?;
                if !self.newline && self.take("=>")? {
                    let func = self.arrow(args, false)?;
                    return self.tail(func, min);
                }
                let mut values = args.into_iter();
                let mut result = values.next().ok_or("expected expression")?;
                for next in values {
                    result = self.add(Node::Binary(",", result, next))
                }
                return self.tail(result, min);
            }
            name if identifier(name) && self.token == "=>" && !self.newline => {
                self.advance()?;
                let arg = self.add(Node::Name(name));
                let func = self.arrow(vec![arg], false)?;
                return self.tail(func, min);
            }
            "[" => Node::Array(self.args("]")?),
            "{" => {
                let mut fields = vec![];
                while self.token != "}" {
                    let asynchronous =
                        self.token == "async" && matches!(self.lexer.clone().next()?, "*" | "[");
                    if asynchronous {
                        self.advance()?;
                    }
                    if asynchronous || self.token == "*" {
                        let generator = self.take("*")?;
                        let key = if self.take("[")? {
                            let key = self.expr(1)?;
                            self.expect("]")?;
                            key
                        } else {
                            self.member_key()?
                        };
                        let method = self.function(start, asynchronous, generator)?;
                        fields.push((key, method));
                        if !self.take(",")? {
                            break;
                        }
                        continue;
                    }

                    if self.take("[")? {
                        let key = self.expr(1)?;
                        self.expect("]")?;
                        let method = if self.token == "(" {
                            self.function(start, false, false)?
                        } else {
                            self.expect(":")?;
                            self.expr(1)?
                        };
                        fields.push((key, method));
                        if !self.take(",")? {
                            break;
                        }
                        continue;
                    }
                    if self.take("...")? {
                        let key = self.add(Node::Empty);
                        fields.push((key, self.expr(1)?));
                        if !self.take(",")? {
                            break;
                        }
                        continue;
                    }
                    if self.token == "async" && identifier(self.lexer.clone().next()?) {
                        self.advance()?;
                        let method = self.name()?;
                        let key = self.add(Node::Text(super::lexer::identifier_text(method)?));
                        fields.push((key, self.function(start, true, false)?));
                        if !self.take(",")? {
                            break;
                        }
                        continue;
                    }
                    let key = self.advance()?;
                    let raw = key;
                    let key = if key.starts_with(['\'', '"']) {
                        string(key)?
                    } else if identifier(key) {
                        super::lexer::identifier_text(key)?
                    } else if let Ok(n) = key.parse::<f64>() {
                        n.to_string()
                    } else {
                        return Err("object key".into());
                    };
                    if (key == "get" || key == "set")
                        && (identifier(self.token)
                            || self.token.starts_with(['\'', '"'])
                            || self.token == "[")
                    {
                        let name = if self.take("[")? {
                            let expr = self.expr(1)?;
                            self.expect("]")?;
                            expr
                        } else {
                            let name = self.advance()?;
                            let field = if name.starts_with(['\'', '"']) {
                                string(name)?
                            } else {
                                super::lexer::identifier_text(name)?
                            };
                            self.add(Node::Text(field))
                        };
                        let method = self.function(start, false, false)?;
                        if !matches!(&self.nodes[method],Node::Function(params,None,_,_) if params.len()==usize::from(key=="set"))
                        {
                            return Err("getter parameters".into());
                        }
                        let accessor = self.add(if key == "get" {
                            Node::Getter(method)
                        } else {
                            Node::Setter(method)
                        });
                        fields.push((name, accessor));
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
                        let name = self.add(Node::Name(raw));
                        if self.take("=")? {
                            let init = self.expr(1)?;
                            self.add(Node::Assign("=", name, init))
                        } else {
                            name
                        }
                    } else {
                        return Err("expected property value".into());
                    };
                    let key = self.add(Node::Text(key));
                    fields.push((key, value));
                    if !self.take(",")? {
                        break;
                    }
                }
                self.expect("}")?;
                Node::Object(fields)
            }
            "!" | "-" | "+" | "~" | "typeof" | "void" | "delete" => {
                Node::Unary(token, self.expr(14)?)
            }
            "++" | "--" => Node::Update(self.expr(14)?, if token == "++" { 1. } else { -1. }, true),
            "import" if self.token == "(" => Node::DynamicImport(self.parens()?),
            "import" if self.module => {
                self.expect(".")?;
                self.expect("meta")?;
                Node::Name("import.meta")
            }
            "new" if self.take(".")? => {
                self.expect("target")?;
                Node::Name("new.target")
            }
            "new" => {
                let mut ctor = self.expr(17)?;
                while self.take(".")? {
                    let key = self.name()?;
                    let field = self.add(Node::Text(super::lexer::identifier_text(key)?));
                    ctor = self.add(Node::Member(ctor, field));
                }
                let args = if self.take("(")? {
                    self.args(")")?
                } else {
                    vec![]
                };
                Node::Construct(ctor, args)
            }
            "super" => Node::Name("super"),
            "return" | "switch" | "break" | "continue" | "try" | "in" | "import" | "export"
            | "yield" | "with" | "do" | "let" | "const" | "var" | "else" | "throw" | "if"
            | "for" | "while" => return Err(format!("unexpected {token}")),
            _ if token.starts_with(['\'', '"']) => {
                let units = super::lexer::string_units(token)?;
                match String::from_utf16(&units) {
                    Ok(text) => Node::Text(text),
                    Err(_) => Node::Units(units),
                }
            }
            _ if identifier(token) => Node::Name(token),
            _ if token.ends_with('n') && token.starts_with(|c: char| c.is_ascii_digit()) => {
                let literal = &token[..token.len() - 1];
                let (base, digits) = match literal.as_bytes().get(1) {
                    Some(b'x' | b'X') => (16, &literal[2..]),
                    Some(b'b' | b'B') => (2, &literal[2..]),
                    Some(b'o' | b'O') => (8, &literal[2..]),
                    _ => (10, literal),
                };
                Node::BigInt(
                    i128::from_str_radix(digits, base).map_err(|_| "BigInt range or syntax")?,
                )
            }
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
        let mut optional = false;
        loop {
            if self.token == "`" && min <= 16 {
                left = self.template(Some(left))?;
                continue;
            }
            let op = self.token;
            let precedence = match op {
                "," => 0,
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "**=" | ">>>=" | "<<=" | ">>=" | "??="
                | "&&=" | "||=" | "|=" | "&=" | "^=" => 1,
                "?" => 2,
                "||" | "??" => 3,
                "&&" => 4,
                "|" => 5,
                "^" => 6,
                "&" => 7,
                "==" | "!=" | "===" | "!==" => 8,
                "<" | ">" | "<=" | ">=" | "instanceof" | "in" => 9,
                "<<" | ">>" | ">>>" => 10,
                "+" | "-" => 11,
                "*" | "/" | "%" => 12,
                "**" => 13,
                "++" | "--" => 15,
                "(" | "." | "[" | "?." => 16,
                _ => break,
            };
            if precedence < min || self.newline && matches!(op, "++" | "--") {
                break;
            }
            if optional && precedence < 16 {
                left = self.add(Node::Chain(left));
                optional = false
            }
            self.advance()?;
            let node = match op {
                "?." => {
                    optional = true;
                    let guarded = self.add(Node::Guard(left));
                    if self.take("(")? {
                        Node::Call(guarded, self.args(")")?)
                    } else if self.take("[")? {
                        let key = self.expr(0)?;
                        self.expect("]")?;
                        Node::Member(guarded, key)
                    } else {
                        let index = self.member_key()?;
                        Node::Member(guarded, index)
                    }
                }
                "(" => Node::Call(left, self.args(")")?),
                "." => {
                    let id = self.member_key()?;
                    Node::Member(left, id)
                }
                "[" => {
                    let key = self.expr(0)?;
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
        Ok(if optional {
            self.add(Node::Chain(left))
        } else {
            left
        })
    }
}
