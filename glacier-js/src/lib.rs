//! Experimental classic-script interpreter. All arena storage belongs to one run.
mod date;
mod json;
mod lexer;
mod numeric;
mod parser;
mod promise;
use promise::{AsyncRun, Tasks};
mod value;
use indexmap::IndexMap;
use parser::{Id, Node};
use std::collections::HashMap;
pub use value::Value;
use value::{binary, builtin};
use Value::*;
pub type Result<T> = std::result::Result<T, String>;
pub use parser::{parse, parse_limited, parse_module, Program};
/// Host handles are opaque and indexed by the embedding document. Only the
/// host may create one. Ordinary JS objects cannot forge a DOM reference.
pub trait Host {
    fn next_immediate(&mut self) -> Option<(Value, Value, Vec<Value>)> {
        None
    }
    fn unhandled(&mut self, _: Value, _: Value, _: &str) {}
    fn report_error(&mut self, _stage: &str, _kind: &str, _identifier: Option<&str>) {}
    fn host_instance(&self, _: u32, _: &str) -> bool {
        false
    }
    fn is_promise(&self, _: u32) -> bool {
        false
    }
    fn settled(&mut self) -> Option<(u32, bool, Value)> {
        None
    }
    fn global(&mut self, _: &str) -> Option<Value> {
        None
    }
    fn get(&mut self, _: u32, _: &str) -> Result<Value> {
        Ok(Undefined)
    }
    fn set(&mut self, _: u32, _: &str, _: Value) -> Result<()> {
        Err("read-only host property".into())
    }
    fn invoke(&mut self, _: Option<u32>, name: &str, _: &[Value]) -> Result<Value> {
        Err(format!("unsupported host operation {name}"))
    }
}
impl Host for () {}

#[derive(Default)]
struct Scope<'a> {
    imports: HashMap<usize, (usize, usize)>,
    parent: Option<usize>,
    // Most JS scopes have only a few bindings. A numeric slot lets
    // compound assignments resolve a variable once, even across a call.
    bindings: Vec<(&'a str, Value, bool)>,
    function: bool,
}

#[derive(Default)]
struct ObjectData<'a> {
    script: Option<&'a Program<'a>>,
    fields: IndexMap<String, Value>,
    closure: Option<(Id, usize)>,
    date: Option<f64>,
    primitive: Option<Value>,
    length: Option<u32>,
    prototype: Option<usize>,
    error: Option<&'static str>,
    frozen: bool,
}

#[derive(Clone, Default)]
pub struct Exports(HashMap<String, (usize, usize)>, Option<usize>);

enum Place {
    Binding(usize, usize),
    Field(usize, String),
    Native(u32, String),
}

// Index-based references allow cyclic objects and closures to drop with the
// arena. There is no incremental collector yet. Bound work for the CLI.
/// Storage for code created during direct eval. Source and AST need
/// document lifetime because functions can close over evaluated code.
pub struct CodeStore<'a> {
    slots: Vec<(
        std::cell::OnceCell<String>,
        std::cell::OnceCell<Program<'a>>,
    )>,
    bytes: std::cell::Cell<usize>,
}
impl Default for CodeStore<'_> {
    fn default() -> Self {
        Self {
            slots: (0..128).map(|_| Default::default()).collect(),
            bytes: Default::default(),
        }
    }
}
impl<'a> CodeStore<'a> {
    fn compile(&'a self, src: String) -> Result<&'a Program<'a>> {
        if self.bytes.get() + src.len() > 1024 * 1024 {
            return Err("dynamic source limit".into());
        }
        let (source, syntax) = self
            .slots
            .iter()
            .find(|(s, _)| s.get().is_none())
            .ok_or("dynamic script limit")?;
        self.bytes.set(self.bytes.get() + src.len());
        source.set(src).map_err(|_| "source slot busy")?;
        syntax
            .set(parse_limited(source.get().unwrap(), 40_000)?)
            .map_err(|_| "program slot busy")?;
        Ok(syntax.get().unwrap())
    }
}

pub struct Vm<'a, H> {
    pub dynamic: Option<&'a CodeStore<'a>>,
    pub host: H,
    program: &'a Program<'a>,
    scopes: Vec<Scope<'a>>,
    objects: Vec<ObjectData<'a>>,
    tasks: Tasks<'a>,
    accessors: HashMap<(Option<usize>, u32, String), Value>,
    active: Option<AsyncRun>,
    fuel: usize,
    depth: usize,
    captures: usize,
    returning: Option<Value>,
    thrown: Option<Value>,
}

pub fn execute(program: &Program<'_>) -> Result<String> {
    let code = CodeStore::default();
    let mut vm = Vm::new(program, ());
    vm.dynamic = Some(&code);
    let result = vm.eval(program.root, 0)?;
    vm.checkpoint()?;
    match result {
        Object(i) if vm.objects[i].closure.is_some() => Ok("[function]".into()),
        Object(_) => Ok("[object]".into()),
        Builtin(_) => Ok("[builtin]".into()),
        v => v.text(),
    }
}

impl<'a, H: Host> Vm<'a, H> {
    pub fn new(program: &'a Program<'a>, host: H) -> Self {
        Self {
            dynamic: None,
            program,
            host,
            scopes: vec![Scope {
                function: true,
                ..Default::default()
            }],
            objects: vec![],
            accessors: Default::default(),
            tasks: Tasks::default(),
            active: None,
            fuel: 20_000_000,
            depth: 0,
            captures: 0,
            returning: None,
            thrown: None,
        }
    }
    /// Each classic script shares scope zero. Modules have private scopes.
    /// Import slots reference the exporting scope for live binding reads.
    pub fn module(
        &mut self,
        program: &'a Program<'a>,
        url: &str,
        deps: &[Exports],
    ) -> Result<Exports> {
        if deps.len() != program.imports.len() {
            return Err("missing module dependency".into());
        }
        for module in deps {
            if let Some(id) = module.1 {
                self.module_ready(id)?
            }
        }
        let env = self.scope(0, true);
        let meta = self.object(ObjectData {
            fields: IndexMap::from([("url".into(), Text(url.into()))]),
            ..Default::default()
        });
        let scope = &mut self.scopes[env];
        scope.bindings.push(("import.meta", meta, true));
        scope.bindings.push(("this", Undefined, true));
        for (request, module) in program.imports.iter().zip(deps) {
            for &(name, alias) in &request.names {
                let &location = module
                    .0
                    .get(name)
                    .ok_or_else(|| format!("missing export {name}"))?;
                scope.imports.insert(scope.bindings.len(), location);
                scope.bindings.push((alias, Undefined, true));
            }
        }
        self.program = program;
        self.thrown = None;
        self.returning = None;
        let pending = if program.top_level_await {
            self.module_body(env)?
        } else {
            self.eval(program.root, env)?;
            None
        };
        let mut exports = HashMap::new();
        for &(name, alias) in &program.exports {
            let (scope, slot) = self
                .lookup(env, name)
                .filter(|(i, _)| *i == env)
                .ok_or("missing local export")?;
            let location = self.scopes[scope]
                .imports
                .get(&slot)
                .copied()
                .unwrap_or((scope, slot));
            if exports.insert(alias.into(), location).is_some() {
                return Err("duplicate export".into());
            }
        }
        Ok(Exports(exports, pending))
    }

    fn binding(&self, scope: usize, slot: usize) -> Value {
        let (scope, slot) = self.scopes[scope]
            .imports
            .get(&slot)
            .copied()
            .unwrap_or((scope, slot));
        self.scopes[scope].bindings[slot].1.clone()
    }
    pub fn script(&mut self, program: &'a Program<'a>) -> Result<Value> {
        self.program = program;
        self.thrown = None;
        self.returning = None;
        self.eval(program.root, 0)
    }
    pub fn dispatch(
        &mut self,
        function: Value,
        receiver: Value,
        args: Vec<Value>,
    ) -> Result<Value> {
        self.thrown = None;
        self.returning = None;
        let outcome = self.call(function, args, receiver);
        if let Err(message) = &outcome {
            self.trace_exception("listener", message)
        }
        outcome
    }
    // Read engine metadata only. Error properties can be arbitrary page getters.
    fn trace_exception(&mut self, stage: &str, message: &str) {
        let kind = match self.thrown {
            Some(Object(i)) => self.objects[i].error.unwrap_or("Error"),
            _ => "Error",
        };
        let identifier = message.strip_prefix("ReferenceError: ").filter(|name| {
            kind == "ReferenceError"
                && name.len() <= 96
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
        });
        self.host.report_error(stage, kind, identifier)
    }
    pub fn replenish(&mut self) {
        self.fuel = 20_000_000;
    }
    pub fn field(&self, value: &Value, key: &str) -> Value {
        match value {
            Object(i) if *i < self.objects.len() => self.property(*i, key),
            _ => Undefined,
        }
    }

