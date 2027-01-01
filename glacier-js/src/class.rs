//! Class bodies share lexical scope with their methods. Instance field
//! initializers keep their defining program, even across module boundaries.
use super::*;

pub(super) struct Definition<'a> {
    parent: Value,
    default_ctor: bool,
    fields: Vec<(String, Id)>,
    program: &'a Program<'a>,
    scope: usize,
}

impl<'a, H: Host> Vm<'a, H> {
    pub(super) fn define_class(&mut self, def: &parser::Class<'a>, env: usize) -> Result<Value> {
        let parent = match def.parent {
            Some(expr) => self.eval(expr, env)?,
            None => Undefined,
        };
        let scope = self.scope(env, false);
        self.scopes[scope].strict = true;
        let class = self.eval(def.constructor, scope)?;
        let Object(id) = class else {
            return Err("invalid constructor".into());
        };
        let Object(proto) = self.property(id, "prototype") else {
            return Err("invalid class prototype".into());
        };
        let parent_proto = if let Object(base) = parent {
            let parent_proto = self.property(base, "prototype");
            self.objects[id].prototype = Some(base);
            if let Object(base_proto) = parent_proto {
                self.objects[proto].prototype = Some(base_proto)
            }
            parent_proto
        } else if matches!(parent, Null | Undefined | Builtin(_)) {
            Undefined
        } else {
            return self.raise("TypeError", "invalid class parent");
        };
        self.objects[proto]
            .fields
            .insert("constructor".into(), class.clone());
        self.scopes[scope].bindings.extend([
            ("*class*", class.clone(), true),
            ("*parent*", parent.clone(), true),
            ("super", parent_proto, true),
        ]);
        if let Some(name) = def.name {
            self.scopes[scope]
                .bindings
                .push((name, class.clone(), true));
            self.objects[id]
                .fields
                .insert("name".into(), Text(name.into()));
        }
        let statics = self.scope(scope, false);
        self.scopes[statics].bindings.extend([
            ("this", class.clone(), true),
            ("super", parent.clone(), true),
        ]);
        let mut fields = Vec::new();
        let mut initialize = Vec::new();
        for field in &def.members {
            if matches!(self.program.nodes[field.key], Node::Empty) {
                initialize.push((None, field.value));
                continue;
            }
            let name = self.eval(field.key, scope)?.text()?;
            if !field.method {
                if field.library {
                    initialize.push((Some(name), field.value))
                } else {
                    fields.push((name, field.value))
                }
                continue;
            }
            let target = if field.library { id } else { proto };
            let local = if field.library { statics } else { scope };
            match self.program.nodes[field.value] {
                Node::Getter(f) => {
                    let getter = self.eval(f, local)?;
                    self.accessors.insert((Some(target), 0, name), getter);
                }
                Node::Setter(f) => {
                    let setter = self.eval(f, local)?;
                    self.setters.insert((target, name), setter);
                }
                _ => {
                    let method = self.eval(field.value, local)?;
                    self.objects[target].fields.insert(name, method);
                }
            }
        }
        self.classes.insert(
            id,
            Definition {
                parent,
                default_ctor: def.implicit,
                fields,
                scope,
                program: self.program,
            },
        );
        for (name, expr) in initialize {
            let value = self.eval(expr, statics)?;
            if let Some(key) = name {
                self.objects[id].fields.insert(key, value);
            }
        }
        Ok(class)
    }

    pub(super) fn call_parent(
        &mut self,
        parent: Value,
        args: Vec<Value>,
        receiver: Value,
    ) -> Result<Value> {
        match parent {
            Object(id) if self.classes.contains_key(&id) => {
                self.initialize_instance(id, args, receiver)
            }
            Undefined | Null => self.raise("TypeError", "invalid parent constructor"),
            _ => {
                self.call(parent, args, receiver.clone())?;
                Ok(receiver)
            }
        }
    }

    pub(super) fn initialize_instance(
        &mut self,
        id: usize,
        args: Vec<Value>,
        receiver: Value,
    ) -> Result<Value> {
        let definition = &self.classes[&id];
        let saved = std::mem::replace(&mut self.program, definition.program);
        let parent = definition.parent.clone();
        let implicit = definition.default_ctor;
        let scope = definition.scope;
        let fields = definition.fields.clone();
        let result = (|| {
            if implicit && parent != Undefined {
                self.call_parent(parent, args.clone(), receiver.clone())?;
            }
            if let Object(target) = receiver {
                if !fields.is_empty() {
                    let init = self.scope(scope, false);
                    self.scopes[init]
                        .bindings
                        .push(("this", receiver.clone(), true));
                    for (key, expr) in fields {
                        let value = self.eval(expr, init)?;
                        self.objects[target].fields.insert(key, value);
                    }
                }
            }
            if !implicit {
                let result = self.call(Object(id), args, receiver.clone())?;
                if matches!(result, Object(_) | Host(_)) {
                    return Ok(result);
                }
            }
            Ok(receiver)
        })();
        self.program = saved;
        result
    }
}
