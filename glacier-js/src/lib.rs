//! JavaScript interpreter for classic scripts and modules. Each realm owns its arena.
mod class;
mod collections;
mod date;
mod intl;
mod json;
mod lexer;
mod modules;
mod numeric;
mod parser;
mod promise;
use promise::{AsyncRun, Tasks};
mod strings;
mod value;
use indexmap::IndexMap;
use parser::{Id, Node};
use std::collections::HashMap;
pub use value::Value;
use value::{binary, builtin};
use Value::*;
// Budgets count retained syntax. Cold bodies are charged again on first
// compilation and use a separate per-document cache.
pub const DOCUMENT_NODES: usize = 2_200_000;
pub const SCRIPT_NODES: usize = 1_250_000;
pub fn document_node_limit(bytes: usize, total: usize) -> usize {
    (DOCUMENT_NODES.saturating_mul(bytes) / total.max(1) + 256).min(SCRIPT_NODES)
}
pub type Result<T> = std::result::Result<T, String>;
pub use parser::{parse, parse_limited, parse_module, Program};
/// Host handles are opaque and indexed by the embedding document. Only the
/// host may create one. Ordinary JS objects cannot forge a DOM reference.
pub trait Host {
    /// Embedders that know their thread stack bounds can check actual
    /// headroom instead of relying on the conservative frame estimate.
    fn stack_headroom(&self) -> Option<usize> {
        None
    }
    fn window_handle(&self) -> Option<u32> {
        None
    }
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
    fn keys(&self, _id: u32) -> Result<Vec<String>> {
        Ok(vec![])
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
struct ModuleSlots {
    uninitialized: std::collections::HashSet<usize>,
    imports: HashMap<usize, (usize, usize)>,
}

#[derive(Default)]
struct Scope<'a> {
    // Only module roots need live imports and temporal dead zone state.
    module: Option<Box<ModuleSlots>>,
    var_slots: Option<Box<HashMap<&'a str, usize>>>,
    parent: Option<usize>,
    strict: bool,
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
    // Only boxed primitive wrappers need the payload. Ordinary objects keep one pointer.
    primitive: Option<Box<Value>>,
    length: Option<u32>,
    prototype: Option<usize>,
    null_prototype: bool,
    constructor_prototype: bool,
    error: Option<&'static str>,
    sealed: bool,
    frozen: bool,
}

#[derive(Clone, Default)]
pub struct ModuleRecord(usize, Exports);
impl ModuleRecord {
    pub fn exports(&self) -> Exports {
        self.1.clone()
    }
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
    bodies: Vec<std::cell::OnceCell<Box<Program<'a>>>>,
}
impl Default for CodeStore<'_> {
    fn default() -> Self {
        Self {
            slots: (0..128).map(|_| Default::default()).collect(),
            bytes: Default::default(),
            bodies: (0..8192).map(|_| Default::default()).collect(),
        }
    }
}
impl<'a> CodeStore<'a> {
    fn compile(&'a self, src: String) -> Result<&'a Program<'a>> {
        self.compile_source(src, false)
    }
    fn compile_source(&'a self, src: String, module: bool) -> Result<&'a Program<'a>> {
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
            .set(if module {
                parse_module(source.get().unwrap(), 120_000)?
            } else {
                parse_limited(source.get().unwrap(), 40_000)?
            })
            .map_err(|_| "program slot busy")?;
        Ok(syntax.get().unwrap())
    }
}