    /// Construct a JS array without synthesizing source or copying the document.
    fn list_value(&mut self, values: Vec<Value>) -> Value {
        let mut data = ObjectData {
            length: Some(values.len() as u32),
            ..Default::default()
        };
        for (i, v) in values.into_iter().enumerate() {
            data.fields.insert(i.to_string(), v);
        }
        self.object(data)
    }

    fn array_method(&mut self, operation: &str, id: usize, args: Vec<Value>) -> Result<Value> {
        let length = self.objects[id].length.ok_or("expected array")?;
        if length > 100_000 {
            return Err("array operation limit".into());
        }
        match operation {
            "push" => {
                let len = length
                    .checked_add(args.len() as u32)
                    .ok_or("array too long")?;
                for (offset, item) in args.into_iter().enumerate() {
                    self.objects[id]
                        .fields
                        .insert((length as usize + offset).to_string(), item);
                }
                self.objects[id].length = Some(len);
                Ok(Number(len as f64))
            }
            "pop" => {
                if length == 0 {
                    return Ok(Undefined);
                }
                self.objects[id].length = Some(length - 1);
                Ok(self.objects[id]
                    .fields
                    .shift_remove(&(length - 1).to_string())
                    .unwrap_or(Undefined))
            }
            "join" | "toString" => {
                let sep =
                    if operation == "toString" || matches!(args.first(), None | Some(Undefined)) {
                        ",".to_owned()
                    } else {
                        args[0].text()?
                    };
                let mut out = String::new();
                for i in 0..length {
                    let v = self.property(id, &i.to_string());
                    let s = if matches!(v, Undefined | Null) {
                        String::new()
                    } else {
                        v.text()?
                    };
                    if out.len() + s.len() + sep.len() > 8 * 1024 * 1024 {
                        return Err("string limit".into());
                    }
                    if i > 0 {
                        out.push_str(&sep)
                    }
                    out.push_str(&s);
                }
                Ok(Text(out))
            }
            "map" | "forEach" | "filter" => {
                let mut results = vec![];
                let callback = args.first().ok_or("missing callback")?.clone();
                for i in 0..length {
                    let key = i.to_string();
                    if !self.objects[id].fields.contains_key(&key) {
                        continue;
                    }
                    let value = self.property(id, &key);
                    let result = self.call(
                        callback.clone(),
                        vec![value.clone(), Number(i as f64), Object(id)],
                        args.get(1).cloned().unwrap_or(Undefined),
                    )?;
                    if operation == "map" {
                        results.push(result)
                    } else if operation == "filter" && result.truth() {
                        results.push(value)
                    }
                }
                if operation == "forEach" {
                    Ok(Undefined)
                } else {
                    Ok(self.list_value(results))
                }
            }
            _ => Err(format!("unsupported array method {operation}")),
        }
    }

