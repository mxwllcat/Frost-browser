//! Experimental classic-script interpreter. All arena storage belongs to one run.
mod lexer;
mod parser;
mod value;
use parser::{Id, Node, Program};
use std::collections::HashMap;
use value::{binary, builtin, Value};
use Value::*;
pub type Result<T> = std::result::Result<T, String>;
pub use parser::parse;

#[derive(Default)]
struct Scope<'a> {
    parent: Option<usize>,
    // Most JS scopes have only a few bindings. A numeric slot lets
    // compound assignments resolve a variable once, even across a call.
    bindings: Vec<(&'a str, Value, bool)>,
    function: bool,
}

#[derive(Default)]
struct ObjectData {
    fields: HashMap<String, Value>,
    closure: Option<(Id, usize)>,
    primitive: Option<Value>,
    length: Option<u32>,
    prototype: Option<usize>,
    error: Option<&'static str>,
}

enum Place {
    Binding(usize, usize),
    Field(usize, String),
}

// Index-based references allow cyclic objects and closures to drop with the
// arena. There is no incremental collector yet. Bound work for the CLI.
struct Vm<'a> {
    program: &'a Program<'a>,
    scopes: Vec<Scope<'a>>,
    objects: Vec<ObjectData>,
    fuel: usize,
    depth: usize,
    captures: usize,
    returning: Option<Value>,
    thrown: Option<Value>,
}

pub fn execute(program: &Program<'_>) -> Result<String> {
    let mut vm = Vm {
        program,
        scopes: vec![Scope {
            function: true,
            ..Default::default()
        }],
        objects: vec![],
        fuel: 20_000_000,
        depth: 0,
        captures: 0,
        returning: None,
        thrown: None,
    };
    match vm.eval(program.root, 0)? {
        Object(i) if vm.objects[i].closure.is_some() => Ok("[function]".into()),
        Object(_) => Ok("[object]".into()),
        Builtin(_) => Ok("[builtin]".into()),
        value => value.text(),
    }
}