pub struct Vm<'a, H> {
    pub dynamic: Option<&'a CodeStore<'a>>,
    pub host: H,
    program: &'a Program<'a>,
    error_protos: HashMap<&'static str, usize>,
    collections: HashMap<usize, collections::Collection>,
    collection_prototypes: HashMap<&'static str, usize>,
    collators: HashMap<usize, intl::Comparison>,
    array_iterators: HashMap<usize, (usize, u32, &'static str)>,
    collection_iterators: HashMap<usize, (usize, usize, &'static str)>,
    native_slots: HashMap<&'static str, usize>,
    native_names: HashMap<usize, &'static str>,
    bound: HashMap<usize, (Value, Value, Vec<Value>)>,
    random_keys: std::hash::RandomState,
    random_sequence: u64,
    object_proto: Option<usize>,
    window_vars: std::collections::HashSet<&'a str>,
    scopes: Vec<Scope<'a>>,
    native_setters: HashMap<(u32, String), Value>,
    setters: HashMap<(usize, String), Value>,
    objects: Vec<ObjectData<'a>>,
    tasks: Tasks<'a>,
    loader: modules::Loader<'a>,
    registry: HashMap<String, usize>,
    symbols: Vec<Option<String>>,
    namespaces: HashMap<usize, HashMap<String, (usize, usize)>>,
    regexes: HashMap<usize, regress::Regex>,
    classes: HashMap<usize, class::Definition<'a>>,
    accessors: HashMap<(Option<usize>, u32, String), Value>,
    active: Option<AsyncRun>,
    fuel: usize,
    compiled_nodes: usize,
    compiled: HashMap<(usize, Id), &'a Program<'a>>,
    depth: usize,
    captures: usize,
    returning: Option<Value>,
    jump: Option<(bool, Option<&'a str>)>,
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
            native_setters: Default::default(),
            setters: Default::default(),
            program,
            host,
            error_protos: Default::default(),
            collections: Default::default(),
            collection_prototypes: Default::default(),
            collators: Default::default(),
            array_iterators: Default::default(),
            collection_iterators: Default::default(),
            native_slots: Default::default(),
            native_names: Default::default(),
            bound: Default::default(),
            random_keys: Default::default(),
            random_sequence: 0,
            object_proto: None,
            window_vars: Default::default(),
            scopes: vec![Scope {
                function: true,
                ..Default::default()
            }],
            objects: vec![],
            accessors: Default::default(),
            tasks: Tasks::default(),
            loader: Default::default(),
            registry: Default::default(),
            symbols: vec![
                Some("Symbol.iterator".into()),
                Some("Symbol.species".into()),
                Some("Symbol.asyncIterator".into()),
                Some("Symbol.toStringTag".into()),
            ],
            namespaces: Default::default(),
            regexes: Default::default(),
            classes: Default::default(),
            active: None,
            fuel: 20_000_000,
            compiled_nodes: 0,
            compiled: Default::default(),
            depth: 0,
            captures: 0,
            returning: None,
            jump: None,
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
        let record = self.instantiate_module(program, url)?;
        self.evaluate_module(record, program, url, deps)
    }
    /// Reserve export cells before visiting dependencies so a back edge
    /// sees the same live cells as a forward import.
    pub fn instantiate_module(
        &mut self,
        program: &'a Program<'a>,
        url: &str,
    ) -> Result<ModuleRecord> {
        let env = self.scope(0, true);
        self.scopes[env].strict = true;
        let meta = self.object(ObjectData {
            fields: IndexMap::from([("url".into(), Text(url.into()))]),
            ..Default::default()
        });
        self.scopes[env]
            .bindings
            .extend([("import.meta", meta, true), ("this", Undefined, true)]);
        self.scopes[env].module = Some(Box::default());
        self.program = program;
        let Node::Block(items) = &program.nodes[program.root] else {
            return Err("invalid module body".into());
        };
        for &item in items {
            if let Node::Declare(kind, vars) = &program.nodes[item] {
                if *kind == "function" {
                    self.eval(item, env)?;
                    continue;
                }
                for &(name, _) in vars {
                    let scope = &mut self.scopes[env];
                    if *kind != "var" {
                        scope
                            .module
                            .as_mut()
                            .unwrap()
                            .uninitialized
                            .insert(scope.bindings.len());
                    }
                    scope.bindings.push((name, Undefined, *kind == "const"));
                }
            }
        }
        let mut exports = HashMap::new();
        for request in &program.imports {
            for &(_, alias) in &request.names {
                let scope = &mut self.scopes[env];
                let slot = scope.bindings.len();
                if request.reexport {
                    if exports.insert(alias.into(), (env, slot)).is_some() {
                        return Err("duplicate export".into());
                    }
                    scope.bindings.push(("*reexport*", Undefined, true));
                } else {
                    scope.bindings.push((alias, Undefined, true));
                }
                scope.module.as_mut().unwrap().uninitialized.insert(slot);
            }
        }
        for &(name, alias) in &program.exports {
            let location = self
                .lookup(env, name)
                .filter(|(index, _)| *index == env)
                .ok_or("missing local export")?;
            if exports.insert(alias.into(), location).is_some() {
                return Err("duplicate export".into());
            }
        }
        Ok(ModuleRecord(env, Exports(exports, None)))
    }
    pub fn evaluate_module(
        &mut self,
        record: ModuleRecord,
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
        let ModuleRecord(env, Exports(exports, _)) = record;
        let count: usize = program.imports.iter().map(|r| r.names.len()).sum();
        let mut slot = self.scopes[env].bindings.len() - count;
        for (request, module) in program.imports.iter().zip(deps) {
            for &(name, _) in &request.names {
                if name == "*" {
                    let value = self.namespace_object(module);
                    self.scopes[env].bindings[slot].1 = value;
                } else {
                    let location = *module
                        .0
                        .get(name)
                        .ok_or_else(|| format!("missing export {name}"))?;
                    self.scopes[env]
                        .module
                        .as_mut()
                        .unwrap()
                        .imports
                        .insert(slot, location);
                }
                self.scopes[env]
                    .module
                    .as_mut()
                    .unwrap()
                    .uninitialized
                    .remove(&slot);
                slot += 1;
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
        let bindings = Exports(exports, pending);
        self.loader
            .ready
            .entry(url.to_owned())
            .or_insert_with(|| bindings.clone());
        Ok(bindings)
    }

    fn resolve_slot(&self, mut env: usize, mut index: usize) -> Option<(usize, usize)> {
        for _ in 0..=self.scopes.len() {
            let Some(scope) = &self.scopes[env].module else {
                return Some((env, index));
            };
            if scope.uninitialized.contains(&index) {
                return None;
            }
            match scope.imports.get(&index) {
                Some(&next) => (env, index) = next,
                None => return Some((env, index)),
            }
        }
        None
    }
    fn binding(&self, scope: usize, slot: usize) -> Value {
        self.resolve_slot(scope, slot)
            .map_or(Undefined, |(i, k)| self.scopes[i].bindings[k].1.clone())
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

    fn array_step(&mut self, name: &str, receiver: Value) -> Result<Value> {
        if name == "Array.iterator" {
            return Ok(receiver);
        }
        {
            let Object(i) = receiver else {
                return self.raise("TypeError", "expected iterator");
            };
            let Some((id, pos, op)) = self.array_iterators.get_mut(&i) else {
                return self.raise("TypeError", "expected iterator");
            };
            let (id, index, op) = (*id, *pos, *op);
            if index >= self.objects[id].length.unwrap_or_default() {
                *pos = u32::MAX;
                return Ok(self.iterator_result(Undefined, true));
            }
            *pos += 1;
            let key = Number(index as f64);
            let value = if op == "keys" {
                key
            } else {
                let val = self.get_js(Object(id), &index.to_string())?;
                if op == "entries" {
                    self.list_value(vec![key, val])
                } else {
                    val
                }
            };
            return Ok(self.iterator_result(value, false));
        }
    }
    fn array_method(&mut self, operation: &str, id: usize, args: Vec<Value>) -> Result<Value> {
        let length = self.objects[id].length.ok_or("expected array")?;
        if length > 100_000 {
            return Err("array operation limit".into());
        }
        match operation {
            "sort" => {
                let compare = args.first().cloned().unwrap_or(Undefined);
                if compare != Undefined && !self.callable(&compare) {
                    return self.raise("TypeError", "comparator must be callable");
                }
                let mut items = Vec::new();
                for index in 0..length {
                    let key = index.to_string();
                    if self.objects[id].fields.contains_key(&key) {
                        items.push(self.get_js(Object(id), &key)?)
                    }
                }
                // A JS comparator can mutate the input or return inconsistent
                // answers. Sort the snapshot stably without relying on Ord.
                let mut width = 1;
                while width < items.len() {
                    let mut merged = Vec::with_capacity(items.len());
                    for run in items.chunks(width * 2) {
                        let (a, b) = run.split_at(width.min(run.len()));
                        let (mut l, mut r) = (0, 0);
                        while l < a.len() && r < b.len() {
                            self.fuel = self.fuel.checked_sub(1).ok_or("sort limit")?;
                            let right = match (&a[l], &b[r]) {
                                (_, Undefined) => false,
                                (Undefined, _) => true,
                                _ if compare == Undefined => {
                                    let x = self.primitive(a[l].clone())?.text()?;
                                    let y = self.primitive(b[r].clone())?.text()?;
                                    x.encode_utf16().cmp(y.encode_utf16()).is_gt()
                                }
                                _ => {
                                    self.call(
                                        compare.clone(),
                                        vec![a[l].clone(), b[r].clone()],
                                        Undefined,
                                    )?
                                    .number()?
                                        > 0.
                                }
                            };
                            if right {
                                merged.push(b[r].clone());
                                r += 1
                            } else {
                                merged.push(a[l].clone());
                                l += 1
                            }
                        }
                        merged.extend_from_slice(&a[l..]);
                        merged.extend_from_slice(&b[r..]);
                    }
                    items = merged;
                    width *= 2;
                }
                let filled = items.len() as u32;
                for (i, item) in items.into_iter().enumerate() {
                    self.write(Place::Field(id, i.to_string()), item)?;
                }
                for i in filled..length {
                    self.objects[id].fields.swap_remove(&i.to_string());
                }
                Ok(Object(id))
            }
            "concat" => {
                let mut out = vec![];
                for item in std::iter::once(Object(id)).chain(args) {
                    if let Object(i) = item {
                        if let Some(size) = self.objects[i].length {
                            if out.len() + size as usize > 100000 {
                                return Err("array limit".into());
                            }
                            for k in 0..size {
                                out.push(self.property(i, &k.to_string()))
                            }
                            continue;
                        }
                    }
                    out.push(item)
                }
                Ok(self.list_value(out))
            }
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
            "splice" => {
                let relative = args.first().map_or(Ok(0.), Value::number)?.trunc() as i64;
                let start = if relative < 0 {
                    (length as i64 + relative).max(0) as u32
                } else {
                    relative.min(length as i64) as u32
                };
                let remove = match args.get(1) {
                    None if args.is_empty() => 0,
                    None => length - start,
                    Some(count) => (count.number()? as u32).min(length - start),
                };
                let insert = args.len().saturating_sub(2) as u32;
                let new_len = length - remove + insert;
                if new_len > 100000 {
                    return Err("array operation limit".into());
                }
                if self.objects[id].frozen || self.objects[id].sealed {
                    return self.raise("TypeError", "cannot splice immutable array");
                }
                self.fuel = self
                    .fuel
                    .checked_sub((length - start) as usize)
                    .ok_or("array operation limit")?;
                let mut removed = ObjectData {
                    length: Some(remove),
                    ..Default::default()
                };
                let array = &mut self.objects[id];
                for k in 0..remove {
                    if let Some(value) = array.fields.swap_remove(&(start + k).to_string()) {
                        removed.fields.insert(k.to_string(), value);
                    }
                }
                if insert != remove {
                    // Move the tail backwards when growing so overlapping
                    // ranges preserve values and holes.
                    for k in 0..length - start - remove {
                        let from = if insert > remove {
                            length - k - 1
                        } else {
                            start + remove + k
                        };
                        let to = (from - remove + insert).to_string();
                        if let Some(value) = array.fields.swap_remove(&from.to_string()) {
                            array.fields.insert(to, value);
                        } else {
                            array.fields.swap_remove(&to);
                        }
                    }
                }
                for (index, value) in args.into_iter().skip(2).enumerate() {
                    array
                        .fields
                        .insert((start as usize + index).to_string(), value);
                }
                array.length = Some(new_len);
                Ok(self.object(removed))
            }
            "shift" | "unshift" => {
                let len = length as usize;
                self.fuel = self.fuel.checked_sub(len).ok_or("array operation limit")?;
                let data = &mut self.objects[id];
                let remove = operation == "shift";
                if remove && len == 0 {
                    return Ok(Undefined);
                }
                let count = args.len();
                let new_len = if remove { len - 1 } else { len + count };
                if new_len > 100000 {
                    return Err("array limit".into());
                }
                if data.frozen || data.sealed {
                    return self.raise("TypeError", "immutable array");
                }
                let result = if remove {
                    data.fields.shift_remove("0").unwrap_or(Undefined)
                } else {
                    Number(new_len as f64)
                };
                if !remove && count == 0 {
                    return Ok(result);
                }
                for i in 0..len {
                    let from = if remove { i + 1 } else { len - i - 1 };
                    let to = if remove { i } else { from + count };
                    if let Some(item) = data.fields.swap_remove(&from.to_string()) {
                        data.fields.insert(to.to_string(), item);
                    }
                }
                if !remove {
                    for (i, item) in args.into_iter().enumerate() {
                        data.fields.insert(i.to_string(), item);
                    }
                }
                data.length = Some(new_len as u32);
                Ok(result)
            }
            "indexOf" | "includes" | "slice" => {
                let position = |value: &Value| -> Result<u32> {
                    if *value == Undefined {
                        return Ok(0);
                    }
                    let n = value.number()? as i64;
                    Ok(if n < 0 {
                        (length as i64 + n).max(0) as u32
                    } else {
                        n.min(length as i64) as u32
                    })
                };
                let start = position(
                    args.get(usize::from(operation != "slice"))
                        .unwrap_or(&Undefined),
                )?;
                if operation == "slice" {
                    let end = match args.get(1) {
                        None | Some(Undefined) => length,
                        Some(end) => position(end)?,
                    };
                    let mut result = ObjectData {
                        length: Some(end.saturating_sub(start)),
                        ..Default::default()
                    };
                    for i in start..end {
                        let key = i.to_string();
                        if self.objects[id].fields.contains_key(&key) {
                            result
                                .fields
                                .insert((i - start).to_string(), self.get_js(Object(id), &key)?);
                        }
                    }
                    return Ok(self.object(result));
                }
                let target = args.first().unwrap_or(&Undefined);
                for i in start..length {
                    let key = i.to_string();
                    if operation == "indexOf" && !self.objects[id].fields.contains_key(&key) {
                        continue;
                    }
                    let current = self.property(id, &key);
                    if &current == target
                        || operation == "includes"
                            && matches!((&current,target),(Number(x),Number(y)) if x.is_nan()&&y.is_nan())
                    {
                        return Ok(if operation == "includes" {
                            Bool(true)
                        } else {
                            Number(i as f64)
                        });
                    }
                }
                Ok(if operation == "includes" {
                    Bool(false)
                } else {
                    Number(-1.)
                })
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
            "join" | "toString" | "toLocaleString" => {
                let sep = if operation != "join" || matches!(args.first(), None | Some(Undefined)) {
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
                        self.as_string(v)?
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
            "reduce" | "reduceRight" => {
                let callback = args.first().cloned().unwrap_or(Undefined);
                if !self.callable(&callback) {
                    return self.raise("TypeError", "reducer must be callable");
                }
                let mut acc = args.get(1).cloned();
                self.fuel = self
                    .fuel
                    .checked_sub(length as usize)
                    .ok_or("reduction limit")?;
                for pos in 0..length {
                    let k = if operation == "reduceRight" {
                        length - 1 - pos
                    } else {
                        pos
                    };
                    let name = k.to_string();
                    if !self.objects[id].fields.contains_key(&name) {
                        continue;
                    }
                    let value = self.get_js(Object(id), &name)?;
                    acc = Some(if let Some(prev) = acc {
                        self.call(
                            callback.clone(),
                            vec![prev, value, Number(k as f64), Object(id)],
                            Undefined,
                        )?
                    } else {
                        value
                    })
                }
                match acc {
                    Some(v) => Ok(v),
                    None => self.raise("TypeError", "empty array without initial value"),
                }
            }
            "some" | "every" | "find" | "findIndex" => {
                let callback = args.first().cloned().unwrap_or(Undefined);
                if !self.callable(&callback) {
                    return self.raise("TypeError", "expected function");
                }
                let this = args.get(1).cloned().unwrap_or(Undefined);
                for i in 0..length {
                    let key = i.to_string();
                    if matches!(operation, "some" | "every")
                        && !self.objects[id].fields.contains_key(&key)
                    {
                        continue;
                    }
                    let value = self.get_js(Object(id), &key)?;
                    let hit = self
                        .call(
                            callback.clone(),
                            vec![value.clone(), Number(i as f64), Object(id)],
                            this.clone(),
                        )?
                        .truth();
                    if hit != (operation == "every") {
                        return Ok(match operation {
                            "find" => value,
                            "findIndex" => Number(i as f64),
                            _ => Bool(hit),
                        });
                    }
                }
                Ok(match operation {
                    "find" => Undefined,
                    "findIndex" => Number(-1.),
                    "every" => Bool(true),
                    _ => Bool(false),
                })
            }
            "map" | "forEach" | "filter" => {
                let mut results = ObjectData {
                    length: Some(0),
                    ..Default::default()
                };
                let callback = args.first().cloned().unwrap_or(Undefined);
                if !self.callable(&callback) {
                    return self.raise("TypeError", "expected function");
                }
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
                        results.fields.insert(key, result);
                    } else if operation == "filter" && result.truth() {
                        results
                            .fields
                            .insert(results.fields.len().to_string(), value);
                    }
                }
                if operation == "forEach" {
                    Ok(Undefined)
                } else {
                    results.length = Some(if operation == "map" {
                        length
                    } else {
                        results.fields.len() as u32
                    });
                    Ok(self.object(results))
                }
            }
            _ => Err(format!("unsupported array method {operation}")),
        }
    }

    fn scope(&mut self, parent: usize, function: bool) -> usize {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(parent),
            strict: self.scopes[parent].strict,
            function,
            ..Default::default()
        });
        id
    }
    fn object(&mut self, mut obj: ObjectData<'a>) -> Value {
        if obj.length.is_some() && obj.prototype.is_none() {
            if let Some(id) = self.native_slots.get("Array") {
                if let Some(Object(proto)) = self.objects[*id].fields.get("prototype") {
                    obj.prototype = Some(*proto)
                }
            }
        }
        let id = self.objects.len();
        self.objects.push(obj);
        Object(id)
    }
    fn lookup(&self, mut env: usize, name: &str) -> Option<(usize, usize)> {
        loop {
            if let Some(&slot) = self.scopes[env]
                .var_slots
                .as_ref()
                .and_then(|slots| slots.get(name))
            {
                return Some((env, slot));
            }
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
                let key = self.eval(key, env)?.key()?;
                match base {
                    Object(i) => Ok(Place::Field(i, key)),
                    Host(i) => Ok(Place::Native(i, key)),
                    Builtin(name) => Ok(Place::Field(self.native_slot(name), key)),
                    _ => Err("expected object".into()),
                }
            }
            _ => Err("invalid assignment".into()),
        }
    }
    fn regexp(&mut self, pattern: &str, flags: &str) -> Result<Value> {
        if pattern.len() > 65536 {
            return Err("regexp limit".into());
        }
        let regex =
            regress::Regex::with_flags(pattern, flags).map_err(|e| format!("SyntaxError: {e}"))?;
        let Object(id) = self.object(ObjectData {
            fields: IndexMap::from([
                ("lastIndex".into(), Number(0.)),
                ("source".into(), Text(pattern.into())),
                ("flags".into(), Text(flags.into())),
                ("global".into(), Bool(flags.contains('g'))),
                ("ignoreCase".into(), Bool(flags.contains('i'))),
                ("sticky".into(), Bool(flags.contains('y'))),
                ("test".into(), Builtin("regexp.test")),
                ("exec".into(), Builtin("regexp.exec")),
            ]),
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.regexes.insert(id, regex);
        Ok(Object(id))
    }
    fn regexp_execute(&mut self, receiver: Value, text: String, test: bool) -> Result<Value> {
        let Object(id) = receiver else {
            return self.raise("TypeError", "invalid RegExp receiver");
        };
        let sticky = self.property(id, "sticky").truth();
        let indexed = sticky || self.property(id, "global").truth();
        let index = if indexed {
            self.property(id, "lastIndex").number()? as usize
        } else {
            0
        };
        let offset = if index == 0 {
            Some(0)
        } else {
            let mut units = 0;
            text.char_indices()
                .find_map(|(i, c)| {
                    let n = units;
                    units += c.len_utf16();
                    (n == index).then_some(i)
                })
                .or_else(|| (units == index).then_some(text.len()))
        };
        let re = self.regexes.get(&id).ok_or("invalid RegExp")?;
        let found = offset.and_then(|i| {
            re.find_from(&text, i)
                .next()
                .filter(|m| !sticky || m.start() == i)
        });
        if indexed {
            let last = found
                .as_ref()
                .map_or(0, |m| text[..m.end()].encode_utf16().count());
            self.objects[id]
                .fields
                .insert("lastIndex".into(), Number(last as f64));
        }
        if test {
            return Ok(Bool(found.is_some()));
        }
        let Some(m) = found else { return Ok(Null) };
        let items = m
            .groups()
            .map(|range| range.map_or(Undefined, |r| Text(text[r].into())))
            .collect();
        let index = text[..m.start()].encode_utf16().count();
        let Object(array) = self.list_value(items) else {
            unreachable!()
        };
        self.objects[array].fields.extend([
            ("input".into(), Text(text)),
            ("index".into(), Number(index as f64)),
        ]);
        Ok(Object(array))
    }
    fn error_prototype(&mut self, kind: &'static str) -> usize {
        if let Some(&id) = self.error_protos.get(kind) {
            return id;
        }
        let parent = if kind == "Error" {
            let Object(id) = self.object_prototype() else {
                unreachable!()
            };
            id
        } else {
            self.error_prototype("Error")
        };
        let Object(id) = self.object(ObjectData {
            fields: IndexMap::from([
                ("name".into(), Text(kind.into())),
                ("message".into(), Text(String::new())),
                ("constructor".into(), Builtin(kind)),
            ]),
            prototype: Some(parent),
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.error_protos.insert(kind, id);
        id
    }
    // Native call targets use stable identities. Allocate mutable JS
    // properties and prototype links only when the page first needs them.
    fn native_static(&mut self, name: &'static str, key: &str, default: Value) -> Result<Value> {
        if let Some(&slot) = self.native_slots.get(name) {
            if self.objects[slot].fields.contains_key(key) {
                return self.get_js(Object(slot), key);
            }
        }
        Ok(default)
    }
    fn native_slot(&mut self, name: &'static str) -> usize {
        if let Some(&slot) = self.native_slots.get(name) {
            return slot;
        }
        let Object(id) = self.object(Default::default()) else {
            unreachable!()
        };
        self.native_slots.insert(name, id);
        self.native_names.insert(id, name);
        id
    }
    fn native_prototype(&mut self, name: &'static str) -> Value {
        let slot = self.native_slot(name);
        if let Some(v) = self.objects[slot].fields.get("prototype") {
            return v.clone();
        }
        let mut data = ObjectData::default();
        data.fields.insert("constructor".into(), Builtin(name));
        if name == "Array" {
            data.length = Some(0)
        }
        if name == "Function" {
            for method in ["call", "bind", "apply"] {
                data.fields.insert(method.into(), Builtin(method));
            }
        }
        let value = self.object(data);
        if name == "Array" {
            if let Object(proto) = value {
                for (id, obj) in self.objects.iter_mut().enumerate() {
                    if id != proto && obj.length.is_some() && obj.prototype.is_none() {
                        obj.prototype = Some(proto)
                    }
                }
            }
        }
        self.objects[slot]
            .fields
            .insert("prototype".into(), value.clone());
        value
    }
    fn object_prototype(&mut self) -> Value {
        if let Some(id) = self.object_proto {
            return Object(id);
        }
        let Object(id) = self.object(ObjectData {
            fields: IndexMap::from([
                ("constructor".into(), Builtin("Object")),
                ("hasOwnProperty".into(), Builtin("Object.hasOwnProperty")),
                ("isPrototypeOf".into(), Builtin("Object.isPrototypeOf")),
                ("toString".into(), Builtin("Object.toString")),
                ("toLocaleString".into(), Builtin("Object.toLocaleString")),
                (
                    "propertyIsEnumerable".into(),
                    Builtin("Object.propertyIsEnumerable"),
                ),
                ("valueOf".into(), Builtin("Object.valueOf")),
            ]),
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.object_proto = Some(id);
        Object(id)
    }
    fn own_keys(&self, base: &Value) -> Result<Vec<String>> {
        Ok(match base {
            Object(i) => self.objects[*i]
                .fields
                .keys()
                .filter(|k| {
                    !k.starts_with('\0')
                        && Some(*i) != self.object_proto
                        && !(k.as_str() == "prototype" && self.objects[*i].constructor_prototype)
                        && !(k.as_str() == "name" && self.objects[*i].closure.is_some())
                })
                .cloned()
                .collect(),
            Text(s) if s.len() > 100000 => return Err("key count limit".into()),
            Text(s) => (0..s.encode_utf16().count())
                .map(|i| i.to_string())
                .collect(),
            Host(id) => self.host.keys(*id)?,
            _ => vec![],
        })
    }
    // A normal function owns a non-enumerable prototype even if never
    // constructed. Allocate its identity only on the first observable read.
    fn constructor_prototype(&mut self, id: usize) -> Value {
        if self.objects[id].constructor_prototype
            && !self.objects[id].fields.contains_key("prototype")
        {
            let proto = self.object(ObjectData {
                fields: IndexMap::from([("constructor".into(), Object(id))]),
                ..Default::default()
            });
            self.objects[id].fields.insert("prototype".into(), proto);
        }
        self.property(id, "prototype")
    }
    fn property(&self, mut id: usize, key: &str) -> Value {
        loop {
            let obj = &self.objects[id];
            if let Some(&(env, slot)) = self.namespaces.get(&id).and_then(|ns| ns.get(key)) {
                return self.binding(env, slot);
            }
            if let Some(value) = obj.fields.get(key) {
                return value.clone();
            }
            let Some(proto) = obj.prototype else {
                if !obj.null_prototype && self.object_proto != Some(id) {
                    if let Some(proto) = self.object_proto {
                        return self.objects[proto]
                            .fields
                            .get(key)
                            .cloned()
                            .unwrap_or(Undefined);
                    }
                }
                return Undefined;
            };
            id = proto;
        }
    }

    fn uri_text(input: &str, encode: bool, component: bool) -> Option<String> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let reserved = |byte: u8| !component && b";/?:@&=+$,#".contains(&byte);
        if encode {
            let mut s = String::new();
            for byte in input.bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) || reserved(byte) {
                    s.push(byte as char)
                } else {
                    s.push('%');
                    s.push(HEX[(byte >> 4) as usize] as char);
                    s.push(HEX[(byte & 15) as usize] as char)
                }
            }
            return Some(s);
        }
        let mut bytes = Vec::with_capacity(input.len());
        let mut source = input.as_bytes().iter().copied();
        while let Some(c) = source.next() {
            if c != b'%' {
                bytes.push(c);
                continue;
            }
            let hi = source.next()?;
            let lo = source.next()?;
            let code = ((hi as char).to_digit(16)? * 16 + (lo as char).to_digit(16)?) as u8;
            if reserved(code) {
                bytes.extend([b'%', hi, lo])
            } else {
                bytes.push(code)
            }
        }
        String::from_utf8(bytes).ok()
    }
    fn math_member(key: &str) -> Value {
        match key {
            "random" => Builtin("Math.random"),
            "max" => Builtin("max"),
            "min" => Builtin("min"),
            "pow" => Builtin("pow"),
            "round" => Builtin("round"),
            "floor" => Builtin("floor"),
            "ceil" => Builtin("ceil"),
            "abs" => Builtin("abs"),
            "sqrt" => Builtin("sqrt"),
            "trunc" => Builtin("trunc"),
            "log" => Builtin("log"),
            "log2" => Builtin("log2"),
            "exp" => Builtin("exp"),
            "sin" => Builtin("sin"),
            "cos" => Builtin("cos"),
            "imul" => Builtin("imul"),
            "PI" => Number(std::f64::consts::PI),
            "E" => Number(std::f64::consts::E),
            "LN2" => Number(std::f64::consts::LN_2),
            _ => Undefined,
        }
    }
    fn intrinsic(&self, name: &str) -> Option<Value> {
        Some(match name {
            "undefined" => Undefined,
            "NaN" => Number(f64::NAN),
            "Infinity" => Number(f64::INFINITY),
            "AggregateError" => Builtin("AggregateError"),
            "SyntaxError" => Builtin("SyntaxError"),
            "EvalError" => Builtin("EvalError"),
            "Error" => Builtin("Error"),
            "ReferenceError" => Builtin("ReferenceError"),
            "TypeError" => Builtin("TypeError"),
            "URIError" => Builtin("URIError"),
            "RangeError" => Builtin("RangeError"),
            "Function" if self.dynamic.is_some() => Builtin("Function"),
            "Date" => Builtin("Date"),
            "Map" => Builtin("Map"),
            "Set" => Builtin("Set"),
            "WeakSet" => Builtin("WeakSet"),
            "WeakMap" => Builtin("WeakMap"),
            "Reflect" => Builtin("Reflect"),
            "encodeURI" => Builtin("encodeURI"),
            "encodeURIComponent" => Builtin("encodeURIComponent"),
            "decodeURI" => Builtin("decodeURI"),
            "decodeURIComponent" => Builtin("decodeURIComponent"),
            "Object" => Builtin("Object"),
            "RegExp" => Builtin("RegExp"),
            "eval" if self.dynamic.is_some() => Builtin("eval"),
            "BigInt" => Builtin("BigInt"),
            "Number" => Builtin("Number"),
            "String" => Builtin("String"),
            "Boolean" => Builtin("Boolean"),
            "Intl" => Builtin("Intl"),
            "JSON" => Builtin("JSON"),
            "Math" => Builtin("Math"),
            "Array" => Builtin("Array"),
            "Symbol" => Builtin("Symbol"),
            "Promise" => Builtin("Promise"),
            "queueMicrotask" => Builtin("Promise.queue"),
            "parseInt" => Builtin("parseInt"),
            "parseFloat" => Builtin("parseFloat"),
            "isNaN" => Builtin("isNaN"),
            "isFinite" => Builtin("isFinite"),
            _ => return None,
        })
    }
    fn window_slot(&self, handle: u32, key: &str) -> Option<usize> {
        if self.host.window_handle() == Some(handle) && self.window_vars.contains(key) {
            return self.lookup(0, key).map(|(_, slot)| slot);
        }
        None
    }
    fn array_member(key: &str) -> Value {
        match key {
            "\0symbol:0" | "values" => Builtin("Array.values"),
            "keys" => Builtin("Array.keys"),
            "entries" => Builtin("Array.entries"),
            "join" => Builtin("Array.join"),
            "forEach" => Builtin("Array.forEach"),
            "splice" => Builtin("Array.splice"),
            "unshift" => Builtin("Array.unshift"),
            "pop" => Builtin("Array.pop"),
            "includes" => Builtin("Array.includes"),
            "concat" => Builtin("Array.concat"),
            "reduceRight" => Builtin("Array.reduceRight"),
            "indexOf" => Builtin("Array.indexOf"),
            "shift" => Builtin("Array.shift"),
            "slice" => Builtin("Array.slice"),
            "push" => Builtin("Array.push"),
            "map" => Builtin("Array.map"),
            "some" => Builtin("Array.some"),
            "every" => Builtin("Array.every"),
            "find" => Builtin("Array.find"),
            "findIndex" => Builtin("Array.findIndex"),
            "filter" => Builtin("Array.filter"),
            "reduce" => Builtin("Array.reduce"),
            "sort" => Builtin("Array.sort"),
            _ => Undefined,
        }
    }
    fn get_js(&mut self, receiver: Value, key: &str) -> Result<Value> {
        if let Object(id) = receiver {
            if key == "size" {
                if let Some(data) = self.collections.get(&id) {
                    if !data.weak() {
                        return Ok(Number(data.size as f64));
                    }
                }
            }
            if key == "constructor" && !self.objects[id].fields.contains_key(key) {
                if let Some(kind) = self.objects[id].error {
                    return Ok(Builtin(kind));
                }
                if self.tasks.promises.contains_key(&id) {
                    return Ok(Builtin("Promise"));
                }
                if self.objects[id].length.is_some() {
                    return Ok(Builtin("Array"));
                }
            }
        }
        // A data property shadows any inherited getter, even when its
        // value is undefined. Reuse the lookup key along the whole chain.
        if let Object(id) = receiver {
            let mut slot = (!self.accessors.is_empty()).then(|| (Some(id), 0, key.to_string()));
            let mut cursor = Some(id);
            while let Some(i) = cursor {
                if let Some(ref mut location) = slot {
                    location.0 = Some(i);
                    if let Some(getter) = self.accessors.get(location).cloned() {
                        if getter == Undefined {
                            return Ok(Undefined);
                        }
                        return self.call(getter, vec![], receiver);
                    }
                }
                if let Some(&(env, index)) = self.namespaces.get(&i).and_then(|ns| ns.get(key)) {
                    return Ok(self.binding(env, index));
                }
                if key == "prototype" && self.objects[i].constructor_prototype {
                    return Ok(self.constructor_prototype(i));
                }
                let obj = &self.objects[i];
                if let Some(value) = obj.fields.get(key) {
                    return Ok(value.clone());
                }
                cursor = obj.prototype;
            }
            if self.objects[id].length.is_some() {
                let method = Self::array_member(key);
                if method != Undefined {
                    return Ok(method);
                }
            }
            if !self.objects[id].null_prototype && self.object_proto != Some(id) {
                if self.object_proto.is_none()
                    && matches!(
                        key,
                        "toLocaleString" | "isPrototypeOf" | "propertyIsEnumerable"
                    )
                {
                    self.object_prototype();
                }
                if let Some(proto) = self.object_proto {
                    return Ok(self.objects[proto]
                        .fields
                        .get(key)
                        .cloned()
                        .unwrap_or(Undefined));
                }
            }
            return Ok(Undefined);
        }
        match receiver {
            Host(handle) => {
                if !self.accessors.is_empty() {
                    if let Some(getter) = self
                        .accessors
                        .get(&(None, handle, key.to_string()))
                        .cloned()
                    {
                        if getter == Undefined {
                            return Ok(Undefined);
                        }
                        return self.call(getter, vec![], receiver);
                    }
                }
                if let Some(slot) = self.window_slot(handle, key) {
                    return Ok(self.binding(0, slot));
                }
                let value = self.host.get(handle, key)?;
                if value == Undefined && self.host.window_handle() == Some(handle) {
                    return Ok(self.intrinsic(key).unwrap_or(Undefined));
                }
                Ok(value)
            }
            _ => Err("expected receiver".into()),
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
            Place::Native(i, key) => {
                if let Some(callback) = self.native_setters.get(&(i, key.clone())).cloned() {
                    self.call(callback, vec![value.clone()], Host(i))?;
                    return Ok(value);
                }
                if let Some(slot) = self.window_slot(i, &key) {
                    return self.write(Place::Binding(0, slot), value);
                }
                self.host.set(i, &key, value.clone())?
            }
            Place::Binding(env, name) => {
                let (_, old, constant) = &mut self.scopes[env].bindings[name];
                if *constant {
                    return Err("TypeError: constant binding".into());
                }
                *old = value.clone();
            }
            Place::Field(id, key) => {
                if let Some(setter) = self.setters.get(&(id, key.clone())).cloned() {
                    self.call(setter, vec![value.clone()], Object(id))?;
                    return Ok(value);
                }
                if self.namespaces.contains_key(&id) {
                    return self.raise("TypeError", "module namespace is immutable");
                }
                let obj = &mut self.objects[id];
                if obj.frozen
                    || obj.sealed
                        && !obj.fields.contains_key(&key)
                        && !(key == "prototype" && obj.constructor_prototype)
                {
                    return Ok(value);
                }
                if let Some(len) = &mut obj.length {
                    if key == "length" {
                        let number = value.number()?;
                        if !number.is_finite()
                            || number.fract() != 0.
                            || !(0.0..=u32::MAX as f64).contains(&number)
                        {
                            return self.raise("RangeError", "invalid array length");
                        }
                        let size = number as u32;
                        if size < *len {
                            obj.fields.retain(|name, _| {
                                !name.parse::<u32>().is_ok_and(|k| {
                                    k >= size && k < u32::MAX && name == &k.to_string()
                                })
                            });
                        }
                        *len = size;
                        return Ok(value);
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
        // Builtin calls such as Function#call can re-enter without a new
        // AST node. They must share the same stack and execution budgets.
        self.check_depth()?;
        let native = usize::from(matches!(callee, Builtin(_)));
        self.depth += native;
        self.fuel -= 1;
        let outer = self.active.take();
        let result = self.call_inner(callee, args, receiver);
        self.depth -= native;
        self.active = outer;
        result
    }
    fn call_inner(
        &mut self,
        mut callee: Value,
        mut args: Vec<Value>,
        mut receiver: Value,
    ) -> Result<Value> {
        while let Object(id) = callee {
            if let Some((function, this, mut partial)) = self.bound.get(&id).cloned() {
                if partial.len() + args.len() > 65535 {
                    return Err("bound argument limit".into());
                }
                if self.fuel == 0 {
                    return Err("bound function limit".into());
                }
                self.fuel -= 1;
                partial.extend(args);
                callee = function;
                args = partial;
                receiver = this;
            } else {
                break;
            }
        }
        if let Builtin(name) = callee {
            if matches!(name, "Map" | "Set" | "WeakMap" | "WeakSet") {
                return self.raise("TypeError", "collection requires new");
            }
            if let Some(op) = name.strip_prefix("Intl.") {
                return self.intl_call(op, args, receiver);
            }
            if matches!(name, "Array.iterator" | "Array.next") {
                return self.array_step(name, receiver);
            }
            if let Some(method) = name.strip_prefix("Array.") {
                if method != "isArray" {
                    if let Object(id) = receiver {
                        if self.objects[id].length.is_some() {
                            if matches!(method, "values" | "keys" | "entries") {
                                let iterator = self.object(ObjectData {
                                    fields: IndexMap::from([
                                        ("next".into(), Builtin("Array.next")),
                                        (Symbol(0).key()?, Builtin("Array.iterator")),
                                    ]),
                                    ..Default::default()
                                });
                                if let Object(i) = iterator {
                                    self.array_iterators.insert(i, (id, 0, method));
                                }
                                return Ok(iterator);
                            }
                            return self.array_method(method, id, args);
                        }
                    }
                    if matches!(method, "slice" | "indexOf" | "join" | "forEach") {
                        let items = self.iterable_values(&receiver, true, &Undefined)?;
                        let Object(id) = self.list_value(items) else {
                            unreachable!()
                        };
                        return self.array_method(method, id, args);
                    }
                    return self.raise("TypeError", "invalid array method receiver");
                }
            }
            if let Some(op) = name.strip_prefix("collection.") {
                return self.collection_method(op, receiver, args);
            }
        }
        if callee == Builtin("web:setElements") {
            let Host(view) = receiver else {
                return self.raise("TypeError", "expected view");
            };
            let mut out = vec![
                args.first().cloned().unwrap_or(Undefined),
                args.get(1).cloned().unwrap_or(Undefined),
            ];
            if let Some(Object(id)) = args.first() {
                let size = self.objects[*id].length.unwrap_or_default();
                if size > 100000 {
                    return Err("typed array assignment limit".into());
                }
                for i in 0..size {
                    out.push(self.get_js(Object(*id), &i.to_string())?)
                }
            } else if !matches!(args.first(), Some(Host(_))) {
                return self.raise("TypeError", "expected data source");
            }
            return self.host.invoke(Some(view), "setElements", &out);
        }
        if let Builtin(
            name @ ("encodeURI" | "decodeURI" | "encodeURIComponent" | "decodeURIComponent"),
        ) = callee
        {
            let value = self.primitive(args.first().cloned().unwrap_or(Undefined))?;
            if matches!(value, Units(_)) {
                return self.raise("URIError", "unpaired surrogate");
            }
            let s = value.text()?;
            if s.len() > 8 * 1024 * 1024 {
                return Err("URI length limit".into());
            }
            return match Self::uri_text(&s, name.starts_with("encode"), name.ends_with("Component"))
            {
                Some(out) => Ok(Text(out)),
                None => self.raise("URIError", "malformed URI sequence"),
            };
        }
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
        if callee == Builtin("bind") {
            if !self.callable(&receiver) {
                return self.raise("TypeError", "invalid bind target");
            }
            let this = args.first().cloned().unwrap_or(Undefined);
            let Object(id) = self.object(Default::default()) else {
                unreachable!()
            };
            self.bound
                .insert(id, (receiver, this, args.into_iter().skip(1).collect()));
            return Ok(Object(id));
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
        if callee == Builtin("Object.valueOf") {
            return match receiver {
                Null | Undefined => self.raise("TypeError", "missing object"),
                Host(_) | Builtin(_) | Object(_) => Ok(receiver),
                _ => Ok(self.object(ObjectData {
                    primitive: Some(Box::new(receiver)),
                    ..Default::default()
                })),
            };
        }
        if callee == Builtin("Object.isPrototypeOf") {
            let mut item = args.first().cloned().unwrap_or(Undefined);
            if !matches!(item, Object(_) | Host(_) | Builtin(_)) {
                return Ok(Bool(false));
            }
            if matches!(receiver, Undefined | Null) {
                return self.raise("TypeError", "missing prototype");
            }
            for _ in 0..=self.objects.len() + 3 {
                item = self.call(Builtin("Object.getPrototypeOf"), vec![item], Undefined)?;
                if item == Null {
                    return Ok(Bool(false));
                }
                if item == receiver {
                    return Ok(Bool(true));
                }
            }
            return self.raise("TypeError", "cyclic prototype");
        }
        if callee == Builtin("Object.propertyIsEnumerable") {
            let name = args.first().unwrap_or(&Undefined).key()?;
            return Ok(Bool(match receiver {
                Object(i) => {
                    self.object_proto != Some(i)
                        && !(name == "prototype" && self.objects[i].constructor_prototype)
                        && !(name == "name" && self.objects[i].closure.is_some())
                        && (self.objects[i].fields.contains_key(&name)
                            || self.accessors.contains_key(&(Some(i), 0, name)))
                }
                Host(i) => self.host.keys(i)?.contains(&name),
                Text(s) => name
                    .parse::<usize>()
                    .is_ok_and(|k| k < s.encode_utf16().count()),
                Undefined | Null => return self.raise("TypeError", "missing object"),
                _ => false,
            }));
        }
        if callee == Builtin("Object.hasOwn") {
            let base = args.first().cloned().unwrap_or(Undefined);
            return self.call(
                Builtin("Object.hasOwnProperty"),
                vec![args.get(1).cloned().unwrap_or(Undefined)],
                base,
            );
        }
        if callee == Builtin("Object.hasOwnProperty") {
            let name = args.first().unwrap_or(&Undefined).key()?;
            return Ok(Bool(match receiver {
                Null | Undefined => return self.raise("TypeError", "missing object"),
                Object(i) => {
                    self.objects[i].fields.contains_key(&name)
                        || name == "prototype" && self.objects[i].constructor_prototype
                        || self.accessors.contains_key(&(Some(i), 0, name.clone()))
                        || name == "length" && self.objects[i].length.is_some()
                }
                Text(s) => {
                    name == "length"
                        || name
                            .parse::<usize>()
                            .is_ok_and(|i| i < s.encode_utf16().count())
                }
                Host(id) => {
                    self.host.keys(id)?.contains(&name) || self.window_slot(id, &name).is_some()
                }
                _ => false,
            }));
        }
        if callee == Builtin("primitive.toString") {
            return match receiver {
                Symbol(i) => Ok(Text(format!(
                    "Symbol({})",
                    self.symbols[i].as_deref().unwrap_or("")
                ))),
                Builtin(name) => Ok(Text(format!(
                    "function {}() {{ [native code] }}",
                    name.rsplit(['.', ':']).next().unwrap_or("")
                ))),
                other => Ok(Text(other.text()?)),
            };
        }
        if callee == Builtin("Object.toLocaleString") {
            let string = self.get_js(receiver.clone(), "toString")?;
            if !self.callable(&string) {
                return self.raise("TypeError", "non-callable toString");
            }
            return self.call(string, vec![], receiver);
        }
        if callee == Builtin("Object.toString") {
            let tag = match receiver {
                Null => "Null",
                Undefined => "Undefined",
                Bool(_) => "Boolean",
                Text(_) | Units(_) => "String",
                Number(_) => "Number",
                BigInt(_) => "BigInt",
                Symbol(_) => "Symbol",
                Builtin(_) => "Function",
                Object(i) if self.objects[i].length.is_some() => "Array",
                Object(i) if self.objects[i].closure.is_some() => "Function",
                Object(i) if self.regexes.contains_key(&i) => "RegExp",
                Object(i) if self.tasks.promises.contains_key(&i) => "Promise",
                Object(i) if self.objects[i].date.is_some() => "Date",
                _ => "Object",
            };
            return Ok(Text(format!("[object {tag}]")));
        }
        if callee == Builtin("RegExp") {
            let pattern = args.first().unwrap_or(&Undefined);
            let flags = args.get(1).unwrap_or(&Undefined);
            let (source, defaults) = match pattern {
                Object(i) if self.regexes.contains_key(i) => (
                    self.property(*i, "source").text()?,
                    self.property(*i, "flags").text()?,
                ),
                Undefined => (String::new(), String::new()),
                v => (v.text()?, String::new()),
            };
            let flags = if *flags == Undefined {
                defaults
            } else {
                flags.text()?
            };
            return self.regexp(&source, &flags);
        }
        if matches!(
            callee,
            Builtin(
                "Object.getOwnPropertyNames" | "Object.getOwnPropertySymbols" | "Reflect.ownKeys"
            )
        ) {
            let mut source = args.first().cloned().unwrap_or(Undefined);
            if matches!(source, Undefined | Null)
                || callee == Builtin("Reflect.ownKeys")
                    && !matches!(source, Object(_) | Host(_) | Builtin(_))
            {
                return self.raise("TypeError", "expected object");
            }
            if let Builtin(name) = source {
                source = Object(self.native_slot(name))
            }
            let mut keys = self.own_keys(&source)?;
            let mut symbols = vec![];
            if let Object(id) = source {
                if self.objects[id].constructor_prototype {
                    keys.push("prototype".into())
                }
                if self.objects[id].closure.is_some()
                    && self.objects[id].fields.contains_key("name")
                {
                    keys.push("name".into())
                }
                if self.objects[id].length.is_some() {
                    keys.push("length".into())
                }
                let name = id;
                for property in self.objects[name].fields.keys() {
                    if let Some(index) = property
                        .strip_prefix("\0symbol:")
                        .and_then(|v| v.parse::<usize>().ok())
                    {
                        symbols.push(Symbol(index))
                    }
                }
                for &(target, _, ref key) in self.accessors.keys() {
                    if target == Some(id) && !key.starts_with('\0') && !keys.contains(key) {
                        keys.push(key.clone())
                    }
                }
            }
            let mut out = vec![];
            if callee != Builtin("Object.getOwnPropertySymbols") {
                keys.sort_by_key(|s| {
                    s.parse::<u32>()
                        .ok()
                        .filter(|n| n.to_string() == *s)
                        .unwrap_or(u32::MAX)
                });
                out.extend(keys.into_iter().map(Text));
            }
            if callee != Builtin("Object.getOwnPropertyNames") {
                out.extend(symbols)
            }
            return Ok(self.list_value(out));
        }
        if callee == Builtin("Object.fromEntries") {
            let entries =
                self.iterable_values(args.first().unwrap_or(&Undefined), false, &Undefined)?;
            let mut result = ObjectData::default();
            for entry in entries {
                if !matches!(entry, Object(_) | Host(_)) {
                    return self.raise("TypeError", "expected entry object");
                }
                let key = self.get_js(entry.clone(), "0")?;
                let value = self.get_js(entry, "1")?;
                let name = match key {
                    Symbol(_) => key.key()?,
                    _ => self.as_string(key)?,
                };
                result.fields.insert(name, value);
            }
            return Ok(self.object(result));
        }
        if matches!(callee, Builtin("Object.entries" | "Object.values")) {
            let source = args.first().cloned().unwrap_or(Undefined);
            if matches!(source, Null | Undefined) {
                return self.raise("TypeError", "missing object");
            }
            let mut out = vec![];
            let mut letters = if let Text(s) = &source {
                Some(s.encode_utf16())
            } else {
                None
            };
            for key in self.own_keys(&source)? {
                let value = if let Some(chars) = &mut letters {
                    let unit = chars.next().ok_or("missing code unit")?;
                    String::from_utf16(&[unit]).map_or(Units(vec![unit]), Text)
                } else {
                    self.get_js(source.clone(), &key)?
                };
                if out.len() >= 100000 || self.objects.len() > 199990 {
                    return Err("property limit".into());
                }
                out.push(if callee == Builtin("Object.entries") {
                    self.list_value(vec![Text(key), value])
                } else {
                    value
                })
            }
            return Ok(self.list_value(out));
        }
        if matches!(callee, Builtin("Object.keys" | "Object.assign")) {
            let target = args.first().cloned().unwrap_or(Undefined);
            if matches!(target, Undefined | Null) {
                return self.raise("TypeError", "missing object");
            }
            if callee == Builtin("Object.keys") {
                let keys = self.own_keys(&target)?.into_iter().map(Text).collect();
                return Ok(self.list_value(keys));
            }
            for source in &args[1..] {
                for key in self.own_keys(source)? {
                    let value = match source {
                        Text(s) => String::from_utf16(&[s
                            .encode_utf16()
                            .nth(key.parse().map_err(|_| "invalid index")?)
                            .unwrap()])
                        .map_or_else(|_| Undefined, Text),
                        _ => self.get_js(source.clone(), &key)?,
                    };
                    let place = match target {
                        Host(id) => Place::Native(id, key),
                        Object(id) => Place::Field(id, key),
                        _ => return self.raise("TypeError", "invalid assignment target"),
                    };
                    self.write(place, value)?;
                }
            }
            return Ok(target);
        }
        if matches!(callee, Builtin("regexp.test" | "regexp.exec")) {
            let input = args.first().cloned().unwrap_or(Undefined);
            let text = self.as_string(input)?;
            return self.regexp_execute(receiver, text, callee == Builtin("regexp.test"));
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
        if callee == Builtin("ArrayBuffer.isView") {
            return Ok(Bool(
                matches!(args.first(),Some(Host(id)) if self.host.host_instance(*id,"ArrayBufferView")),
            ));
        }
        if callee == Builtin("Array.isArray") {
            return Ok(Bool(
                matches!(args.first(),Some(Object(id)) if self.objects[*id].length.is_some()),
            ));
        }
        if callee == Builtin("Math.random") {
            use std::hash::BuildHasher;
            self.random_sequence = self.random_sequence.wrapping_add(1);
            let bits = self.random_keys.hash_one(self.random_sequence) >> 11;
            return Ok(Number(bits as f64 / ((1u64 << 53) as f64)));
        }
        if callee == Builtin("Object.isFrozen") {
            return Ok(Bool(match args.first() {
                Some(Object(i)) => self.objects[*i].frozen,
                Some(Host(_)) => false,
                _ => true,
            }));
        }
        if matches!(
            callee,
            Builtin("Object.create" | "Object.setPrototypeOf" | "Object.getPrototypeOf")
        ) {
            let first = args.first().cloned().unwrap_or(Undefined);
            if callee == Builtin("Object.getPrototypeOf") {
                if let Builtin(name) = first {
                    if let Some(&slot) = self.native_slots.get(name) {
                        if let Some(id) = self.objects[slot].prototype {
                            return Ok(self
                                .native_names
                                .get(&id)
                                .map_or(Object(id), |name| Builtin(name)));
                        }
                    }
                    return Ok(self.native_prototype("Function"));
                }
                if let Some(name) = match first {
                    Text(_) | Units(_) => Some("String"),
                    Number(_) => Some("Number"),
                    Bool(_) => Some("Boolean"),
                    _ => None,
                } {
                    return Ok(self.native_prototype(name));
                }
                let Object(i) = first else {
                    return self.raise("TypeError", "invalid getPrototypeOf receiver");
                };
                return Ok(match self.objects[i].prototype {
                    Some(id) => self
                        .native_names
                        .get(&id)
                        .map_or(Object(id), |name| Builtin(name)),
                    None if self.object_proto == Some(i) || self.objects[i].null_prototype => Null,
                    None if self.objects[i].length.is_some() => self.native_prototype("Array"),
                    None if self.callable(&first) => self.native_prototype("Function"),
                    None => self.object_prototype(),
                });
            }
            let value = if callee == Builtin("Object.create") {
                &first
            } else {
                args.get(1).unwrap_or(&Undefined)
            };
            let prototype = match value {
                Object(i) => Some(*i),
                Null => None,
                Builtin(name) => Some(self.native_slot(name)),
                _ => return self.raise("TypeError", "invalid object prototype"),
            };
            if callee == Builtin("Object.create") {
                let target = self.object(ObjectData {
                    null_prototype: *value == Null,
                    prototype,
                    ..Default::default()
                });
                if let Some(Object(i)) = args.get(1) {
                    let keys = self.objects[*i].fields.keys().cloned().collect::<Vec<_>>();
                    for key in keys {
                        let descriptor = self.get_js(Object(*i), &key)?;
                        self.call(
                            Builtin("Object.defineProperty"),
                            vec![target.clone(), Text(key), descriptor],
                            Undefined,
                        )?;
                    }
                }
                return Ok(target);
            }
            let Object(id) = first else { return Ok(first) };
            if self.objects[id].frozen {
                return self.raise("TypeError", "immutable prototype");
            }
            let mut up = prototype;
            while let Some(obj) = up {
                if obj == id {
                    return self.raise("TypeError", "prototype cycle");
                }
                if self.fuel == 0 {
                    return Err("prototype limit".into());
                }
                self.fuel -= 1;
                up = self.objects[obj].prototype
            }
            self.objects[id].null_prototype = *value == Null;
            self.objects[id].prototype = prototype;
            return Ok(first);
        }
        if callee == Builtin("Object.defineProperties") {
            let (Some(target), Some(Object(id))) = (args.first(), args.get(1)) else {
                return self.raise("TypeError", "missing descriptors");
            };
            let names = self.objects[*id].fields.keys().cloned().collect::<Vec<_>>();
            for name in names {
                let descriptor = self.get_js(Object(*id), &name)?;
                self.call(
                    Builtin("Object.defineProperty"),
                    vec![target.clone(), Text(name), descriptor],
                    Undefined,
                )?;
            }
            return Ok(target.clone());
        }
        if callee == Builtin("Symbol.keyFor") {
            let Some(Symbol(index)) = args.first() else {
                return self.raise("TypeError", "expected symbol");
            };
            let Some(name) = self.symbols[*index].as_ref() else {
                return Ok(Undefined);
            };
            return Ok(if self.registry.get(name) == Some(index) {
                Text(name.clone())
            } else {
                Undefined
            });
        }
        if callee == Builtin("Symbol.for") {
            let name = args.first().unwrap_or(&Undefined).text()?;
            if let Some(&id) = self.registry.get(&name) {
                return Ok(Symbol(id));
            }
            if self.symbols.len() >= 65536 || name.len() > 65536 {
                return Err("symbol limit".into());
            }
            let id = self.symbols.len();
            self.registry.insert(name.clone(), id);
            self.symbols.push(Some(name));
            return Ok(Symbol(id));
        }
        if callee == Builtin("Symbol") {
            if self.symbols.len() > 65536 {
                return Err("symbol count limit".into());
            }
            let name = args
                .first()
                .filter(|v| **v != Undefined)
                .map(Value::text)
                .transpose()?;
            self.symbols.push(name);
            return Ok(Symbol(self.symbols.len() - 1));
        }
        if matches!(
            callee,
            Builtin("String.fromCharCode" | "String.fromCodePoint")
        ) {
            let mut units = Vec::with_capacity(args.len());
            for value in args {
                let n = value.number()?;
                if callee == Builtin("String.fromCharCode") {
                    units.push(n.trunc().rem_euclid(65536.) as u16)
                } else if n.fract() != 0. || !(0.0..=1114111.0).contains(&n) {
                    return self.raise("RangeError", "invalid code point");
                } else if n <= 65535. {
                    units.push(n as u16)
                } else {
                    let x = n as u32 - 65536;
                    units.extend([0xd800 + (x >> 10) as u16, 0xdc00 + (x & 1023) as u16])
                }
            }
            return Ok(String::from_utf16(&units).map_or(Units(units), Text));
        }
        if callee == Builtin("String.raw") {
            let raw = self.field(args.first().unwrap_or(&Undefined), "raw");
            let Object(idx) = raw else {
                return self.raise("TypeError", "expected template raw array");
            };
            let mut out = String::new();
            for index in 0..self.objects[idx].length.unwrap_or_default() as usize {
                if index > 0 {
                    if let Some(value) = args.get(index) {
                        out.push_str(&value.text()?)
                    }
                }
                out.push_str(&self.property(idx, &index.to_string()).text()?);
                if out.len() > 8 * 1024 * 1024 {
                    return Err("template length limit".into());
                }
            }
            return Ok(Text(out));
        }
        if callee == Builtin("BigInt") {
            return match args.first().unwrap_or(&Undefined).text()?.parse::<i128>() {
                Ok(n) => Ok(BigInt(n)),
                Err(_) => self.raise("RangeError", "unsupported BigInt range"),
            };
        }
        if callee == Builtin("Object.getOwnPropertyDescriptors") {
            let source = args.first().cloned().unwrap_or(Undefined);
            if matches!(source, Null | Undefined) {
                return self.raise("TypeError", "missing object");
            }
            let keys = self.call(Builtin("Reflect.ownKeys"), vec![source.clone()], Undefined)?;
            let Object(id) = keys else { unreachable!() };
            let len = self.objects[id].length.unwrap_or_default();
            if len > 100000 {
                return Err("descriptor limit".into());
            }
            let mut data = ObjectData::default();
            for index in 0..len {
                let key = self.property(id, &index.to_string());
                let name = key.key()?;
                let descriptor = self.call(
                    Builtin("Object.getOwnPropertyDescriptor"),
                    vec![source.clone(), key],
                    Undefined,
                )?;
                if descriptor != Undefined {
                    data.fields.insert(name, descriptor);
                }
            }
            return Ok(self.object(data));
        }
        if callee == Builtin("Object.getOwnPropertyDescriptor") {
            let name = args.get(1).unwrap_or(&Undefined).key()?;
            let base = args.first().cloned().unwrap_or(Undefined);
            let mut fields = IndexMap::new();
            let (own, frozen, sealed, enumerable) = match &base {
                Object(i) => {
                    let obj = &self.objects[*i];
                    let length = obj.length.is_some() && name == "length";
                    let special = length || obj.constructor_prototype && name == "prototype";
                    (
                        obj.fields.contains_key(&name) || special,
                        obj.frozen,
                        obj.sealed || special,
                        !special && !(name == "name" && obj.closure.is_some()),
                    )
                }
                Host(id) => (
                    self.host.keys(*id)?.contains(&name) || self.window_slot(*id, &name).is_some(),
                    false,
                    false,
                    true,
                ),
                Null | Undefined => return self.raise("TypeError", "expected object"),
                _ => (false, false, false, false),
            };
            let slot = match base {
                Object(i) => (Some(i), 0, name.clone()),
                Host(i) => (None, i, name.clone()),
                _ => (None, 0, name.clone()),
            };
            if let Some(getter) = self.accessors.get(&slot) {
                fields.insert("get".into(), getter.clone());
                fields.insert(
                    "set".into(),
                    slot.0
                        .map_or_else(
                            || self.native_setters.get(&(slot.1, name.clone())),
                            |id| self.setters.get(&(id, name.clone())),
                        )
                        .cloned()
                        .unwrap_or(Undefined),
                );
            } else if own {
                fields.insert("value".into(), self.get_js(base, &name)?);
                fields.insert("writable".into(), Bool(!frozen));
            } else {
                return Ok(Undefined);
            }
            fields.insert("configurable".into(), Bool(!sealed && !frozen));
            fields.insert("enumerable".into(), Bool(enumerable));
            return Ok(self.object(ObjectData {
                fields,
                ..Default::default()
            }));
        }
        if callee == Builtin("Object.defineProperty") {
            let Some([target, key, descriptor]) = args.get(0..3) else {
                return self.raise("TypeError", "missing property descriptor");
            };
            let key = key.key()?;
            let slot = match target {
                Builtin(name) => (Some(self.native_slot(name)), 0, key.clone()),
                Host(id) => (None, *id, key.clone()),
                Object(id) if !self.objects[*id].frozen => (Some(*id), 0, key.clone()),
                _ => return self.raise("TypeError", "invalid property target"),
            };
            let Object(desc) = descriptor else {
                return self.raise("TypeError", "invalid descriptor");
            };
            let fields = &self.objects[*desc].fields;
            if fields.contains_key("get") || fields.contains_key("set") {
                if fields.contains_key("value") || fields.contains_key("writable") {
                    return self.raise("TypeError", "unsupported descriptor");
                }
                let getter = self.field(descriptor, "get");
                if getter != Undefined && !matches!(getter, Builtin(_) | Object(_)) {
                    return self.raise("TypeError", "getter not callable");
                }
                let setter = self.field(descriptor, "set");
                if setter != Undefined && !self.callable(&setter) {
                    return self.raise("TypeError", "setter not callable");
                }
                if let Some(id) = slot.0 {
                    if setter != Undefined {
                        self.setters.insert((id, key.clone()), setter);
                    } else {
                        self.setters.remove(&(id, key.clone()));
                    }
                } else if setter != Undefined {
                    self.native_setters.insert((slot.1, key.clone()), setter);
                } else {
                    self.native_setters.remove(&(slot.1, key.clone()));
                }
                if let Some(id) = slot.0 {
                    self.objects[id].fields.insert(key, Undefined);
                }
                self.accessors.insert(slot, getter);
            } else {
                let value = self.field(descriptor, "value");
                self.accessors.remove(&slot);
                if let Some(id) = slot.0 {
                    self.setters.remove(&(id, key.clone()));
                } else {
                    self.native_setters.remove(&(slot.1, key.clone()));
                }
                match target {
                    Object(i) => {
                        self.objects[*i].fields.insert(key, value);
                    }
                    Host(i) => self.host.set(*i, &key, value)?,
                    Builtin(name) => {
                        let id = self.native_slot(name);
                        self.objects[id].fields.insert(key, value);
                    }
                    _ => unreachable!(),
                }
            }
            return Ok(target.clone());
        }
        if matches!(callee, Builtin("Object.seal" | "Object.isSealed")) {
            let item = args.first().cloned().unwrap_or(Undefined);
            if let Object(id) = item {
                if callee == Builtin("Object.isSealed") {
                    return Ok(Bool(self.objects[id].sealed || self.objects[id].frozen));
                }
                self.objects[id].sealed = true;
            }
            return Ok(if callee == Builtin("Object.isSealed") {
                Bool(!matches!(item, Host(_) | Builtin(_)))
            } else {
                item
            });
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
            if name == "URL.parse" {
                let mut input = vec![Text(
                    self.as_string(args.first().cloned().unwrap_or(Undefined))?,
                )];
                if let Some(base) = args.get(1).filter(|v| **v != Undefined) {
                    input.push(Text(self.as_string(base.clone())?))
                }
                return self.host.invoke(None, "URL.parse", &input);
            }
            if matches!(name, "parseInt" | "parseFloat") {
                let input = self.as_string(args.first().cloned().unwrap_or(Undefined))?;
                if name == "parseFloat" {
                    return Ok(Number(numeric::parse_float(&input)));
                }
                let radix = self
                    .primitive(args.get(1).cloned().unwrap_or(Undefined))?
                    .number()?;
                return Ok(Number(numeric::parse_int(&input, radix)));
            }
            if name == "Date.parse" {
                let input = self.as_string(args.first().cloned().unwrap_or(Undefined))?;
                return Ok(Number(date::parse(&input)));
            }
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
                if name == "web:nextNode" {
                    let Some(id) = target else {
                        return self.raise("TypeError", "expected TreeWalker");
                    };
                    let root = self.host.get(id, "root")?;
                    let mask = self.host.get(id, "whatToShow")?.number()? as u32;
                    let callback = self.host.get(id, "filter")?;
                    let mut current = self.host.get(id, "currentNode")?;
                    let mut descend = true;
                    loop {
                        self.fuel = self.fuel.checked_sub(1).ok_or("traversal limit")?;
                        let Host(item) = current else { return Ok(Null) };
                        let mut next = if descend {
                            self.host.get(item, "firstChild")?
                        } else {
                            Null
                        };
                        while !matches!(next, Host(_)) {
                            if current == root {
                                return Ok(Null);
                            }
                            let Host(cursor) = current else {
                                return Ok(Null);
                            };
                            next = self.host.get(cursor, "nextSibling")?;
                            current = self.host.get(cursor, "parentNode")?;
                            self.fuel = self.fuel.checked_sub(1).ok_or("traversal limit")?;
                        }
                        current = next;
                        let Host(child) = current else { unreachable!() };
                        let kind = self.host.get(child, "nodeType")?.number()? as u32;
                        descend = true;
                        if !(1..=32).contains(&kind) || mask & (1 << (kind - 1)) == 0 {
                            continue;
                        }
                        let decision = if matches!(callback, Undefined | Null) {
                            1
                        } else {
                            let handler = if self.callable(&callback) {
                                callback.clone()
                            } else {
                                self.get_js(callback.clone(), "acceptNode")?
                            };
                            self.call(handler, vec![current.clone()], callback.clone())?
                                .number()? as u16
                        };
                        if decision == 1 {
                            self.host.set(id, "currentNode", current.clone())?;
                            return Ok(current);
                        }
                        descend = decision != 2;
                    }
                }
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
        self.scopes[env].strict |= self.program.strict_bodies.contains(body)
            || self.program.strict_bodies.contains(&self.program.root);
        if matches!(self.program.nodes[function], Node::Function(..)) {
            let receiver = if matches!(receiver, Undefined | Null) && !self.scopes[env].strict {
                self.host.global("globalThis").unwrap_or(receiver)
            } else {
                receiver
            };
            self.scopes[env].bindings.push(("this", receiver, true));
            if !params
                .iter()
                .any(|&n| matches!(self.program.nodes[n], Node::Name("arguments")))
                && self.program.argument_users.binary_search(&function).is_ok()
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
        for (i, &param) in params.iter().enumerate() {
            let value = args.get(i).cloned().unwrap_or(Undefined);
            if let Node::Spread(target) = self.program.nodes[param] {
                let rest = self.list_value(args.get(i..).unwrap_or_default().to_vec());
                self.bind_pattern(target, rest, env, false)?;
                break;
            }
            self.bind_pattern(param, value, env, false)?;
        }
        if matches!(self.program.nodes[*body], Node::Block(_)) {
            self.declare_vars(*body, env)?;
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

    fn bind_pattern(&mut self, id: Id, val: Value, env: usize, constant: bool) -> Result<()> {
        match &self.program.nodes[id] {
            Node::Name(name) => self.scopes[env].bindings.push((name, val, constant)),
            Node::Assign("=", target, default) => {
                let v = if val == Undefined {
                    self.eval(*default, env)?
                } else {
                    val
                };
                self.bind_pattern(*target, v, env, constant)?
            }
            Node::Array(ids) => {
                for (index, &target) in ids.iter().enumerate() {
                    if matches!(self.program.nodes[target], Node::Empty) {
                        continue;
                    }
                    if let Node::Spread(inner) = self.program.nodes[target] {
                        let Object(i) = val else {
                            return self.raise("TypeError", "expected array");
                        };
                        let len = self.objects[i].length.ok_or("expected array")? as usize;
                        if len > 100000 {
                            return Err("rest limit".into());
                        }
                        let values = (index..len)
                            .map(|k| self.property(i, &k.to_string()))
                            .collect();
                        let rest = self.list_value(values);
                        self.bind_pattern(inner, rest, env, constant)?;
                        break;
                    }
                    let elem = match &val {
                        Text(t) => t.chars().nth(index).map_or(Undefined, |c| Text(c.into())),
                        Host(_) | Object(_) => self.get_js(val.clone(), &index.to_string())?,
                        _ => return self.raise("TypeError", "not iterable"),
                    };
                    self.bind_pattern(target, elem, env, constant)?;
                }
            }
            Node::Object(pairs) => {
                if matches!(val, Undefined | Null) {
                    return self.raise("TypeError", "cannot destructure");
                }
                let mut used = std::collections::HashSet::new();
                for &(key, target) in pairs {
                    let v = if matches!(self.program.nodes[key], Node::Empty) {
                        let mut data = ObjectData::default();
                        if let Object(i) = val {
                            let keys = self.objects[i].fields.keys().cloned().collect::<Vec<_>>();
                            for key in keys {
                                if !used.contains(&key) {
                                    data.fields
                                        .insert(key.clone(), self.get_js(val.clone(), &key)?);
                                }
                            }
                        }
                        self.object(data)
                    } else {
                        let field = self.eval(key, env)?.key()?;
                        let v = self.get_js(val.clone(), &field)?;
                        used.insert(field);
                        v
                    };
                    self.bind_pattern(target, v, env, constant)?
                }
            }
            _ => return Err("invalid binding".into()),
        }
        Ok(())
    }
    fn loop_done(&mut self, id: Id) -> bool {
        if self.returning.is_some() {
            return true;
        }
        let Some((again, label)) = self.jump else {
            return false;
        };
        if let Some(name) = label {
            if !self
                .program
                .nodes
                .iter()
                .any(|n| matches!(n,Node::Label(k,body) if *k==name&&*body==id))
            {
                return true;
            }
        }
        self.jump = None;
        !again
    }
    fn check_depth(&self) -> Result<()> {
        let fallback = if cfg!(debug_assertions) { 29 } else { 64 };
        if self.fuel == 0 {
            return Err("execution limit".into());
        }
        if self.scopes.len() + self.objects.len() > 200_000 {
            return Err("object limit".into());
        }
        if self.depth >= fallback
            && (self.depth >= 2048 || self.host.stack_headroom().is_none_or(|n| n < 768 * 1024))
        {
            return Err("EngineError VM stack".into());
        }
        Ok(())
    }
    fn eval(&mut self, id: Id, env: usize) -> Result<Value> {
        self.check_depth()?;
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

    fn as_string(&mut self, value: Value) -> Result<String> {
        match value {
            Object(id) => {
                let method = self.get_js(Object(id), "toString")?;
                if matches!(method, Undefined | Builtin("Object.toString")) {
                    return self.default_text(id)?.text();
                }
                if self.callable(&method) {
                    let result = self.call(method, vec![], value.clone())?;
                    if !matches!(result, Object(_) | Builtin(_) | Host(_)) {
                        return result.text();
                    }
                }
                let fallback = self.get_js(value.clone(), "valueOf")?;
                if self.callable(&fallback) {
                    let result = self.call(fallback, vec![], value)?;
                    if !matches!(result, Object(_) | Builtin(_) | Host(_)) {
                        return result.text();
                    }
                }
                self.raise("TypeError", "object has no primitive value")
            }
            Host(i) => match self.host.get(i, "toString")? {
                Undefined => Ok("[object Object]".into()),
                method => self.call(method, vec![], Host(i))?.text(),
            },
            Builtin(name) => Ok(format!(
                "function {}() {{ [native code] }}",
                name.rsplit(['.', ':']).next().unwrap_or("")
            )),
            Symbol(_) => self.raise("TypeError", "cannot convert symbol to string"),
            _ => value.text(),
        }
    }
    fn primitive(&mut self, value: Value) -> Result<Value> {
        let Object(id) = value else { return Ok(value) };
        for key in ["valueOf", "toString"] {
            match self.get_js(value.clone(), key)? {
                Undefined | Builtin("Object.valueOf") if key == "valueOf" => {
                    if let Some(ms) = self.objects[id].date {
                        return Ok(Number(ms));
                    }
                    if let Some(v) = self.objects[id].primitive.as_deref() {
                        return Ok(v.clone());
                    }
                }
                Undefined | Builtin("Object.toString") => return self.default_text(id),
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

    fn error_value(&mut self, kind: &'static str, reason: &str) -> Value {
        let prototype = Some(self.error_prototype(kind));
        let error = self.object(ObjectData {
            prototype,
            fields: IndexMap::from([
                ("name".into(), Text(kind.into())),
                ("message".into(), Text(reason.into())),
            ]),
            error: Some(kind),
            ..Default::default()
        });
        error
    }
    fn raise<T>(&mut self, kind: &'static str, reason: &str) -> Result<T> {
        self.thrown = Some(self.error_value(kind, reason));
        Err(format!("{kind}: {reason}"))
    }

    fn instance_of(&mut self, object: Value, constructor: Value) -> Result<Value> {
        let target = match constructor {
            Builtin(name) => {
                if let Host(id) = object {
                    return Ok(Bool(self.host.host_instance(id, name)));
                }
                if matches!(name, "Set" | "Map" | "WeakMap" | "WeakSet") {
                    return Ok(Bool(
                        matches!(object,Object(i) if self.collections.get(&i).is_some_and(|c|c.kind==name)),
                    ));
                }
                if name == "Intl.Collator" {
                    return Ok(Bool(
                        matches!(object,Object(i) if self.collators.contains_key(&i)),
                    ));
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
            Object(i) if self.objects[i].closure.is_some() => self.constructor_prototype(i),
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

    // Instantiate var declarations throughout a script or function body,
    // including untaken branches. Nested functions have their own scope.
    fn declare_vars(&mut self, root: Id, env: usize) -> Result<()> {
        use Node as N;
        let mut todo = vec![root];
        let mut slots = HashMap::new();
        while let Some(node) = todo.pop() {
            self.fuel = self.fuel.checked_sub(1).ok_or("declaration limit")?;
            match &self.program.nodes[node] {
                N::Block(items) | N::Group(items) => todo.extend(items.iter().copied()),
                N::Label(_, body) | N::DoWhile(body, _) => todo.push(*body),
                N::If(_, yes, no) => {
                    todo.push(*yes);
                    todo.extend(*no)
                }
                N::Try(body, catch, finally) => {
                    todo.push(*body);
                    if let Some((_, block)) = catch {
                        todo.push(*block)
                    }
                    todo.extend(*finally)
                }
                N::Switch(_, cases) => {
                    for (_, items) in cases {
                        todo.extend(items.iter().copied())
                    }
                }
                N::Loop(init, _, _, body) => {
                    todo.extend(*init);
                    todo.push(*body)
                }
                N::Iterate(_, _, _, body, _) => todo.push(*body),
                N::Declare("var", names) => {
                    for &(name, _) in names {
                        if slots.is_empty() {
                            slots.extend(
                                self.scopes[env]
                                    .bindings
                                    .iter()
                                    .enumerate()
                                    .map(|(i, b)| (b.0, i)),
                            );
                        }
                        if !slots.contains_key(name) {
                            slots.insert(name, self.scopes[env].bindings.len());
                            let old = if env == 0 {
                                self.window_vars.insert(name);
                                self.host.global(name).unwrap_or(Undefined)
                            } else {
                                Undefined
                            };
                            self.scopes[env].bindings.push((name, old, false))
                        }
                    }
                }
                _ => {}
            }
        }
        if !slots.is_empty() {
            self.scopes[env].var_slots = Some(Box::new(slots));
        }
        Ok(())
    }
    fn construct_error(&mut self, name: &'static str, values: Vec<Value>) -> Result<Value> {
        let aggregate = name == "AggregateError";
        let msg = match values.get(usize::from(aggregate)) {
            None | Some(Undefined) => String::new(),
            Some(v) => self.as_string(v.clone())?,
        };
        let error = self.error_value(name, &msg);
        if let Object(id) = error {
            if let Some(Object(opt)) = values.get(1 + usize::from(aggregate)) {
                if self.objects[*opt].fields.contains_key("cause") {
                    let cause = self.get_js(Object(*opt), "cause")?;
                    self.objects[id].fields.insert("cause".into(), cause);
                }
            }
            if aggregate {
                let errors =
                    self.iterable_values(values.first().unwrap_or(&Undefined), false, &Undefined)?;
                let list = self.list_value(errors);
                self.objects[id].fields.insert("errors".into(), list);
            }
        }
        return Ok(error);
    }
    fn run(&mut self, id: Id, env: usize) -> Result<Value> {
        use Node as N;
        let node = &self.program.nodes[id];
        let (callee, args) = match node {
            N::Call(callee, args) | N::Construct(callee, args) => (callee, args),
            _ => return self.expression(id, env),
        };

        if matches!(self.program.nodes[*callee], N::Name("super")) {
            let (i, k) = self
                .lookup(env, "*parent*")
                .ok_or("super outside derived constructor")?;
            let target = self.binding(i, k);
            let (i, k) = self.lookup(env, "this").ok_or("missing receiver")?;
            let receiver = self.binding(i, k);
            let values = args
                .iter()
                .map(|&id| self.eval(id, env))
                .collect::<Result<_>>()?;
            return self.call_parent(target, values, receiver);
        }
        let (function, receiver, method) = if let N::Member(base, key) = self.program.nodes[*callee]
        {
            let receiver = self.eval(base, env)?;
            let super_call = matches!(self.program.nodes[base], N::Name("super"));
            let key = self.eval(key, env)?.key()?;
            let func = match receiver {
                _ if matches!(key.as_str(), "apply" | "call" | "bind")
                    && self.callable(&receiver) =>
                {
                    match key.as_str() {
                        "apply" => Builtin("apply"),
                        "call" => Builtin("call"),
                        _ => Builtin("bind"),
                    }
                }
                Builtin(name)
                    if self
                        .native_slots
                        .get(name)
                        .is_some_and(|&id| self.objects[id].fields.contains_key(&key)) =>
                {
                    self.get_js(Object(self.native_slots[name]), &key)?
                }
                Host(i)
                    if matches!(key.as_str(), "indexOf" | "slice" | "forEach" | "join")
                        && self.host.get(i, &key)? == Undefined
                        && matches!(self.host.get(i, "length")?, Number(_)) =>
                {
                    match key.as_str() {
                        "indexOf" => Builtin("Array.indexOf"),
                        "slice" => Builtin("Array.slice"),
                        "forEach" => Builtin("Array.forEach"),
                        _ => Builtin("Array.join"),
                    }
                }
                Object(i)
                    if self.collections.contains_key(&i)
                        || self.collection_iterators.contains_key(&i) =>
                {
                    self.get_js(receiver.clone(), &key)?
                }
                Object(i)
                    if self.objects[i].length.is_some()
                        && matches!(self.property(i, &key), Undefined)
                        && matches!(
                            key.as_str(),
                            "map"
                                | "sort"
                                | "forEach"
                                | "reduce"
                                | "reduceRight"
                                | "some"
                                | "every"
                                | "find"
                                | "findIndex"
                                | "filter"
                                | "join"
                                | "push"
                                | "concat"
                                | "pop"
                                | "shift"
                                | "splice"
                                | "unshift"
                                | "indexOf"
                                | "includes"
                                | "slice"
                                | "toString"
                                | "toLocaleString"
                        ) =>
                {
                    let values = args
                        .iter()
                        .map(|&id| self.eval(id, env))
                        .collect::<Result<_>>()?;
                    return self.array_method(&key, i, values);
                }
                Number(n) if key == "toLocaleString" => {
                    let values = args
                        .iter()
                        .map(|&id| self.eval(id, env))
                        .collect::<Result<Vec<_>>>()?;
                    return self.format_decimal(n, &values);
                }
                Number(n) if key == "toString" => {
                    let values = args
                        .iter()
                        .map(|&id| self.eval(id, env))
                        .collect::<Result<Vec<_>>>()?;
                    let radix = match values.first() {
                        None | Some(Undefined) => 10,
                        Some(x) => x.number()?.trunc() as u32,
                    };
                    if !(2..=36).contains(&radix) {
                        return self.raise("RangeError", "invalid radix");
                    }
                    if radix == 10 || !n.is_finite() || n == 0. {
                        return Ok(Text(Number(n).text()?));
                    }
                    let mut digits = vec![];
                    let mut integer = n.abs().floor();
                    loop {
                        let digit = (integer % radix as f64) as u32;
                        digits.push(char::from_digit(digit, radix).ok_or("radix digit")?);
                        integer = (integer / radix as f64).floor();
                        if integer == 0. {
                            break;
                        }
                    }
                    if n.is_sign_negative() {
                        digits.push('-')
                    }
                    digits.reverse();
                    let mut fraction = n.abs().fract();
                    if fraction != 0. {
                        digits.push('.')
                    }
                    for _ in 0..1074 {
                        if fraction == 0. {
                            break;
                        }
                        fraction *= radix as f64;
                        digits.push(char::from_digit(fraction as u32, radix).ok_or("radix digit")?);
                        fraction = fraction.fract()
                    }
                    return Ok(Text(digits.into_iter().collect()));
                }
                Text(ref text) => {
                    let values = args
                        .iter()
                        .map(|&id| self.eval(id, env))
                        .collect::<Result<Vec<_>>>()?;
                    let arg = values.first().unwrap_or(&Undefined);
                    if matches!(
                        key.as_str(),
                        "indexOf" | "lastIndexOf" | "includes" | "startsWith" | "endsWith"
                    ) {
                        return self.string_lookup(text, &key, values);
                    }
                    if matches!(key.as_str(), "replace" | "replaceAll") {
                        return self.string_replace(text, values, key == "replaceAll");
                    }
                    if key == "search" {
                        let pattern = match arg {
                            Object(i) if self.regexes.contains_key(i) => arg.clone(),
                            Undefined => self.regexp("", "")?,
                            _ => {
                                let src = self.as_string(arg.clone())?;
                                self.regexp(&src, "")?
                            }
                        };
                        let Object(id) = pattern else { unreachable!() };
                        let first = self.regexes[&id]
                            .find(text)
                            .filter(|m| !self.property(id, "sticky").truth() || m.start() == 0);
                        return Ok(Number(
                            first.map_or(-1., |m| text[..m.start()].encode_utf16().count() as f64),
                        ));
                    }
                    if key == "match" {
                        let pattern = match arg {
                            Object(id) if self.regexes.contains_key(id) => arg.clone(),
                            _ => self.call(Builtin("RegExp"), vec![arg.clone()], Undefined)?,
                        };
                        let Object(id) = pattern else { unreachable!() };
                        if !self.property(id, "global").truth() {
                            return self.regexp_execute(pattern, text.clone(), false);
                        }
                        self.objects[id]
                            .fields
                            .insert("lastIndex".into(), Number(0.));
                        let mut items = vec![];
                        let mut cursor = 0;
                        let re = &self.regexes[&id];
                        for m in re.find_iter(text) {
                            if items.len() >= 100000 {
                                return Err("array limit".into());
                            }
                            if self.property(id, "sticky").truth() && m.start() != cursor {
                                break;
                            }
                            cursor = m.end();
                            items.push(Text(text[m.range()].to_owned()))
                        }
                        return Ok(if items.is_empty() {
                            Null
                        } else {
                            self.list_value(items)
                        });
                    }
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
                            let len = values
                                .get(1)
                                .map_or(Ok(usize::MAX), |n| n.number().map(|n| n as usize))?;
                            Text(chars.into_iter().skip(start).take(len).collect())
                        }
                        "slice" | "substring" => {
                            let chars = text.encode_utf16().collect::<Vec<_>>();
                            let len = chars.len() as i64;
                            let position = |value: &Value| -> Result<usize> {
                                if value == &Undefined {
                                    return Ok(0);
                                }
                                let offset = value.number()? as i64;
                                Ok(if key == "slice" && offset < 0 {
                                    (len + offset).max(0)
                                } else {
                                    offset.clamp(0, len)
                                } as usize)
                            };
                            let mut left = position(arg)?;
                            let mut right = match values.get(1) {
                                None | Some(Undefined) => len as usize,
                                Some(x) => position(x)?,
                            };
                            if key == "substring" && left > right {
                                std::mem::swap(&mut left, &mut right)
                            }
                            let units = &chars[left..right.max(left)];
                            String::from_utf16(units).map_or_else(|_| Units(units.to_vec()), Text)
                        }
                        "toString" | "toLocaleString" | "valueOf" => receiver.clone(),
                        "concat" => {
                            let mut output = text.clone();
                            for x in values {
                                let s = self.primitive(x)?.text()?;
                                if output.len() + s.len() > 8 * 1024 * 1024 {
                                    return Err("string limit".into());
                                }
                                output.push_str(&s)
                            }
                            Text(output)
                        }
                        "charCodeAt" | "charAt" | "codePointAt" => {
                            let pos = if *arg == Undefined {
                                0
                            } else {
                                arg.number()?.trunc() as i64
                            };
                            let mut iter = text.encode_utf16().skip(pos.max(0) as usize);
                            match (key.as_str(), if pos < 0 { None } else { iter.next() }) {
                                ("charAt", Some(c)) => {
                                    String::from_utf16(&[c]).map_or(Units(vec![c]), Text)
                                }
                                ("charAt", None) => Text(String::new()),
                                ("charCodeAt", None) => Number(f64::NAN),
                                ("codePointAt", None) => Undefined,
                                ("codePointAt", Some(hi @ 0xd800..=0xdbff)) => match iter.next() {
                                    Some(lo @ 0xdc00..=0xdfff) => Number(
                                        (0x10000
                                            + ((hi as u32 - 0xd800) << 10)
                                            + (lo as u32 - 0xdc00))
                                            as f64,
                                    ),
                                    _ => Number(hi as f64),
                                },
                                (_, Some(c)) => Number(c as f64),
                                _ => unreachable!(),
                            }
                        }
                        "trim" => Text(text.trim().to_owned()),
                        "split" => {
                            let parts = match arg {
                                Undefined => vec![text.clone()],
                                Text(s) if s.is_empty() => {
                                    text.chars().take(100001).map(|c| c.to_string()).collect()
                                }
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
                Object(i) if key == "toString" && matches!(self.property(i, &key), Undefined) => {
                    Builtin("toString")
                }
                Object(i)
                    if self.objects[i].date.is_some() && self.property(i, &key) == Undefined =>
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
                            let ms = date::clip(values.first().unwrap_or(&Undefined).number()?);
                            self.objects[i].date = Some(ms);
                            Ok(Number(ms))
                        }
                        _ => Err(format!("unsupported date method {key}")),
                    };
                }
                Object(i) if key == "hasOwnProperty" && self.property(i, &key) == Undefined => {
                    Builtin("Object.hasOwnProperty")
                }
                Object(i) => self.read(&Place::Field(i, key.clone()))?,
                Host(i) => {
                    let method = self.get_js(Host(i), &key)?;
                    if method == Undefined
                        && matches!(key.as_str(), "indexOf" | "forEach" | "slice" | "join")
                    {
                        let len = self.host.get(i, "length")?;
                        if let Number(n) = len {
                            if n.is_finite() && (0.0..=100000.).contains(&n) {
                                let args = args
                                    .iter()
                                    .map(|&id| self.eval(id, env))
                                    .collect::<Result<Vec<_>>>()?;
                                let values = (0..n as usize)
                                    .map(|pos| self.host.get(i, &pos.to_string()))
                                    .collect::<Result<_>>()?;
                                let Object(id) = self.list_value(values) else {
                                    unreachable!()
                                };
                                return self.array_method(&key, id, args);
                            }
                        }
                    }
                    if method == Undefined && key == "toString" {
                        Builtin("Object.toString")
                    } else {
                        method
                    }
                }
                Builtin("Symbol") if key == "for" => Builtin("Symbol.for"),
                Builtin("Symbol") if key == "keyFor" => Builtin("Symbol.keyFor"),
                Bool(_) | Symbol(_) | Builtin(_)
                    if matches!(key.as_str(), "toString" | "toLocaleString") =>
                {
                    Builtin("primitive.toString")
                }
                Builtin("Boolean") if key == "toString" => Builtin("toString"),
                Builtin("new:AbortSignal") if key == "any" => Builtin("web:signalAny"),
                Builtin("new:AbortSignal") if key == "abort" => Builtin("web:signalAbort"),
                Builtin("new:AbortSignal") if key == "timeout" => Builtin("web:signalTimeout"),
                Builtin("new:Uint8Array") if key == "of" => Builtin("bytes.of"),
                Builtin("new:URL") if key == "createObjectURL" => Builtin("web:createObjectURL"),
                Builtin("new:URL") if key == "revokeObjectURL" => Builtin("web:revokeObjectURL"),
                Builtin("Object") if key == "create" => Builtin("Object.create"),
                Builtin("Object") if key == "getPrototypeOf" => Builtin("Object.getPrototypeOf"),
                Builtin("Object") if key == "setPrototypeOf" => Builtin("Object.setPrototypeOf"),
                Builtin("Object") if key == "assign" => Builtin("Object.assign"),
                Builtin("Object") if key == "fromEntries" => Builtin("Object.fromEntries"),
                Builtin("Object") if key == "entries" => Builtin("Object.entries"),
                Builtin("Object") if key == "values" => Builtin("Object.values"),
                Builtin("Object") if key == "hasOwn" => Builtin("Object.hasOwn"),
                Builtin("Object") if key == "keys" => Builtin("Object.keys"),
                Builtin("Reflect") if key == "ownKeys" => Builtin("Reflect.ownKeys"),
                Builtin("Object") if key == "getOwnPropertyNames" => {
                    Builtin("Object.getOwnPropertyNames")
                }
                Builtin("Object") if key == "getOwnPropertySymbols" => {
                    Builtin("Object.getOwnPropertySymbols")
                }
                Builtin("Object") if key == "getOwnPropertyDescriptors" => {
                    Builtin("Object.getOwnPropertyDescriptors")
                }
                Builtin("Object") if key == "getOwnPropertyDescriptor" => {
                    Builtin("Object.getOwnPropertyDescriptor")
                }
                Builtin("Object") if key == "defineProperties" => {
                    Builtin("Object.defineProperties")
                }
                Builtin("Promise") if key == "prototype" => self.promise_prototype(),
                Builtin("Promise") => Self::promise_static(&key),
                Builtin("Object") if key == "defineProperty" => Builtin("Object.defineProperty"),
                Builtin("Object") if key == "isFrozen" => Builtin("Object.isFrozen"),
                Builtin("Object") if key == "seal" => Builtin("Object.seal"),
                Builtin("Object") if key == "isSealed" => Builtin("Object.isSealed"),
                Builtin("Object") if key == "freeze" => Builtin("Object.freeze"),
                Builtin("String") if key == "fromCharCode" => Builtin("String.fromCharCode"),
                Builtin("String") if key == "fromCodePoint" => Builtin("String.fromCodePoint"),
                Builtin("Number") if key == "parseInt" => Builtin("parseInt"),
                Builtin("Number") if key == "parseFloat" => Builtin("parseFloat"),
                Builtin("Number") if key == "isNaN" => Builtin("Number.isNaN"),
                Builtin("Number") if key == "isFinite" => Builtin("Number.isFinite"),
                Builtin("Number") if key == "isInteger" => Builtin("Number.isInteger"),
                Builtin("Number") if key == "isSafeInteger" => Builtin("Number.isSafeInteger"),
                Builtin("new:Uint8Array") if key == "of" => Builtin("bytes.of"),
                Builtin("new:ArrayBuffer") if key == "isView" => Builtin("ArrayBuffer.isView"),
                Builtin("Array") if key == "isArray" => Builtin("Array.isArray"),
                Builtin("Array") if key == "from" => Builtin("Promise.arrayFrom"),
                Builtin("JSON") => match key.as_str() {
                    "parse" => Builtin("JSON.parse"),
                    "stringify" => Builtin("JSON.stringify"),
                    _ => Undefined,
                },
                Builtin("new:MediaSource") if key == "isTypeSupported" => Builtin("web:supports"),
                Builtin("Date") if key == "parse" => Builtin("Date.parse"),
                Builtin("Date") if key == "now" => Builtin("Date.now"),
                Builtin("new:URL") if key == "parse" => Builtin("URL.parse"),
                Builtin("Intl") => match key.as_str() {
                    "Collator" => Builtin("Intl.Collator"),
                    "getCanonicalLocales" => Builtin("Intl.canonical"),
                    _ => Undefined,
                },
                Builtin("Math") => Self::math_member(&key),
                _ => Undefined,
            };
            let receiver = if super_call {
                let (s, i) = self.lookup(env, "this").ok_or("super receiver")?;
                self.binding(s, i)
            } else {
                receiver
            };
            (func, receiver, Some(key))
        } else {
            (self.eval(*callee, env)?, Undefined, None)
        };
        let mut values = Vec::with_capacity(args.len());
        for &id in args {
            if let N::Spread(source) = self.program.nodes[id] {
                let value = self.eval(source, env)?;
                // Dense spreads use the argument budget directly. Promise
                // iteration has a smaller cap on eagerly retained items.
                if let Object(i) = value {
                    if let Some(len) = self.objects[i].length {
                        if self.get_js(value.clone(), &Symbol(0).key()?)? == Builtin("Array.values")
                        {
                            if values.len() + len as usize > 65535 {
                                return Err("EngineError VM stack: argument limit".into());
                            }
                            values.reserve(len as usize);
                            for index in 0..len {
                                values.push(self.get_js(value.clone(), &index.to_string())?);
                            }
                            continue;
                        }
                    }
                }
                let spread = self.iterable_values(&value, false, &Undefined)?;
                if values.len().saturating_add(spread.len()) > 65535 {
                    return Err("EngineError VM stack: argument limit".into());
                }
                values.extend(spread);
            } else {
                values.push(self.eval(id, env)?)
            }
        }
        if function == Undefined {
            if let Some(key) = method {
                if key.len() <= 96
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
                {
                    return self.raise("TypeError", &format!("method {key} is not callable"));
                }
                return self.raise("TypeError", "method not callable");
            }
        }
        if let Builtin(kind @ ("Set" | "Map" | "WeakMap" | "WeakSet")) = function {
            if !matches!(node, N::Construct(..)) {
                return self.raise("TypeError", "collection requires new");
            }
            return self.construct_collection(kind, values.first());
        }
        if matches!(function, Builtin("RegExp" | "Intl.Collator")) {
            return self.call(function, values, receiver);
        }
        if function == Builtin("Symbol") && matches!(node, N::Construct(..)) {
            return self.raise("TypeError", "Symbol is not a constructor");
        }
        if matches!(function, Builtin("String" | "Number"))
            && matches!(values.first(), Some(Object(_)))
        {
            values[0] = self.primitive(values[0].clone())?;
        }
        if function == Builtin("String") {
            if let Some(Symbol(i)) = values.first() {
                return Ok(Text(format!(
                    "Symbol({})",
                    self.symbols[*i].as_deref().unwrap_or("")
                )));
            }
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
            if header_items.len() != 1 || !matches!(header.nodes[header_items[0]], N::Function(..))
            {
                return Err("bad parameters".into());
            }
            let function = store.compile(format!("(function({params}\n){{\n{body}\n}})"))?;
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
                [Object(i)] if self.objects[*i].date.is_some() => self.objects[*i].date.unwrap(),
                [v] => match self.primitive(v.clone())? {
                    Text(input) => date::parse(&input),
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
                    let mut parts = vec![self.field(values.get(1).unwrap_or(&Undefined), "type")];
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
        if let Builtin(name) = function {
            if let Some(kind) = name.strip_prefix("new:").filter(|n| n.ends_with("Array")) {
                if !matches!(node, N::Construct(..)) {
                    return self.raise("TypeError", "typed array requires new");
                }
                if let Some(Object(id)) = values.first() {
                    let size = self.objects[*id].length.unwrap_or_default();
                    if size > 100000 {
                        return Err("typed array limit".into());
                    }
                    let Host(view) = self.host.invoke(None, kind, &[Number(size as f64)])? else {
                        return Err("invalid view".into());
                    };
                    for k in 0..size {
                        let key = k.to_string();
                        let item = self.get_js(Object(*id), &key)?;
                        self.host.set(view, &key, item)?;
                    }
                    return Ok(Host(view));
                }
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
        if let Builtin(
            name @ ("AggregateError" | "URIError" | "SyntaxError" | "EvalError" | "RangeError"
            | "TypeError" | "ReferenceError" | "Error"),
        ) = function
        {
            return self.construct_error(name, values);
        }
        if function == Builtin("Promise") {
            if !matches!(node, N::Construct(..)) {
                return self.raise("TypeError", "Promise requires new");
            }
            return self.construct_promise(values);
        }
        if function == Builtin("Array") {
            if let [Number(size)] = values.as_slice() {
                if !size.is_finite() || *size < 0. || *size > u32::MAX as f64 || size.fract() != 0.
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
                    primitive: Some(Box::new(v.clone())),
                    ..Default::default()
                })),
            };
        }
        if matches!(node, N::Construct(..)) {
            if let Builtin(name @ ("Number" | "String" | "Boolean")) = function {
                let primitive = builtin(name, &values)?;
                return Ok(self.object(ObjectData {
                    primitive: Some(Box::new(primitive)),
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
                Object(i) => match self.constructor_prototype(i) {
                    Object(proto) => Some(proto),
                    _ => None,
                },
                _ => None,
            };
            let obj = self.object(ObjectData {
                prototype,
                ..Default::default()
            });
            if let Object(id) = function {
                if self.classes.contains_key(&id) {
                    return self.initialize_instance(id, values, obj);
                }
            }
            let result = self.call(function, values, obj.clone())?;
            if matches!(result, Object(_) | Builtin(_)) {
                Ok(result)
            } else {
                Ok(obj)
            }
        } else {
            self.call(function, values, receiver)
        }
    }
    fn expression(&mut self, id: Id, env: usize) -> Result<Value> {
        use Node as N;
        let node = &self.program.nodes[id];
        Ok(match node {
            N::Yield(child) => return self.yield_value(*child, env),
            N::Iterate(kind, key, source, body, asynchronous) => {
                return self.iterate(*kind, key, *source, *body, *asynchronous, env, id)
            }
            N::Await(child) => return self.await_value(*child, env),
            N::Keys(expr) => {
                let base = self.eval(*expr, env)?;
                let keys = self.own_keys(&base)?.into_iter().map(Text).collect();
                self.list_value(keys)
            }
            N::Deferred(body) => {
                let key = (self.program as *const Program as usize, id);
                let program = if let Some(&cached) = self.compiled.get(&key) {
                    cached
                } else {
                    let slots = &self
                        .dynamic
                        .ok_or("code store required for large bundles")?
                        .bodies;
                    let storage = slots
                        .get(self.compiled.len())
                        .ok_or("compiled function limit")?;
                    let remaining = 1_000_000usize.saturating_sub(self.compiled_nodes);
                    let compiled = body.parse(remaining)?;
                    self.compiled_nodes += compiled.nodes.len();
                    storage
                        .set(Box::new(compiled))
                        .map_err(|_| "compiled body slot busy")?;
                    let compiled = storage.get().unwrap().as_ref();
                    self.compiled.insert(key, compiled);
                    compiled
                };
                let outer = std::mem::replace(&mut self.program, program);
                let result = self.eval(program.root, env);
                self.program = outer;
                return result;
            }
            N::Group(items) => {
                for &it in items {
                    self.eval(it, env)?;
                }
                Undefined
            }
            N::DynamicImport(code) => {
                let spec = self.eval(*code, env)?.text()?;
                let base = self
                    .lookup(env, "import.meta")
                    .map(|(i, k)| self.field(&self.binding(i, k), "url"))
                    .unwrap_or(Undefined);
                self.import_module(spec, base)?
            }
            N::Class(def) => self.define_class(def, env)?,
            N::Private(key) => {
                let (scope, slot) = self
                    .lookup(env, "*class*")
                    .ok_or("private name outside class")?;
                let Object(brand) = self.binding(scope, slot) else {
                    return Err("missing class binding".into());
                };
                Text(format!("\0{brand}#{key}"))
            }
            N::RegExp(pattern, flags) => self.regexp(pattern, flags)?,
            N::Unpack(kind, pattern, init) => {
                let input = self.eval(*init, env)?;
                self.bind_pattern(*pattern, input, env, *kind == "const")?;
                Undefined
            }
            N::Number(v) => Number(*v),
            N::BigInt(n) => BigInt(*n),
            N::Delegate(child) => return self.delegate(*child, env),
            N::TemplateSite(cooked, raw) => {
                let Object(items) = self.eval(*cooked, env)? else {
                    unreachable!()
                };
                let Object(literal) = self.eval(*raw, env)? else {
                    unreachable!()
                };
                self.objects[literal].frozen = true;
                self.objects[items]
                    .fields
                    .insert("raw".into(), Object(literal));
                self.objects[items].frozen = true;
                Object(items)
            }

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
                    if self.resolve_slot(scope, slot).is_none() {
                        return self.raise("ReferenceError", name);
                    }
                    return Ok(self.binding(scope, slot));
                }
                if let Some(value) = self.host.global(name) {
                    return Ok(value);
                }
                match self.intrinsic(name) {
                    Some(v) => v,
                    None => return self.raise("ReferenceError", name),
                }
            }
            N::Named(name, inner) => {
                let local = self.scope(env, false);
                let value = self.eval(*inner, local)?;
                self.scopes[local]
                    .bindings
                    .push((name, value.clone(), true));
                value
            }
            N::Setter(_) => return Err("invalid setter".into()),
            N::Function(..) | N::Arrow(..) | N::Async(..) | N::AsyncGenerator(..) => {
                self.captures += 1;
                self.object(ObjectData {
                    constructor_prototype: matches!(node, N::Function(..)),
                    script: Some(self.program),
                    closure: Some((id, env)),
                    ..Default::default()
                })
            }
            N::Call(..) | N::Construct(..) => unreachable!("call dispatched separately"),
            N::Member(base, key) => {
                let obj = self.eval(*base, env)?;
                let key = self.eval(*key, env)?.key()?;
                match obj {
                    _ if self.callable(&obj)
                        && matches!(key.as_str(), "call" | "apply" | "bind") =>
                    {
                        match key.as_str() {
                            "apply" => Builtin("apply"),
                            "call" => Builtin("call"),
                            _ => Builtin("bind"),
                        }
                    }
                    Object(i) if key == "hasOwnProperty" && self.property(i, &key) == Undefined => {
                        Builtin("Object.hasOwnProperty")
                    }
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
                    Builtin(name)
                        if self
                            .native_slots
                            .get(name)
                            .is_some_and(|&id| self.objects[id].fields.contains_key(&key)) =>
                    {
                        self.get_js(Object(self.native_slots[name]), &key)?
                    }
                    Builtin(
                        name @ ("Function" | "Array" | "RegExp" | "Number" | "String" | "Boolean"
                        | "Date"),
                    ) if key == "prototype" => self.native_prototype(name),
                    Builtin(
                        name @ ("AggregateError" | "SyntaxError" | "URIError" | "EvalError"
                        | "TypeError" | "RangeError" | "ReferenceError" | "Error"),
                    ) if key == "prototype" => Object(self.error_prototype(name)),
                    Builtin(kind @ ("Set" | "Map" | "WeakSet" | "WeakMap"))
                        if key == "prototype" =>
                    {
                        Object(self.collection_prototype(kind))
                    }
                    Builtin("Object") if key == "prototype" => self.object_prototype(),
                    Builtin("new:ArrayBuffer") if key == "isView" => Builtin("ArrayBuffer.isView"),
                    Builtin("Date") if key == "parse" => Builtin("Date.parse"),
                    Builtin("Date") if key == "now" => Builtin("Date.now"),
                    Builtin("new:URL") if key == "parse" => Builtin("URL.parse"),
                    Builtin("JSON") => match key.as_str() {
                        "parse" => Builtin("JSON.parse"),
                        "stringify" => Builtin("JSON.stringify"),
                        _ => Undefined,
                    },
                    Builtin("Array") if key == "isArray" => Builtin("Array.isArray"),
                    Builtin("Array") if key == "from" => Builtin("Promise.arrayFrom"),
                    Builtin("Object") if key == "seal" => Builtin("Object.seal"),
                    Builtin("Object") if key == "freeze" => Builtin("Object.freeze"),
                    Builtin("Object") if key == "isSealed" => Builtin("Object.isSealed"),
                    Builtin("Object") if key == "create" => Builtin("Object.create"),
                    Builtin("Object") if key == "getPrototypeOf" => {
                        Builtin("Object.getPrototypeOf")
                    }
                    Builtin("Object") if key == "setPrototypeOf" => {
                        Builtin("Object.setPrototypeOf")
                    }
                    Builtin("Object") if key == "assign" => Builtin("Object.assign"),
                    Builtin("Object") if key == "fromEntries" => Builtin("Object.fromEntries"),
                    Builtin("Object") if key == "entries" => Builtin("Object.entries"),
                    Builtin("Object") if key == "values" => Builtin("Object.values"),
                    Builtin("Object") if key == "hasOwn" => Builtin("Object.hasOwn"),
                    Builtin("Object") if key == "keys" => Builtin("Object.keys"),
                    Builtin("Reflect") if key == "ownKeys" => Builtin("Reflect.ownKeys"),
                    Builtin("Object") if key == "getOwnPropertyNames" => {
                        Builtin("Object.getOwnPropertyNames")
                    }
                    Builtin("Object") if key == "getOwnPropertySymbols" => {
                        Builtin("Object.getOwnPropertySymbols")
                    }
                    Builtin("Object") if key == "getOwnPropertyDescriptors" => {
                        Builtin("Object.getOwnPropertyDescriptors")
                    }
                    Builtin("Object") if key == "getOwnPropertyDescriptor" => {
                        Builtin("Object.getOwnPropertyDescriptor")
                    }
                    Builtin("Object") if key == "defineProperties" => {
                        Builtin("Object.defineProperties")
                    }
                    Builtin("Object") if key == "defineProperty" => {
                        Builtin("Object.defineProperty")
                    }
                    Builtin("Symbol") if key == "for" => Builtin("Symbol.for"),
                    Builtin("Symbol") if key == "keyFor" => Builtin("Symbol.keyFor"),
                    Builtin("Symbol") => match key.as_str() {
                        "iterator" => Symbol(0),
                        "species" => Symbol(1),
                        "asyncIterator" => Symbol(2),
                        "toStringTag" => Symbol(3),
                        _ => Undefined,
                    },
                    Builtin("Promise") if key == "prototype" => self.promise_prototype(),
                    Builtin("Promise") => Self::promise_static(&key),
                    Builtin("String") if key == "raw" => Builtin("String.raw"),
                    Builtin("String") if key == "fromCharCode" => Builtin("String.fromCharCode"),
                    Builtin("String") if key == "fromCodePoint" => Builtin("String.fromCodePoint"),
                    Builtin("Intl") => match key.as_str() {
                        "Collator" => Builtin("Intl.Collator"),
                        "getCanonicalLocales" => Builtin("Intl.canonical"),
                        _ => Undefined,
                    },
                    Builtin("Math") => Self::math_member(&key),
                    Builtin("Number") if key == "parseInt" => Builtin("parseInt"),
                    Builtin("Number") if key == "parseFloat" => Builtin("parseFloat"),
                    Builtin("Number") if key == "isNaN" => Builtin("Number.isNaN"),
                    Builtin("Number") if key == "isFinite" => Builtin("Number.isFinite"),
                    Builtin("Number") if key == "isInteger" => Builtin("Number.isInteger"),
                    Builtin("Number") if key == "isSafeInteger" => Builtin("Number.isSafeInteger"),
                    Builtin("Number") => Number(match key.as_str() {
                        "MAX_SAFE_INTEGER" => 9007199254740991.,
                        "MIN_SAFE_INTEGER" => -9007199254740991.,
                        "EPSILON" => f64::EPSILON,
                        "NaN" => f64::NAN,
                        "POSITIVE_INFINITY" => f64::INFINITY,
                        "NEGATIVE_INFINITY" => f64::NEG_INFINITY,
                        "MAX_VALUE" => f64::MAX,
                        "MIN_VALUE" => f64::from_bits(1),
                        _ => return Err(format!("unsupported Number.{key}")),
                    }),
                    Builtin(name)
                        if key == "BYTES_PER_ELEMENT"
                            && name.starts_with("new:")
                            && name.ends_with("Array") =>
                    {
                        Number(match name {
                            "new:Int16Array" | "new:Uint16Array" => 2.,
                            "new:Uint32Array" | "new:Int32Array" | "new:Float32Array" => 4.,
                            "new:Float64Array" => 8.,
                            _ => 1.,
                        })
                    }
                    Builtin(name) if key == "prototype" && name.starts_with("new:") => {
                        self.native_prototype(name)
                    }
                    Builtin(_) => Undefined,
                    Number(_) | Bool(_) | Symbol(_) | BigInt(_) => Undefined,
                    _ => return self.raise("TypeError", "property access on null or undefined"),
                }
            }
            N::Spread(_) => return Err("unexpected spread".into()),
            N::Array(values) => {
                if values
                    .iter()
                    .any(|&v| matches!(self.program.nodes[v], N::Spread(_)))
                {
                    let mut data = ObjectData::default();
                    let mut index = 0u32;
                    for &id in values {
                        match self.program.nodes[id] {
                            N::Spread(base) => {
                                let source = self.eval(base, env)?;
                                let values = self.iterable_values(&source, false, &Undefined)?;
                                if index as usize + values.len() > 100000 {
                                    return Err("spread limit".into());
                                }
                                for value in values {
                                    data.fields.insert(index.to_string(), value);
                                    index += 1;
                                }
                            }
                            N::Empty => index += 1,
                            _ => {
                                data.fields.insert(index.to_string(), self.eval(id, env)?);
                                index += 1;
                            }
                        }
                    }
                    data.length = Some(index);
                    return Ok(self.object(data));
                }

                let mut obj = ObjectData {
                    length: Some(values.len() as u32),
                    ..Default::default()
                };
                for (i, &v) in values.iter().enumerate() {
                    if !matches!(self.program.nodes[v], N::Empty) {
                        obj.fields.insert(i.to_string(), self.eval(v, env)?);
                    }
                }
                self.object(obj)
            }
            N::Getter(..) => return Err("unexpected getter outside object".into()),
            N::Object(pairs) => {
                let mut obj = ObjectData::default();
                let mut accessors = vec![];
                let mut setters = vec![];
                for (key, value) in pairs {
                    if matches!(self.program.nodes[*key], N::Empty) {
                        let input = self.eval(*value, env)?;
                        if let Object(i) = input {
                            let keys = self.objects[i].fields.keys().cloned().collect::<Vec<_>>();
                            for key in keys {
                                obj.fields
                                    .insert(key.clone(), self.get_js(Object(i), &key)?);
                            }
                        } else if let Text(text) = input {
                            for (i, c) in text.chars().enumerate() {
                                obj.fields.insert(i.to_string(), Text(c.to_string()));
                            }
                        }
                        continue;
                    }
                    let key = self.eval(*key, env)?.key()?;
                    if let N::Setter(function) = self.program.nodes[*value] {
                        setters.push((key, self.eval(function, env)?))
                    } else if let N::Getter(function) = self.program.nodes[*value] {
                        accessors.push((key.clone(), self.eval(function, env)?));
                    } else {
                        obj.fields.insert(key.clone(), self.eval(*value, env)?);
                    }
                }
                let obj = self.object(obj);
                if let Object(id) = obj {
                    for (key, handler) in setters {
                        self.setters.insert((id, key), handler);
                    }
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
                        if self.scopes[env].strict
                            || self.program.strict_bodies.contains(&self.program.root)
                        {
                            return self.raise("ReferenceError", name);
                        }
                        self.window_vars.insert(name);
                        self.scopes[0].bindings.push((name, value.clone(), false));
                        return Ok(value);
                    }
                }
                let place = self.place(*target, env)?;
                let val = if *op == "=" {
                    self.eval(*rhs, env)?
                } else {
                    let old = self.read(&place)?;
                    if (*op == "??=" && !matches!(old, Null | Undefined))
                        || (*op == "||=" && old.truth())
                        || (*op == "&&=" && !old.truth())
                    {
                        return Ok(old);
                    }
                    let right = self.eval(*rhs, env)?;
                    if matches!(*op, "??=" | "||=" | "&&=") {
                        right
                    } else {
                        self.operate(&op[..op.len() - 1], old, right)?
                    }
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
            N::Guard(base) => {
                let value = self.eval(*base, env)?;
                if matches!(value, Null | Undefined) {
                    return Err("optional chain stopped".into());
                }
                value
            }
            N::Chain(expr) => match self.eval(*expr, env) {
                Err(e) if e == "optional chain stopped" => Undefined,
                v => v?,
            },
            N::Binary(op, left, right) => {
                let a = self.eval(*left, env)?;
                if *op == "," {
                    return self.eval(*right, env);
                }
                if *op == "??" {
                    return if matches!(a, Null | Undefined) {
                        self.eval(*right, env)
                    } else {
                        Ok(a)
                    };
                }
                if *op == "in" {
                    let right = self.eval(*right, env)?;
                    let key = a.key()?;
                    return match right {
                        Object(mut i) => {
                            loop {
                                let data = &self.objects[i];
                                if data.fields.contains_key(&key)
                                    || key == "prototype" && data.constructor_prototype
                                    || key == "length" && data.length.is_some()
                                {
                                    return Ok(Bool(true));
                                }
                                if let Some(parent) = data.prototype {
                                    i = parent
                                } else {
                                    break;
                                }
                            }
                            Ok(Bool(false))
                        }
                        Builtin(name) => {
                            let own = self
                                .native_slots
                                .get(name)
                                .is_some_and(|&id| self.objects[id].fields.contains_key(&key));
                            Ok(Bool(
                                own || matches!(
                                    key.as_str(),
                                    "prototype" | "length" | "name" | "call" | "apply" | "bind"
                                ) || name == "Promise" && Self::promise_static(&key) != Undefined,
                            ))
                        }
                        Host(id) => Ok(Bool(self.host.get(id, &key)? != Undefined)),
                        _ => self.raise("TypeError", "right operand of in must be an object"),
                    };
                }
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
            N::Unary("delete", arg) => {
                if let N::Member(..) = self.program.nodes[*arg] {
                    match self.place(*arg, env)? {
                        Place::Field(id, k)
                            if !self.objects[id].sealed && !self.objects[id].frozen =>
                        {
                            if k == "prototype" && self.objects[id].constructor_prototype {
                                return Ok(Bool(false));
                            }
                            self.objects[id].fields.shift_remove(&k);
                            self.accessors.remove(&(Some(id), 0, k));
                            Bool(true)
                        }
                        _ => Bool(false),
                    }
                } else {
                    self.eval(*arg, env)?;
                    Bool(!matches!(self.program.nodes[*arg], N::Name(_)))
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
                    "-" if matches!(v, BigInt(_)) => binary("-", BigInt(0), v)?,
                    "-" => Number(-v.number()?),
                    "void" => Undefined,
                    "~" => binary("^", v, Number(-1.))?,
                    "typeof" => Text(
                        match v {
                            Undefined => "undefined",
                            Number(_) => "number",
                            Symbol(_) => "symbol",
                            BigInt(_) => "bigint",
                            Bool(_) => "boolean",
                            Text(_) | Units(_) => "string",
                            Builtin("Intl" | "JSON" | "Math") => "object",
                            Builtin(_) => "function",
                            Object(i) if self.callable(&Object(i)) => "function",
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
            N::Jump(again, label) => {
                self.jump = Some((*again, *label));
                Undefined
            }
            N::Label(label, stmt) => {
                let value = self.eval(*stmt, env)?;
                if self.jump == Some((false, Some(*label))) {
                    self.jump = None
                }
                value
            }
            N::Switch(value, cases) => {
                let target = self.eval(*value, env)?;
                let mut start = None;
                let mut fallback = None;
                for (index, (test, _)) in cases.iter().enumerate() {
                    if let Some(key) = test {
                        let key = self.eval(*key, env)?;
                        if binary("===", target.clone(), key)?.truth() {
                            start = Some(index);
                            break;
                        }
                    } else {
                        fallback = Some(index)
                    }
                }
                if let Some(start) = start.or(fallback) {
                    'cases: for (_, statements) in &cases[start..] {
                        for &item in statements {
                            self.eval(item, env)?;
                            if self.jump.is_some() || self.returning.is_some() {
                                break 'cases;
                            }
                        }
                    }
                }
                if self.jump == Some((false, None)) {
                    self.jump = None
                }
                Undefined
            }
            N::DoWhile(body, test) => {
                loop {
                    self.eval(*body, env)?;
                    if self.loop_done(id) || !self.eval(*test, env)?.truth() {
                        break;
                    }
                }
                Undefined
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
                        if self.loop_done(id) {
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
                    if scope == 0 && matches!(*kind, "var" | "function") {
                        self.window_vars.insert(name);
                    }
                    if let Some(&slot) = self.scopes[scope]
                        .var_slots
                        .as_ref()
                        .and_then(|slots| slots.get(name))
                    {
                        let binding = &mut self.scopes[scope].bindings[slot];
                        if matches!(*kind, "var" | "function") && !binding.2 {
                            if initializer.is_some() {
                                binding.1 = value
                            }
                            continue;
                        }
                    }
                    if self.scopes[scope].module.is_some() {
                        if let Some(pos) =
                            self.scopes[scope].bindings.iter().position(|b| b.0 == name)
                        {
                            if self.scopes[scope]
                                .module
                                .as_mut()
                                .unwrap()
                                .uninitialized
                                .remove(&pos)
                            {
                                self.scopes[scope].bindings[pos].1 = value;
                                continue;
                            }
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
                // Zero means pre-declaration. A suspended first statement
                // must not redeclare hoisted functions when it resumes.
                let pc = self.frame_pc();
                let start = pc.saturating_sub(1);
                let hoisted = id == self.program.root && self.scopes[env].module.is_some();
                if pc == 0 && !hoisted && self.scopes[env].function && id == self.program.root {
                    self.declare_vars(id, env)?;
                }
                for &item in items
                    .iter()
                    .take(if pc == 0 && !hoisted { items.len() } else { 0 })
                {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        self.eval(item, scope)?;
                    }
                }
                let mut last = Undefined;
                for (index, &item) in items.iter().enumerate().skip(start) {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        continue;
                    }
                    self.frame_step(index + 1);
                    let value = self.eval(item, scope)?;
                    if !matches!(self.program.nodes[item], N::Declare(..) | N::Empty) {
                        last = value;
                    }
                    if self.returning.is_some() || self.jump.is_some() {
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
                let kind = if let Object(i) = value {
                    self.objects[i].error
                } else {
                    None
                };
                self.thrown = Some(value);
                return Err(kind.map_or_else(
                    || "uncaught JavaScript exception".to_owned(),
                    |kind| format!("uncaught {kind}"),
                ));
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