    fn scope(&mut self, parent: usize, function: bool) -> usize {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(parent),
            function,
            ..Default::default()
        });
        id
    }
    fn object(&mut self, obj: ObjectData<'a>) -> Value {
        let id = self.objects.len();
        self.objects.push(obj);
        Object(id)
    }
    fn lookup(&self, mut env: usize, name: &str) -> Option<(usize, usize)> {
        loop {
            if let Some(slot) = self.scopes[env].bindings.iter().rposition(|b| b.0 == name) {
                return Some((env, slot));
            }
            env = self.scopes[env].parent?;
        }
    }
    fn place(&mut self, id: Id, env: usize) -> Result<Place> {
        match self.program.nodes[id] {
            Node::Name(name) => {
                let (scope, slot) = self
                    .lookup(env, name)
                    .ok_or_else(|| format!("ReferenceError: {name}"))?;
                Ok(Place::Binding(scope, slot))
            }
            Node::Member(base, key) => {
                let base = self.eval(base, env)?;
                let key = self.eval(key, env)?.text()?;
                match base {
                    Object(i) => Ok(Place::Field(i, key)),
                    Host(i) => Ok(Place::Native(i, key)),
                    _ => Err("expected object".into()),
                }
            }
            _ => Err("invalid assignment".into()),
        }
    }
    fn property(&self, mut id: usize, key: &str) -> Value {
        loop {
            let obj = &self.objects[id];
            if let Some(value) = obj.fields.get(key) {
                return value.clone();
            }
            let Some(proto) = obj.prototype else {
                return Undefined;
            };
            id = proto;
        }
    }

    fn get_js(&mut self, receiver: Value, key: &str) -> Result<Value> {
        let id = match receiver {
            Object(n) => (Some(n), 0, key.to_string()),
            Host(k) => (None, k, key.to_string()),
            _ => return Err("expected receiver".into()),
        };
        if let Some(getter) = self.accessors.get(&id).cloned() {
            if getter == Undefined {
                return Ok(Undefined);
            }
            return self.call(getter, vec![], receiver);
        }
        match receiver {
            Host(handle) => self.host.get(handle, key),
            Object(i) => Ok(self.property(i, key)),
            _ => unreachable!(),
        }
    }
    fn read(&mut self, place: &Place) -> Result<Value> {
        Ok(match place {
            Place::Native(i, key) => return self.get_js(Host(*i), key),
            Place::Binding(env, name) => self.binding(*env, *name),
            Place::Field(id, key) => {
                let obj = &self.objects[*id];
                if key == "length" {
                    if let Some(len) = obj.length {
                        return Ok(Number(len as f64));
                    }
                }
                self.get_js(Object(*id), key)?
            }
        })
    }
    fn write(&mut self, place: Place, value: Value) -> Result<Value> {
        match place {
            Place::Native(i, key) => self.host.set(i, &key, value.clone())?,
            Place::Binding(env, name) => {
                let (_, old, constant) = &mut self.scopes[env].bindings[name];
                if *constant {
                    return Err("TypeError: constant binding".into());
                }
                *old = value.clone();
            }
            Place::Field(id, key) => {
                let obj = &mut self.objects[id];
                if obj.frozen {
                    return Ok(value);
                }
                if let Some(len) = &mut obj.length {
                    if key == "length" {
                        return Err("unsupported array resize".into());
                    }
                    if let Ok(index) = key.parse::<u32>() {
                        if index.to_string() == key && index < u32::MAX {
                            *len = (*len).max(index + 1)
                        }
                    }
                }
                obj.fields.insert(key, value.clone());
            }
        }
        Ok(value)
    }

    fn call(&mut self, callee: Value, args: Vec<Value>, receiver: Value) -> Result<Value> {
        let outer = self.active.take();
        let result = self.call_inner(callee, args, receiver);
        self.active = outer;
        result
    }
    fn call_inner(&mut self, callee: Value, args: Vec<Value>, receiver: Value) -> Result<Value> {
        if callee == Builtin("bytes.of") {
            if args.len() > 100000 {
                return Err("byte view limit".into());
            }
            let bytes = args
                .iter()
                .map(|v| {
                    v.number()
                        .map(|n| char::from(n.trunc().rem_euclid(256.) as u8))
                })
                .collect::<Result<String>>()?;
            return self.host.invoke(None, "bytes", &[Text(bytes)]);
        }
        if callee == Builtin("web:decode") {
            let streaming = args
                .get(1)
                .map(|opts| self.field(opts, "stream").truth())
                .unwrap_or_default();
            return self.call(
                Builtin("web:decodeChunk"),
                vec![args.first().cloned().unwrap_or(Undefined), Bool(streaming)],
                receiver,
            );
        }
        if matches!(callee, Builtin("web:fetch" | "web:request")) {
            let init = args.get(1).cloned().unwrap_or(Undefined);
            let mut options = vec![args.first().cloned().unwrap_or(Undefined)];
            for key in ["method", "body", "signal", "mode", "credentials"] {
                options.push(self.field(&init, key))
            }
            let mut headers = vec![];
            if let Object(i) = self.field(&init, "headers") {
                if let Some(length) = self.objects[i].length {
                    if length > 64 {
                        return self.raise("TypeError", "header limit");
                    }
                    for j in 0..length {
                        let pair = self.property(i, &j.to_string());
                        headers.push((
                            self.field(&pair, "0").text()?,
                            self.field(&pair, "1").text()?,
                        ))
                    }
                } else {
                    for (key, v) in &self.objects[i].fields {
                        headers.push((key.clone(), v.text()?))
                    }
                }
            }
            options.push(Text(
                serde_json::to_string(&headers).map_err(|e| e.to_string())?,
            ));
            return self.call(
                Builtin(if callee == Builtin("web:fetch") {
                    "web:fetchStart"
                } else {
                    "web:requestStart"
                }),
                options,
                receiver,
            );
        }
        if callee == Builtin("web:signalAny") {
            let Some(&Object(key)) = args.first() else {
                return self.raise("TypeError", "expected signals");
            };
            let len = self.objects[key].length.ok_or("expected signals")?;
            if len > 256 {
                return Err("signal limit".into());
            }
            let values = (0..len)
                .map(|k| self.property(key, &k.to_string()))
                .collect::<Vec<_>>();
            return self.host.invoke(None, "signalAny", &values);
        }
        if callee == Builtin("web:checkAbort") {
            let Host(id) = receiver else {
                return self.raise("TypeError", "invalid signal");
            };
            if self.host.get(id, "aborted")?.truth() {
                self.thrown = Some(self.host.get(id, "reason")?);
                return Err("aborted".into());
            }
            return Ok(Undefined);
        }
        if matches!(callee, Builtin("apply" | "call")) {
            let this = args.first().cloned().unwrap_or(Undefined);
            let values = if callee == Builtin("apply") {
                let mut out = vec![];
                match args.get(1) {
                    Some(Object(a)) => {
                        let count = self.objects[*a].length.unwrap_or_default();
                        if count > 65535 {
                            return Err("EngineError VM stack: too many arguments".into());
                        }
                        for n in 0..count {
                            out.push(self.property(*a, &n.to_string()))
                        }
                    }
                    Some(Undefined | Null) | None => {}
                    _ => return self.raise("TypeError", "expected array-like values"),
                }
                out
            } else {
                args.into_iter().skip(1).collect()
            };
            return self.call(receiver, values, this);
        }
        if callee == Builtin("web:responseClone") {
            let Host(id) = receiver else {
                return self.raise("TypeError", "invalid response");
            };
            return match self.host.invoke(Some(id), "responseClone", &args) {
                Ok(value) => Ok(value),
                Err(e) => self.raise("TypeError", &e),
            };
        }
        if callee == Builtin("web:paramsAll") {
            let Host(id) = receiver else {
                return Err("invalid parameter list".into());
            };
            let data = self.host.invoke(Some(id), "paramsAll", &args)?.text()?;
            let items = serde_json::from_str::<Vec<String>>(&data).map_err(|e| e.to_string())?;
            return Ok(self.list_value(items.into_iter().map(Text).collect()));
        }
        if callee == Builtin("web:languageList") {
            let Host(id) = receiver else {
                return Err("invalid navigator".into());
            };
            let text = self.host.invoke(Some(id), "languageList", &[])?.text()?;
            let arr = self.list_value(text.split(',').map(|s| Text(s.to_string())).collect());
            if let Object(key) = arr {
                self.objects[key].frozen = true
            }
            return Ok(arr);
        }
        if callee == Builtin("Object.isFrozen") {
            return Ok(Bool(match args.first() {
                Some(Object(i)) => self.objects[*i].frozen,
                Some(Host(_)) => false,
                _ => true,
            }));
        }
        if callee == Builtin("Object.defineProperty") {
            let Some([target, key, descriptor]) = args.get(0..3) else {
                return self.raise("TypeError", "missing property descriptor");
            };
            let key = key.text()?;
            let slot = match target {
                Host(id) => (None, *id, key.clone()),
                Object(id) if !self.objects[*id].frozen => (Some(*id), 0, key.clone()),
                _ => return self.raise("TypeError", "invalid property target"),
            };
            let Object(desc) = descriptor else {
                return self.raise("TypeError", "invalid descriptor");
            };
            let fields = &self.objects[*desc].fields;
            if fields.contains_key("get") {
                if fields.contains_key("value") || fields.contains_key("set") {
                    return self.raise("TypeError", "unsupported descriptor");
                }
                let getter = self.field(descriptor, "get");
                if getter != Undefined && !matches!(getter, Builtin(_) | Object(_)) {
                    return self.raise("TypeError", "getter not callable");
                }
                self.accessors.insert(slot, getter);
            } else {
                let value = self.field(descriptor, "value");
                self.accessors.remove(&slot);
                match target {
                    Object(i) => {
                        self.objects[*i].fields.insert(key, value);
                    }
                    Host(i) => self.host.set(*i, &key, value)?,
                    _ => unreachable!(),
                }
            }
            return Ok(target.clone());
        }
        if callee == Builtin("Object.freeze") {
            let value = args.first().cloned().unwrap_or(Undefined);
            if let Object(key) = value {
                self.objects[key].frozen = true
            }
            return Ok(value);
        }
        if let Object(id) = &callee {
            if let Some(action) = self.tasks.functions.get(id).cloned() {
                return self.resolver(action, args.first().cloned().unwrap_or(Undefined));
            }
        }
        if let Builtin(name) = callee {
            if let Some(op) = name.strip_prefix("Promise.") {
                return self.promise_method(op, receiver, args);
            }
        }
        if let Builtin(name) = callee {
            if name == "Date.now" {
                return Ok(Number(date::now()));
            }
            if name == "web:responseJson" {
                let Host(response) = receiver else {
                    return Err("invalid response".into());
                };
                let body = match self.host.invoke(Some(response), "consume", &[]) {
                    Ok(body) => body,
                    Err(e) => {
                        let p = self.pending();
                        self.settle(p, true, Text(e))?;
                        return Ok(Object(p));
                    }
                };
                let payload = body.text()?;
                let result = serde_json::from_str(&payload)
                    .map_err(|e| format!("SyntaxError: {e}"))
                    .and_then(|v| self.from_json(v, 0));
                let p = self.pending();
                self.settle(p, result.is_err(), result.unwrap_or_else(Text))?;
                return Ok(Object(p));
            }
            if name == "JSON.parse" {
                if args.len() != 1 {
                    return Err("JSON reviver unsupported".into());
                }
                let text = args[0].text()?;
                let data = serde_json::from_str(&text).map_err(|e| format!("SyntaxError: {e}"))?;
                return self.from_json(data, 0);
            }
            if name == "JSON.stringify" {
                if args.len() > 1 {
                    return Err("JSON formatting unsupported".into());
                }
                return self.stringify(args.first().unwrap_or(&Undefined));
            }
            if name.starts_with("web:") {
                let target = if let Host(i) = receiver {
                    Some(i)
                } else {
                    None
                };
                let mut args = args;
                if name == "web:addEventListener" && args.len() >= 3 {
                    if let Object(_) = args[2] {
                        let signal = self.field(&args[2], "signal");
                        let once = self.field(&args[2], "once");
                        let capture = self.field(&args[2], "capture");
                        args.truncate(2);
                        args.extend([capture, signal, once]);
                    }
                }
                let op = match name {
                    "web:fetchStart" => "fetch",
                    "web:requestStart" => "Request",
                    "web:decodeChunk" => "decode",
                    _ => &name[4..],
                };
                let result = match self.host.invoke(target, op, &args) {
                    Err(e) if e.starts_with("TypeError:") => return self.raise("TypeError", &e),
                    Err(e) if e.starts_with("NetworkError:") => {
                        return self.raise("NetworkError", &e)
                    }
                    value => value?,
                };
                while let Some((callback, receiver, values)) = self.host.next_immediate() {
                    if let Err(message) = self.call(callback, values, receiver) {
                        if self.thrown.is_none() {
                            return Err(message);
                        }
                        self.trace_exception("listener", &message);
                        self.thrown = None;
                    }
                }
                if let Host(id) = result {
                    if self.host.is_promise(id) {
                        let p = self.pending();
                        self.tasks.external.insert(id, p);
                        self.accept_settlements()?;
                        return Ok(Object(p));
                    }
                }
                return Ok(result);
            }
        }
        let Object(id) = callee else {
            return self.invoke_function(callee, args, receiver);
        };
        if id >= self.objects.len() {
            return Err("unknown function".into());
        }
        let script = self.objects[id].script.ok_or("TypeError: not callable")?;
        let previous = std::mem::replace(&mut self.program, script);
        let result = self.invoke_function(callee, args, receiver);
        self.program = previous;
        result
    }
    fn invoke_function(
        &mut self,
        callee: Value,
        args: Vec<Value>,
        receiver: Value,
    ) -> Result<Value> {
        if let Builtin(name) = callee {
            return builtin(name, &args);
        }
        let Object(id) = callee else {
            return Err("TypeError: not callable".into());
        };
        let (function, parent) = self.objects[id].closure.ok_or("TypeError: not callable")?;
        let generator = matches!(self.program.nodes[function], Node::AsyncGenerator(_));
        let asynchronous = generator || matches!(self.program.nodes[function], Node::Async(_));
        let function = if let Node::Async(inner) | Node::AsyncGenerator(inner) =
            self.program.nodes[function]
        {
            inner
        } else {
            function
        };
        let (Node::Function(params, _, body, _) | Node::Arrow(params, body)) =
            &self.program.nodes[function]
        else {
            unreachable!()
        };
        let env = self.scope(parent, true);
        if matches!(self.program.nodes[function], Node::Function(..)) {
            self.scopes[env].bindings.push(("this", receiver, true));
            if !params.contains(&"arguments")
                && self
                    .program
                    .nodes
                    .iter()
                    .any(|node| matches!(node, Node::Name("arguments")))
            {
                let arguments = self.list_value(args.clone());
                self.scopes[env]
                    .bindings
                    .push(("arguments", arguments, false));
            }
        }
        if let Node::Function(_, Some(name), _, _) = self.program.nodes[function] {
            let rest = self.list_value(args.get(params.len()..).unwrap_or_default().to_vec());
            self.scopes[env].bindings.push((name, rest, false));
        }
        for (i, key) in params.iter().enumerate() {
            self.scopes[env]
                .bindings
                .push((key, args.get(i).cloned().unwrap_or(Undefined), false));
        }
        if asynchronous {
            self.captures += 1;
            if generator {
                return Ok(self.async_generator(*body, env));
            }
            let name = self.property(id, "name");
            let target = self.pending();
            if let Text(name) = name {
                self.tasks.names.insert(target, name);
            }
            self.resume(AsyncRun::new(target, *body, env), None)?;
            return Ok(Object(target));
        }
        let before = self.captures;
        let result = self.eval(*body, env);
        if self.captures == before {
            self.scopes.truncate(env)
        }
        result?;
        Ok(self.returning.take().unwrap_or(Undefined))
    }

    fn eval(&mut self, id: Id, env: usize) -> Result<Value> {
        if self.depth >= 64 || self.fuel == 0 || self.scopes.len() + self.objects.len() > 200_000 {
            return Err("interpreter limit".into());
        }
        self.fuel -= 1;
        self.depth += 1;
        let result = if self.active.is_some() {
            self.eval_frame(id, env)
        } else {
            self.run(id, env)
        };
        self.depth -= 1;
        result
    }

    fn default_text(&self, id: usize) -> Result<Value> {
        let obj = &self.objects[id];
        if let Some(ms) = obj.date {
            return date::format(ms, false);
        }
        if let Some(value) = &obj.primitive {
            return Ok(Text(value.text()?));
        }
        if let Some((function, _)) = obj.closure {
            let program = obj.script.unwrap();
            let Node::Function(_, _, _, source) = &program.nodes[function] else {
                return Err("arrow source unsupported".into());
            };
            return Ok(Text(program.source[source.clone()].into()));
        }
        if let Some(length) = obj.length {
            if length > 100_000 {
                return Err("array operation limit".into());
            }
            let mut out = String::new();
            for i in 0..length {
                if i > 0 {
                    out.push(',')
                }
                let v = self.property(id, &i.to_string());
                if !matches!(v, Undefined | Null) {
                    out.push_str(&v.text()?)
                }
                if out.len() > 8 * 1024 * 1024 {
                    return Err("string limit".into());
                }
            }
            return Ok(Text(out));
        }
        Ok(Text("[object Object]".into()))
    }

    fn primitive(&mut self, value: Value) -> Result<Value> {
        let Object(id) = value else { return Ok(value) };
        for key in ["valueOf", "toString"] {
            match self.property(id, key) {
                Undefined if key == "valueOf" => {
                    if let Some(ms) = self.objects[id].date {
                        return Ok(Number(ms));
                    }
                    if let Some(v) = &self.objects[id].primitive {
                        return Ok(v.clone());
                    }
                }
                Undefined => return self.default_text(id),
                Object(i) if self.objects[i].closure.is_some() => {
                    let result = self.call(Object(i), vec![], value.clone())?;
                    if !matches!(result, Object(_) | Builtin(_)) {
                        return Ok(result);
                    }
                }
                _ => {}
            }
        }
        self.raise("TypeError", "object has no primitive value")
    }

    fn raise(&mut self, kind: &'static str, reason: &str) -> Result<Value> {
        let error = self.object(ObjectData {
            fields: IndexMap::from([
                ("name".into(), Text(kind.into())),
                ("message".into(), Text(reason.into())),
            ]),
            error: Some(kind),
            ..Default::default()
        });
        self.thrown = Some(error);
        Err(format!("{kind}: {reason}"))
    }

    fn instance_of(&mut self, object: Value, constructor: Value) -> Result<Value> {
        let target = match constructor {
            Builtin(name) => {
                if let Host(id) = object {
                    return Ok(Bool(self.host.host_instance(id, name)));
                }
                if name == "Array" {
                    return Ok(Bool(
                        matches!(object,Object(i) if self.objects[i].length.is_some()),
                    ));
                }
                if name == "Promise" {
                    return Ok(Bool(
                        matches!(object,Object(i) if self.tasks.promises.contains_key(&i)),
                    ));
                }
                return Ok(Bool(
                    matches!(object,Object(i) if self.objects[i].error.is_some_and(|kind|kind==name || name=="Error") || name=="Date"&&self.objects[i].date.is_some() || name=="Function"&&self.objects[i].closure.is_some()),
                ));
            }
            Object(i) if self.objects[i].closure.is_some() => self.property(i, "prototype"),
            _ => return self.raise("TypeError", "invalid instanceof target"),
        };
        let Object(mut i) = object else {
            return Ok(Bool(false));
        };
        let Object(target) = target else {
            return self.raise("TypeError", "invalid prototype");
        };
        while let Some(proto) = self.objects[i].prototype {
            if proto == target {
                return Ok(Bool(true));
            }
            i = proto;
        }
        Ok(Bool(false))
    }

    fn operate(&mut self, op: &str, a: Value, b: Value) -> Result<Value> {
        if op == "instanceof" {
            return self.instance_of(a, b);
        }
        if matches!(op, "===" | "!==")
            || (matches!(op, "==" | "!=")
                && (matches!(a, Null | Undefined)
                    || matches!(b, Null | Undefined)
                    || matches!((&a, &b), (Object(_), Object(_)))))
        {
            return binary(op, a, b);
        }
        let primitive = |vm: &mut Self, v: Value| -> Result<Value> {
            if matches!(op, "+" | "==" | "!=") {
                if let Object(i) = v {
                    if let Some(ms) = vm.objects[i].date {
                        return date::format(ms, false);
                    }
                }
            }
            vm.primitive(v)
        };
        let left = primitive(self, a)?;
        let right = primitive(self, b)?;
        binary(op, left, right)
    }

    fn run(&mut self, id: Id, env: usize) -> Result<Value> {
        use Node as N;
        let node = &self.program.nodes[id];
        Ok(match node {
            N::Yield(child) => return self.yield_value(*child, env),
            N::Iterate(kind, key, source, body, asynchronous) => {
                return self.iterate(*kind, key, *source, *body, *asynchronous, env)
            }
            N::Await(child) => return self.await_value(*child, env),
            N::Unpack(keys, init) => {
                let value = self.eval(*init, env)?;
                for &(key, name) in keys {
                    let v = match value {
                        Host(i) => self.host.get(i, key)?,
                        Object(i) => self.property(i, key),
                        _ => return self.raise("TypeError", "cannot destructure"),
                    };
                    self.scopes[env].bindings.push((name, v, true));
                }
                Undefined
            }
            N::Number(v) => Number(*v),
            N::Bool(b) => Bool(*b),
            N::Units(s) => Units(s.clone()),
            N::Template(parts) => {
                let mut units = Vec::new();
                for &part in parts {
                    let value = self.eval(part, env)?;
                    match self.primitive(value)? {
                        Units(raw) => units.extend(raw),
                        other => units.extend(other.text()?.encode_utf16()),
                    }
                    if units.len() > 8 * 1024 * 1024 {
                        return Err("template length limit".into());
                    }
                }
                String::from_utf16(&units).map_or(Units(units), Text)
            }
            N::Text(s) => Text(s.clone()),
            N::Null => Null,
            N::Name(name) => {
                if let Some((scope, slot)) = self.lookup(env, name) {
                    return Ok(self.binding(scope, slot));
                }
                if let Some(value) = self.host.global(name) {
                    return Ok(value);
                }
                match *name {
                    "undefined" => Undefined,
                    "NaN" => Number(f64::NAN),
                    "Infinity" => Number(f64::INFINITY),
                    "Error" => Builtin("Error"),
                    "ReferenceError" => Builtin("ReferenceError"),
                    "TypeError" => Builtin("TypeError"),
                    "RangeError" => Builtin("RangeError"),
                    "Function" if self.dynamic.is_some() => Builtin("Function"),
                    "Date" => Builtin("Date"),
                    "Object" => Builtin("Object"),
                    "eval" if self.dynamic.is_some() => Builtin("eval"),
                    "Number" => Builtin("Number"),
                    "String" => Builtin("String"),
                    "Boolean" => Builtin("Boolean"),
                    "JSON" => Builtin("JSON"),
                    "Math" => Builtin("Math"),
                    "Array" => Builtin("Array"),
                    "Promise" => Builtin("Promise"),
                    "queueMicrotask" => Builtin("Promise.queue"),
                    "isNaN" => Builtin("isNaN"),
                    "isFinite" => Builtin("isFinite"),
                    _ => return self.raise("ReferenceError", name),
                }
            }
            N::Function(..) | N::Arrow(..) | N::Async(..) | N::AsyncGenerator(..) => {
                self.captures += 1;
                let mut fields = IndexMap::new();
                if matches!(node, N::Function(..)) {
                    let proto = self.object(Default::default());
                    fields.insert("prototype".into(), proto);
                }
                self.object(ObjectData {
                    fields,
                    script: Some(self.program),
                    closure: Some((id, env)),
                    ..Default::default()
                })
            }
            N::Call(callee, args) | N::Construct(callee, args) => {
                let (function, receiver) = if let N::Member(base, key) = self.program.nodes[*callee]
                {
                    let receiver = self.eval(base, env)?;
                    let key = self.eval(key, env)?.text()?;
                    let func = match receiver {
                        Object(i)
                            if matches!(key.as_str(), "apply" | "call")
                                && self.objects[i].closure.is_some()
                                && self.property(i, &key) == Undefined =>
                        {
                            Builtin(if key == "apply" { "apply" } else { "call" })
                        }
                        Builtin(_) if matches!(key.as_str(), "apply" | "call") => {
                            Builtin(if key == "apply" { "apply" } else { "call" })
                        }
                        Object(i)
                            if self.objects[i].length.is_some()
                                && matches!(self.property(i, &key), Undefined)
                                && matches!(
                                    key.as_str(),
                                    "map"
                                        | "forEach"
                                        | "filter"
                                        | "join"
                                        | "push"
                                        | "pop"
                                        | "toString"
                                ) =>
                        {
                            let values = args
                                .iter()
                                .map(|&id| self.eval(id, env))
                                .collect::<Result<_>>()?;
                            return self.array_method(&key, i, values);
                        }
                        Text(ref text) => {
                            let values = args
                                .iter()
                                .map(|&id| self.eval(id, env))
                                .collect::<Result<Vec<_>>>()?;
                            let arg = values.first().unwrap_or(&Undefined);
                            return Ok(match key.as_str() {
                                "toUpperCase" => Text(text.to_uppercase()),
                                "toLowerCase" => Text(text.to_lowercase()),
                                "substr" => {
                                    let chars = text.chars().collect::<Vec<_>>();
                                    let offset = arg.number()? as isize;
                                    let start = if offset < 0 {
                                        chars.len().saturating_sub(offset.unsigned_abs())
                                    } else {
                                        offset as usize
                                    };
                                    let len = values.get(1).map_or(Ok(usize::MAX), |n| {
                                        n.number().map(|n| n as usize)
                                    })?;
                                    Text(chars.into_iter().skip(start).take(len).collect())
                                }
                                "trim" => Text(text.trim().to_owned()),
                                "includes" => Bool(text.contains(&arg.text()?)),
                                "startsWith" => Bool(text.starts_with(&arg.text()?)),
                                "endsWith" => Bool(text.ends_with(&arg.text()?)),
                                "split" => {
                                    let parts = match arg {
                                        Undefined => vec![text.clone()],
                                        Text(s) if s.is_empty() => text
                                            .chars()
                                            .take(100001)
                                            .map(|c| c.to_string())
                                            .collect(),
                                        _ => text
                                            .split(&arg.text()?)
                                            .take(100001)
                                            .map(String::from)
                                            .collect(),
                                    };
                                    if parts.len() > 100000 {
                                        return Err("array limit".into());
                                    }
                                    self.list_value(parts.into_iter().map(Text).collect())
                                }
                                _ => return Err(format!("unsupported String.{key}")),
                            });
                        }
                        Object(i)
                            if key == "toString" && matches!(self.property(i, &key), Undefined) =>
                        {
                            Builtin("toString")
                        }
                        Object(i)
                            if self.objects[i].date.is_some()
                                && self.property(i, &key) == Undefined =>
                        {
                            let t = self.objects[i].date.unwrap();
                            let values = args
                                .iter()
                                .map(|&id| self.eval(id, env))
                                .collect::<Result<Vec<_>>>()?;
                            return match key.as_str() {
                                "getTime" | "valueOf" => Ok(Number(t)),
                                "toISOString" => date::format(t, true),
                                "toString" => date::format(t, false),
                                "setTime" => {
                                    let ms =
                                        date::clip(values.first().unwrap_or(&Undefined).number()?);
                                    self.objects[i].date = Some(ms);
                                    Ok(Number(ms))
                                }
                                _ => Err(format!("unsupported date method {key}")),
                            };
                        }
                        Object(i) => self.read(&Place::Field(i, key))?,
                        Host(i) => self.get_js(Host(i), &key)?,
                        Builtin("Boolean") if key == "toString" => Builtin("toString"),
                        Builtin("new:AbortSignal") if key == "any" => Builtin("web:signalAny"),
                        Builtin("new:AbortSignal") if key == "abort" => Builtin("web:signalAbort"),
                        Builtin("new:AbortSignal") if key == "timeout" => {
                            Builtin("web:signalTimeout")
                        }
                        Builtin("new:Uint8Array") if key == "of" => Builtin("bytes.of"),
                        Builtin("new:URL") if key == "createObjectURL" => {
                            Builtin("web:createObjectURL")
                        }
                        Builtin("new:URL") if key == "revokeObjectURL" => {
                            Builtin("web:revokeObjectURL")
                        }
                        Builtin("Promise") if key == "prototype" => self.promise_prototype(),
                        Builtin("Promise") => Self::promise_static(&key),
                        Builtin("Object") if key == "defineProperty" => {
                            Builtin("Object.defineProperty")
                        }
                        Builtin("Object") if key == "isFrozen" => Builtin("Object.isFrozen"),
                        Builtin("Object") if key == "freeze" => Builtin("Object.freeze"),
                        Builtin("Array") if key == "from" => Builtin("Promise.arrayFrom"),
                        Builtin("JSON") => match key.as_str() {
                            "parse" => Builtin("JSON.parse"),
                            "stringify" => Builtin("JSON.stringify"),
                            _ => Undefined,
                        },
                        Builtin("new:MediaSource") if key == "isTypeSupported" => {
                            Builtin("web:supports")
                        }
                        Builtin("Date") if key == "now" => Builtin("Date.now"),
                        Builtin("Math") => match key.as_str() {
                            "floor" => Builtin("floor"),
                            "ceil" => Builtin("ceil"),
                            "abs" => Builtin("abs"),
                            "trunc" => Builtin("trunc"),
                            "sqrt" => Builtin("sqrt"),
                            "pow" => Builtin("pow"),
                            _ => return Err(format!("unsupported Math.{key}")),
                        },
                        _ => return Err("unsupported method call".into()),
                    };
                    (func, receiver)
                } else {
                    (self.eval(*callee, env)?, Undefined)
                };
                let mut values = Vec::with_capacity(args.len());
                for &id in args {
                    if let N::Spread(source) = self.program.nodes[id] {
                        let value = self.eval(source, env)?;
                        let len = match value {
                            Object(i) => self.objects[i].length.ok_or("invalid iterable")? as usize,
                            Host(i) => self.host.get(i, "length")?.number()? as usize,
                            _ => return self.raise("TypeError", "expected iterable"),
                        };
                        if values.len().saturating_add(len) > 65535 {
                            return Err("EngineError VM stack: argument limit".into());
                        }
                        for index in 0..len {
                            let key = index.to_string();
                            values.push(match value {
                                Object(i) => self.property(i, &key),
                                Host(i) => self.host.get(i, &key)?,
                                _ => unreachable!(),
                            });
                        }
                    } else {
                        values.push(self.eval(id, env)?)
                    }
                }
                if function == Builtin("String") {
                    if let Some(Host(i)) = values.first() {
                        let value = self.host.get(*i, "href")?;
                        if let Text(_) = value {
                            return Ok(value);
                        }
                    }
                }
                if function == Builtin("Function") {
                    let mut parts = values.iter().map(Value::text).collect::<Result<Vec<_>>>()?;
                    let body = parts.pop().unwrap_or_default();
                    let params = parts.join(",");
                    // Parse both halves independently before concatenation. A
                    // comment or delimiter cannot cross the parameter boundary.
                    let store = self.dynamic.ok_or("dynamic code disabled")?;
                    let header = store.compile(format!("(function({params}\n){{}})"))?;
                    let N::Block(header_items) = &header.nodes[header.root] else {
                        unreachable!()
                    };
                    if header_items.len() != 1
                        || !matches!(header.nodes[header_items[0]], N::Function(..))
                    {
                        return Err("bad parameters".into());
                    }
                    let function =
                        store.compile(format!("(function({params}\n){{\n{body}\n}})"))?;
                    let N::Block(items) = &function.nodes[function.root] else {
                        unreachable!()
                    };
                    if items.len() != 1 || !matches!(function.nodes[items[0]], N::Function(..)) {
                        return Err("invalid function body".into());
                    }
                    let old = std::mem::replace(&mut self.program, function);
                    let result = self.eval(items[0], 0);
                    self.program = old;
                    return result;
                }
                if function == Builtin("Date") {
                    if !matches!(node, N::Construct(..)) {
                        return date::format(date::now(), false);
                    }
                    let ms = match values.as_slice() {
                        [] => date::now(),
                        [Object(i)] if self.objects[*i].date.is_some() => {
                            self.objects[*i].date.unwrap()
                        }
                        [v] => match self.primitive(v.clone())? {
                            Text(_) => return Err("string date parsing unsupported".into()),
                            n => date::clip(n.number()?),
                        },
                        _ => return Err("multi-argument Date unsupported".into()),
                    };
                    return Ok(self.object(ObjectData {
                        date: Some(ms),
                        ..Default::default()
                    }));
                }
                if matches!(function, Builtin("eval")) && matches!(node, N::Call(..)) {
                    let input = values.first().cloned().unwrap_or(Undefined);
                    let Text(src) = input else { return Ok(input) };
                    let code = self.dynamic.ok_or("dynamic code disabled")?.compile(src)?;
                    let scope = if matches!(self.program.nodes[*callee], N::Name("eval")) {
                        env
                    } else {
                        0
                    };
                    let previous = std::mem::replace(&mut self.program, code);
                    let result = self.eval(code.root, scope);
                    self.program = previous;
                    return result;
                }
                if let (Builtin("toString"), Object(i)) = (&function, &receiver) {
                    return self.default_text(*i);
                }
                if matches!(node, N::Construct(..)) {
                    match function {
                        Builtin("new:Blob") => {
                            let mut parts =
                                vec![self.field(values.get(1).unwrap_or(&Undefined), "type")];
                            if parts[0] == Undefined {
                                parts[0] = Text(String::new())
                            }
                            if let Some(Object(i)) = values.first() {
                                let len = self.objects[*i]
                                    .length
                                    .ok_or("expected an array of parts")?;
                                if len > 1024 {
                                    return Err("Blob part limit".into());
                                }
                                for n in 0..len {
                                    parts.push(self.property(*i, &n.to_string()))
                                }
                            } else if !matches!(values.first(), None | Some(Undefined)) {
                                return self.raise("TypeError", "expected Blob parts");
                            }
                            return self.host.invoke(None, "Blob", &parts);
                        }
                        Builtin("new:TextDecoder" | "new:TextDecoderStream") => {
                            let init = values.get(1).unwrap_or(&Undefined);
                            let name = if function == Builtin("new:TextDecoder") {
                                "TextDecoder"
                            } else {
                                "TextDecoderStream"
                            };
                            let label = values.first().cloned().unwrap_or(Undefined);
                            return self.host.invoke(
                                None,
                                name,
                                &[
                                    label,
                                    self.field(init, "fatal"),
                                    self.field(init, "ignoreBOM"),
                                ],
                            );
                        }
                        Builtin("new:ReadableStream") => {
                            let source = values.first().cloned().unwrap_or(Undefined);
                            let stream = self.host.invoke(None, "ReadableStream", &[])?;
                            let Host(id) = stream else {
                                return self.raise("TypeError", "expected stream");
                            };
                            let controller = self.host.invoke(Some(id), "controller", &[])?;
                            let start = self.field(&source, "start");
                            if start != Undefined {
                                self.call(start, vec![controller], source)?;
                            }
                            return Ok(stream);
                        }
                        _ => {}
                    }
                }
                if function == Builtin("new:Uint8Array") && !matches!(node, N::Construct(..)) {
                    return self.raise("TypeError", "Uint8Array requires new");
                }
                if function == Builtin("new:Uint8Array") && matches!(node, N::Construct(..)) {
                    if let Some(Object(id)) = values.first() {
                        let len = self.objects[*id].length.ok_or("invalid byte array")?;
                        if len > 100000 {
                            return Err("byte array limit".into());
                        }
                        let bytes = (0..len)
                            .map(|k| {
                                self.property(*id, &k.to_string())
                                    .number()
                                    .map(|n| n.trunc().rem_euclid(256.) as u8)
                            })
                            .collect::<Result<Vec<_>>>()?;
                        return self.host.invoke(
                            None,
                            "bytes",
                            &[Text(bytes.into_iter().map(char::from).collect())],
                        );
                    }
                }
                if function == Builtin("new:Response") && matches!(node, N::Construct(..)) {
                    let body = values.first().cloned().unwrap_or(Null);
                    let init = values.get(1).unwrap_or(&Undefined);
                    let mut fields = vec![];
                    if let Object(key) = self.field(init, "headers") {
                        if let Some(len) = self.objects[key].length {
                            if len > 64 {
                                return self.raise("TypeError", "too many headers");
                            }
                            for index in 0..len {
                                let field = self.property(key, &index.to_string());
                                fields.push((
                                    self.field(&field, "0").text()?,
                                    self.field(&field, "1").text()?,
                                ))
                            }
                        } else {
                            for (name, value) in &self.objects[key].fields {
                                fields.push((name.clone(), value.text()?))
                            }
                        }
                    }
                    let fields = serde_json::to_string(&fields).map_err(|e| e.to_string())?;
                    return self.host.invoke(
                        None,
                        "Response",
                        &[body, self.field(init, "status"), Text(fields)],
                    );
                }
                if let Builtin(name) = function {
                    if let Some(operation) = name.strip_prefix("new:") {
                        if !matches!(node, N::Construct(..)) {
                            return self.raise("TypeError", "constructor requires new");
                        }
                        if operation == "Request" {
                            return self.call(Builtin("web:request"), values, Undefined);
                        }
                        return self.host.invoke(None, operation, &values);
                    }
                }
                if let Builtin(name @ ("RangeError" | "TypeError" | "ReferenceError" | "Error")) =
                    function
                {
                    let message = if let Some(v) = values.first() {
                        v.text()?
                    } else {
                        String::new()
                    };
                    return Ok(self.object(ObjectData {
                        fields: IndexMap::from([
                            ("name".into(), Text(name.into())),
                            ("message".into(), Text(message)),
                        ]),
                        error: Some(name),
                        ..Default::default()
                    }));
                }
                if function == Builtin("Promise") {
                    if !matches!(node, N::Construct(..)) {
                        return self.raise("TypeError", "Promise requires new");
                    }
                    return self.construct_promise(values);
                }
                if function == Builtin("Array") {
                    if let [Number(size)] = values.as_slice() {
                        if !size.is_finite()
                            || *size < 0.
                            || *size > u32::MAX as f64
                            || size.fract() != 0.
                        {
                            return self.raise("TypeError", "bad array length");
                        }
                        return Ok(self.object(ObjectData {
                            length: Some(*size as u32),
                            ..Default::default()
                        }));
                    }
                    return Ok(self.list_value(values));
                }
                if function == Builtin("Object") {
                    return match values.first() {
                        Some(o @ Object(_)) => Ok(o.clone()),
                        None | Some(Undefined | Null) => Ok(self.object(Default::default())),
                        Some(v) => Ok(self.object(ObjectData {
                            primitive: Some(v.clone()),
                            ..Default::default()
                        })),
                    };
                }
                if matches!(node, N::Construct(..)) {
                    if let Builtin(name @ ("Number" | "String" | "Boolean")) = function {
                        let primitive = builtin(name, &values)?;
                        return Ok(self.object(ObjectData {
                            primitive: Some(primitive),
                            ..Default::default()
                        }));
                    }
                    if matches!(function, Builtin(_)) {
                        return Err("not a constructor".into());
                    }
                    if let Object(i) = function {
                        if self.objects[i].closure.is_some_and(|(id, _)| {
                            matches!(self.objects[i].script.unwrap().nodes[id], N::Arrow(..))
                        }) {
                            return Err("arrow is not a constructor".into());
                        }
                    }
                    let prototype = match function {
                        Object(i) => match self.property(i, "prototype") {
                            Object(proto) => Some(proto),
                            _ => None,
                        },
                        _ => None,
                    };
                    let obj = self.object(ObjectData {
                        prototype,
                        ..Default::default()
                    });
                    let result = self.call(function, values, obj.clone())?;
                    if matches!(result, Object(_) | Builtin(_)) {
                        result
                    } else {
                        obj
                    }
                } else {
                    self.call(function, values, receiver)?
                }
            }
            N::Member(base, key) => {
                let obj = self.eval(*base, env)?;
                let key = self.eval(*key, env)?.text()?;
                match obj {
                    Object(i) => self.read(&Place::Field(i, key))?,
                    Host(i) => {
                        let value = self.get_js(Host(i), &key)?;
                        if value == Builtin("web:languageList") {
                            return self.call(value, vec![], Host(i));
                        }
                        value
                    }
                    Units(v) if key == "length" => Number(v.len() as f64),
                    Units(v) => {
                        key.parse::<usize>()
                            .ok()
                            .and_then(|i| v.get(i))
                            .map_or(Undefined, |&u| {
                                char::from_u32(u as u32)
                                    .map_or(Units(vec![u]), |c| Text(c.to_string()))
                            })
                    }
                    Text(s) if key == "length" => Number(s.encode_utf16().count() as f64),
                    Text(s) => match key
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| s.encode_utf16().nth(i))
                    {
                        None => Undefined,
                        Some(unit) => String::from_utf16(&[unit]).map_or(Units(vec![unit]), Text),
                    },
                    Builtin("Promise") if key == "prototype" => self.promise_prototype(),
                    Builtin("Promise") => Self::promise_static(&key),
                    Builtin("Number") => Number(match key.as_str() {
                        "NaN" => f64::NAN,
                        "POSITIVE_INFINITY" => f64::INFINITY,
                        "NEGATIVE_INFINITY" => f64::NEG_INFINITY,
                        "MAX_VALUE" => f64::MAX,
                        "MIN_VALUE" => f64::from_bits(1),
                        _ => return Err(format!("unsupported Number.{key}")),
                    }),
                    _ => return Err(format!("unsupported property {key}")),
                }
            }
            N::Spread(_) => return Err("unexpected spread".into()),
            N::Array(values) => {
                if values
                    .iter()
                    .any(|&v| matches!(self.program.nodes[v], N::Spread(_)))
                {
                    let mut items = Vec::new();
                    for &id in values {
                        if let N::Spread(base) = self.program.nodes[id] {
                            let source = self.eval(base, env)?;
                            let len = match source {
                                Object(i) => self.objects[i].length.ok_or("not iterable")? as usize,
                                Host(i) => self.host.get(i, "length")?.number()? as usize,
                                Text(ref s) => {
                                    items.extend(s.chars().map(|c| Text(c.to_string())));
                                    continue;
                                }
                                _ => return self.raise("TypeError", "not iterable"),
                            };
                            if items.len().saturating_add(len) > 100000 {
                                return Err("spread limit".into());
                            }
                            for k in 0..len {
                                let key = k.to_string();
                                items.push(match source {
                                    Object(i) => self.property(i, &key),
                                    Host(i) => self.host.get(i, &key)?,
                                    _ => unreachable!(),
                                });
                            }
                        } else {
                            items.push(self.eval(id, env)?)
                        }
                    }
                    return Ok(self.list_value(items));
                }

                let mut obj = ObjectData {
                    length: Some(values.len() as u32),
                    ..Default::default()
                };
                for (i, &v) in values.iter().enumerate() {
                    obj.fields.insert(i.to_string(), self.eval(v, env)?);
                }
                self.object(obj)
            }
            N::Getter(..) => return Err("unexpected getter outside object".into()),
            N::Object(pairs) => {
                let mut obj = ObjectData::default();
                let mut accessors = vec![];
                for (key, value) in pairs {
                    if let N::Getter(function) = self.program.nodes[*value] {
                        accessors.push((key.clone(), self.eval(function, env)?));
                    } else {
                        obj.fields.insert(key.clone(), self.eval(*value, env)?);
                    }
                }
                let obj = self.object(obj);
                if let Object(id) = obj {
                    for (key, handler) in accessors {
                        self.accessors.insert((Some(id), 0, key), handler);
                    }
                }
                obj
            }
            N::Assign(op, target, rhs) => {
                // Classic, non-strict script assignment can create a global.
                // Evaluate the RHS before creating the binding (x = x must throw).
                if let ("=", N::Name(name)) = (*op, &self.program.nodes[*target]) {
                    if self.lookup(env, name).is_none() {
                        let value = self.eval(*rhs, env)?;
                        if let Some((scope, slot)) = self.lookup(env, name) {
                            return self.write(Place::Binding(scope, slot), value);
                        }
                        self.scopes[0].bindings.push((name, value.clone(), false));
                        return Ok(value);
                    }
                }
                let place = self.place(*target, env)?;
                let val = if *op == "=" {
                    self.eval(*rhs, env)?
                } else {
                    let old = self.read(&place)?;
                    let right = self.eval(*rhs, env)?;
                    self.operate(&op[..1], old, right)?
                };
                self.write(place, val)?
            }
            N::Update(target, change, prefix) => {
                let place = self.place(*target, env)?;
                let old = self.read(&place)?.number()?;
                let new = self.write(place, Number(old + change))?;
                if *prefix {
                    new
                } else {
                    Number(old)
                }
            }
            N::Binary(op, left, right) => {
                let a = self.eval(*left, env)?;
                // Skip generic coercion and object checks for arithmetic on
                // two primitive numbers. Evaluate operands exactly once.
                if let Number(x) = a {
                    if !matches!(*op, "&&" | "||") {
                        let b = self.eval(*right, env)?;
                        if let Number(y) = b {
                            return Ok(match *op {
                                "+" => Number(x + y),
                                "-" => Number(x - y),
                                "*" => Number(x * y),
                                "/" => Number(x / y),
                                "%" => Number(x % y),
                                "<" => Bool(x < y),
                                ">" => Bool(x > y),
                                "<=" => Bool(x <= y),
                                ">=" => Bool(x >= y),
                                "===" | "==" => Bool(x == y),
                                "!==" | "!=" => Bool(x != y),
                                _ => binary(op, a, b)?,
                            });
                        }
                        return self.operate(op, a, b);
                    }
                }
                match *op {
                    "&&" if !a.truth() => a,
                    "||" if a.truth() => a,
                    "&&" | "||" => self.eval(*right, env)?,
                    _ => {
                        let b = self.eval(*right, env)?;
                        self.operate(op, a, b)?
                    }
                }
            }
            N::Unary(op, arg) => {
                let v = match self.eval(*arg, env) {
                    Err(e)
                        if *op == "typeof"
                            && matches!(self.program.nodes[*arg], N::Name(_))
                            && e.starts_with("ReferenceError:") =>
                    {
                        self.thrown = None;
                        Undefined
                    }
                    x => x?,
                };
                let v = if matches!(*op, "+" | "-" | "~") {
                    self.primitive(v)?
                } else {
                    v
                };
                match *op {
                    "!" => Bool(!v.truth()),
                    "+" => Number(v.number()?),
                    "-" => Number(-v.number()?),
                    "void" => Undefined,
                    "~" => binary("^", v, Number(-1.))?,
                    "typeof" => Text(
                        match v {
                            Undefined => "undefined",
                            Number(_) => "number",
                            Bool(_) => "boolean",
                            Text(_) | Units(_) => "string",
                            Builtin(_) => "function",
                            Object(i) if self.objects[i].closure.is_some() => "function",
                            _ => "object",
                        }
                        .into(),
                    ),
                    _ => unreachable!(),
                }
            }
            N::Conditional(test, yes, no) => {
                let branch = if self.eval(*test, env)?.truth() {
                    yes
                } else {
                    no
                };
                self.eval(*branch, env)?
            }
            N::If(test, yes, no) => {
                if self.eval(*test, env)?.truth() {
                    self.eval(*yes, env)?
                } else if let Some(other) = no {
                    self.eval(*other, env)?
                } else {
                    Undefined
                }
            }
            N::Loop(init, test, next, body) => {
                let mut scope = self.frame_scope(env);
                let mut captured = self.captures;
                if self.frame_pc() == 0 {
                    if let Some(i) = init {
                        self.eval(*i, scope)?;
                    }
                    self.frame_step(1);
                }
                if let Some(test) = test {
                    if self.numeric_loop(scope, *test, *body, *next)? {
                        if self.captures == captured {
                            self.scopes.truncate(scope)
                        }
                        return Ok(Undefined);
                    }
                }
                let per_iteration =
                    init.is_some_and(|i| matches!(self.program.nodes[i], N::Declare("let", _)));
                loop {
                    if self.frame_pc() <= 1 {
                        if let Some(t) = test {
                            if !self.eval(*t, scope)?.truth() {
                                break;
                            }
                        }
                        self.frame_step(2);
                    }
                    if self.frame_pc() <= 2 {
                        self.eval(*body, scope)?;
                        if self.returning.is_some() {
                            break;
                        }
                        if per_iteration && self.captures != captured {
                            // A closure may still refer to the pre-update loop variable.
                            let bindings = self.scopes[scope].bindings.clone();
                            scope = self.scope(env, false);
                            self.scopes[scope].bindings = bindings;
                            captured = self.captures;
                        }
                        if let Some(a) = &mut self.active {
                            a.current().scope = Some(scope)
                        }
                        self.frame_step(3);
                    }
                    if let Some(n) = next {
                        self.eval(*n, scope)?;
                    }
                    self.frame_step(1);
                }
                if self.captures == captured && scope + 1 == self.scopes.len() {
                    self.scopes.truncate(scope)
                }
                Undefined
            }
            N::Declare(kind, vars) => {
                let mut scope = env;
                if *kind == "var" {
                    while !self.scopes[scope].function {
                        scope = self.scopes[scope].parent.unwrap()
                    }
                }
                for (index, &(name, initializer)) in vars.iter().enumerate().skip(self.frame_pc()) {
                    self.frame_step(index);
                    let value = if let Some(i) = initializer {
                        self.eval(i, env)?
                    } else {
                        Undefined
                    };
                    if *kind == "function" {
                        if let Object(f) = value {
                            self.objects[f]
                                .fields
                                .insert("name".into(), Text(name.into()));
                        }
                    }
                    let bindings = &mut self.scopes[scope].bindings;
                    if let Some(binding) = bindings.iter_mut().find(|b| b.0 == name) {
                        if *kind != "var" {
                            return Err(format!("duplicate binding {name}"));
                        }
                        if initializer.is_none() {
                            continue;
                        }
                        if binding.2 {
                            return Err("constant binding".into());
                        }
                        binding.1 = value;
                    } else {
                        bindings.push((name, value, *kind == "const"));
                    }
                }
                Undefined
            }
            N::Block(items) => {
                // Blocks with no lexical declarations can reuse the parent.
                let local = items.iter().any(|&item| {
                    matches!(
                        self.program.nodes[item],
                        N::Declare("let" | "const" | "function", _)
                    )
                });
                let scope = if id == self.program.root || !local {
                    env
                } else {
                    self.frame_scope(env)
                };
                let captured = self.captures;
                let start = self.frame_pc();
                for &item in items.iter().take(if start == 0 { items.len() } else { 0 }) {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        self.eval(item, scope)?;
                    }
                }
                let mut last = Undefined;
                for (index, &item) in items.iter().enumerate().skip(start) {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        continue;
                    }
                    self.frame_step(index);
                    let value = self.eval(item, scope)?;
                    if !matches!(self.program.nodes[item], N::Declare(..) | N::Empty) {
                        last = value;
                    }
                    if self.returning.is_some() {
                        break;
                    }
                }
                if scope != env && captured == self.captures {
                    self.scopes.truncate(scope)
                }
                last
            }
            N::Return(arg) => {
                self.returning = Some(if let Some(e) = arg {
                    self.eval(*e, env)?
                } else {
                    Undefined
                });
                Undefined
            }
            N::Throw(e) => {
                let value = self.eval(*e, env)?;
                self.thrown = Some(value);
                return Err("uncaught JavaScript exception".into());
            }
            N::Try(body, handler, cleanup) => {
                let mut result = if self.frame_pc() == 0 {
                    self.eval(*body, env)
                } else {
                    Ok(Undefined)
                };
                // Engine limits and unsupported features cannot be caught by JS.
                if result.is_err() && self.thrown.is_none() {
                    return result;
                }
                if let (Some((name, block)), Some(exception)) = (handler, self.thrown.clone()) {
                    let scope = self.frame_scope(env);
                    self.scopes[scope].bindings.push((name, exception, false));
                    self.frame_step(1);
                    self.thrown = None;
                    result = self.eval(*block, scope);
                    if result.is_err() && self.thrown.is_none() {
                        return result;
                    }
                } else if self.frame_pc() == 1 {
                    if let Some((_, block)) = handler {
                        let scope = self.frame_scope(env);
                        result = self.eval(*block, scope);
                        if result.is_err() && self.thrown.is_none() {
                            return result;
                        }
                    }
                }
                if let Some(block) = cleanup {
                    let (thrown, returning) = if self.frame_pc() == 2 {
                        self.active
                            .as_mut()
                            .unwrap()
                            .current()
                            .completion
                            .take()
                            .ok_or("missing finally completion")?
                    } else {
                        let prior = (self.thrown.take(), self.returning.take());
                        self.frame_step(2);
                        if let Some(run) = &mut self.active {
                            run.current().completion = Some(prior.clone())
                        }
                        prior
                    };
                    self.eval(*block, env)?;
                    if self.returning.is_some() {
                        return Ok(Undefined);
                    }
                    self.returning = returning;
                    self.thrown = thrown;
                    if self.thrown.is_some() && result.is_ok() {
                        return Err("uncaught exception".into());
                    }
                }
                result?
            }
            N::Empty => Undefined,
        })
    }
}