impl<'a> Vm<'a> {
    fn scope(&mut self, parent: usize, function: bool) -> usize {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(parent),
            function,
            ..Default::default()
        });
        id
    }
    fn object(&mut self, obj: ObjectData) -> Value {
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
                let Object(obj) = self.eval(base, env)? else {
                    return Err("expected object".into());
                };
                Ok(Place::Field(obj, self.eval(key, env)?.text()?))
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

    fn read(&self, place: &Place) -> Value {
        match place {
            Place::Binding(env, name) => self.scopes[*env].bindings[*name].1.clone(),
            Place::Field(id, key) => {
                let obj = &self.objects[*id];
                if key == "length" {
                    if let Some(len) = obj.length {
                        return Number(len as f64);
                    }
                }
                self.property(*id, key)
            }
        }
    }
    fn write(&mut self, place: Place, value: Value) -> Result<Value> {
        match place {
            Place::Binding(env, name) => {
                let (_, old, constant) = &mut self.scopes[env].bindings[name];
                if *constant {
                    return Err("TypeError: constant binding".into());
                }
                *old = value.clone();
            }
            Place::Field(id, key) => {
                let obj = &mut self.objects[id];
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
        if let Builtin(name) = callee {
            return builtin(name, &args);
        }
        let Object(id) = callee else {
            return Err("TypeError: not callable".into());
        };
        let (function, parent) = self.objects[id].closure.ok_or("TypeError: not callable")?;
        let (Node::Function(params, body, _) | Node::Arrow(params, body)) =
            &self.program.nodes[function]
        else {
            unreachable!()
        };
        let env = self.scope(parent, true);
        if matches!(self.program.nodes[function], Node::Function(..)) {
            self.scopes[env].bindings.push(("this", receiver, true));
        }
        for (i, key) in params.iter().enumerate() {
            self.scopes[env]
                .bindings
                .push((key, args.get(i).cloned().unwrap_or(Undefined), false));
        }
        let before = self.captures;
        self.eval(*body, env)?;
        if self.captures == before {
            self.scopes.truncate(env)
        }
        Ok(self.returning.take().unwrap_or(Undefined))
    }

    fn eval(&mut self, id: Id, env: usize) -> Result<Value> {
        if self.depth >= 64 || self.fuel == 0 || self.scopes.len() + self.objects.len() > 200_000 {
            return Err("interpreter limit".into());
        }
        self.fuel -= 1;
        self.depth += 1;
        let result = self.run(id, env);
        self.depth -= 1;
        result
    }

    fn default_text(&self, id: usize) -> Result<Value> {
        let obj = &self.objects[id];
        if let Some(value) = &obj.primitive {
            return Ok(Text(value.text()?));
        }
        if let Some((function, _)) = obj.closure {
            let Node::Function(_, _, source) = &self.program.nodes[function] else {
                return Err("arrow source unsupported".into());
            };
            return Ok(Text(self.program.source[source.clone()].into()));
        }
        if obj.length.is_some() {
            return Err("array coercion unsupported".into());
        }
        Ok(Text("[object Object]".into()))
    }

    fn primitive(&mut self, value: Value) -> Result<Value> {
        let Object(id) = value else { return Ok(value) };
        for key in ["valueOf", "toString"] {
            match self.property(id, key) {
                Undefined if key == "valueOf" => {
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
            fields: HashMap::from([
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
                return Ok(Bool(
                    matches!(object,Object(i) if self.objects[i].error.is_some_and(|kind|kind==name || name=="Error")),
                ))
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
        binary(op, self.primitive(a)?, self.primitive(b)?)
    }

    fn run(&mut self, id: Id, env: usize) -> Result<Value> {
        use Node as N;
        let node = &self.program.nodes[id];
        Ok(match node {
            N::Number(v) => Number(*v),
            N::Bool(b) => Bool(*b),
            N::Text(s) => Text(s.clone()),
            N::Null => Null,
            N::Name(name) => {
                if let Some((scope, slot)) = self.lookup(env, name) {
                    return Ok(self.scopes[scope].bindings[slot].1.clone());
                }
                match *name {
                    "undefined" => Undefined,
                    "NaN" => Number(f64::NAN),
                    "Infinity" => Number(f64::INFINITY),
                    "Error" => Builtin("Error"),
                    "ReferenceError" => Builtin("ReferenceError"),
                    "TypeError" => Builtin("TypeError"),
                    "Object" => Builtin("Object"),
                    "Number" => Builtin("Number"),
                    "String" => Builtin("String"),
                    "Boolean" => Builtin("Boolean"),
                    "Math" => Builtin("Math"),
                    "isNaN" => Builtin("isNaN"),
                    "isFinite" => Builtin("isFinite"),
                    _ => return self.raise("ReferenceError", name),
                }
            }
            N::Function(..) | N::Arrow(..) => {
                self.captures += 1;
                let mut fields = HashMap::new();
                if matches!(node, N::Function(..)) {
                    let proto = self.object(Default::default());
                    fields.insert("prototype".into(), proto);
                }
                self.object(ObjectData {
                    fields,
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
                            if key == "toString" && matches!(self.property(i, &key), Undefined) =>
                        {
                            Builtin("toString")
                        }
                        Object(i) => self.read(&Place::Field(i, key)),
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
                let values: Vec<_> = args
                    .iter()
                    .map(|&arg| self.eval(arg, env))
                    .collect::<Result<_>>()?;
                if let (Builtin("toString"), Object(i)) = (&function, &receiver) {
                    return self.default_text(*i);
                }
                if let Builtin(name @ ("TypeError" | "ReferenceError" | "Error")) = function {
                    let message = if let Some(v) = values.first() {
                        v.text()?
                    } else {
                        String::new()
                    };
                    return Ok(self.object(ObjectData {
                        fields: HashMap::from([
                            ("name".into(), Text(name.into())),
                            ("message".into(), Text(message)),
                        ]),
                        error: Some(name),
                        ..Default::default()
                    }));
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
                        if self.objects[i]
                            .closure
                            .is_some_and(|(id, _)| matches!(self.program.nodes[id], N::Arrow(..)))
                        {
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
                    Object(i) => self.read(&Place::Field(i, key)),
                    Text(s) if key == "length" => Number(s.encode_utf16().count() as f64),
                    Text(s) => match key
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| s.encode_utf16().nth(i))
                    {
                        None => Undefined,
                        Some(unit) => {
                            Text(String::from_utf16(&[unit]).map_err(|_| "lone surrogate")?)
                        }
                    },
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
            N::Array(values) => {
                let mut obj = ObjectData {
                    length: Some(values.len() as u32),
                    ..Default::default()
                };
                for (i, &v) in values.iter().enumerate() {
                    obj.fields.insert(i.to_string(), self.eval(v, env)?);
                }
                self.object(obj)
            }
            N::Object(pairs) => {
                let mut obj = ObjectData::default();
                for (key, value) in pairs {
                    obj.fields.insert(key.clone(), self.eval(*value, env)?);
                }
                self.object(obj)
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
                    let old = self.read(&place);
                    let right = self.eval(*rhs, env)?;
                    self.operate(&op[..1], old, right)?
                };
                self.write(place, val)?
            }
            N::Update(target, change, prefix) => {
                let place = self.place(*target, env)?;
                let old = self.read(&place).number()?;
                let new = self.write(place, Number(old + change))?;
                if *prefix {
                    new
                } else {
                    Number(old)
                }
            }
            N::Binary(op, left, right) => {
                let a = self.eval(*left, env)?;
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
                            Text(_) => "string",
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
                let mut scope = self.scope(env, false);
                let mut captured = self.captures;
                if let Some(i) = init {
                    self.eval(*i, scope)?;
                }
                let per_iteration =
                    init.is_some_and(|i| matches!(self.program.nodes[i], N::Declare("let", _)));
                loop {
                    if let Some(t) = test {
                        if !self.eval(*t, scope)?.truth() {
                            break;
                        }
                    }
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
                    if let Some(n) = next {
                        self.eval(*n, scope)?;
                    }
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
                for &(name, initializer) in vars {
                    let value = if let Some(i) = initializer {
                        self.eval(i, env)?
                    } else {
                        Undefined
                    };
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
                    self.scope(env, false)
                };
                let captured = self.captures;
                for &item in items {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        self.eval(item, scope)?;
                    }
                }
                let mut last = Undefined;
                for &item in items {
                    if matches!(self.program.nodes[item], N::Declare("function", _)) {
                        continue;
                    }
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
                let mut result = self.eval(*body, env);
                // Engine limits and unsupported features cannot be caught by JS.
                if result.is_err() && self.thrown.is_none() {
                    return result;
                }
                if let (Some((name, block)), Some(exception)) = (handler, self.thrown.clone()) {
                    let scope = self.scope(env, false);
                    self.scopes[scope].bindings.push((name, exception, false));
                    self.thrown = None;
                    result = self.eval(*block, scope);
                    if result.is_err() && self.thrown.is_none() {
                        return result;
                    }
                }
                if let Some(block) = cleanup {
                    let thrown = self.thrown.take();
                    let returning = self.returning.take();
                    self.eval(*block, env)?;
                    if self.returning.is_some() {
                        return Ok(Undefined);
                    }
                    self.returning = returning;
                    self.thrown = thrown;
                }
                result?
            }
            N::Empty => Undefined,
        })
    }
}
