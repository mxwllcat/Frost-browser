//! Collection entries keep insertion order. The document arena owns object
//! identities for the lifetime of the realm, including keys in weak tables.
use super::*;

pub(super) struct Collection {
    pub kind: &'static str,
    pub size: usize,
    // Preserve positions when an entry is deleted during iteration.
    entries: Vec<Option<(Value, Value)>>,
}
impl Collection {
    pub fn weak(&self) -> bool {
        matches!(self.kind, "WeakMap" | "WeakSet")
    }
    fn map(&self) -> bool {
        matches!(self.kind, "Map" | "WeakMap")
    }
}

impl<'a, H: Host> Vm<'a, H> {
    pub(super) fn collection_prototype(&mut self, kind: &'static str) -> usize {
        if let Some(&id) = self.collection_prototypes.get(kind) {
            return id;
        }
        let mut data = ObjectData::default();
        data.fields.insert("constructor".into(), Builtin(kind));
        let map = matches!(kind, "Map" | "WeakMap");
        for name in [
            "has", "delete", "get", "set", "add", "clear", "forEach", "entries", "values", "keys",
        ] {
            let operation = match name {
                "has" => "collection.has",
                "delete" => "collection.delete",
                "add" if !map => "collection.add",
                "get" if map => "collection.get",
                "set" if map => "collection.set",
                _ if kind.starts_with("Weak") => continue,
                "clear" => "collection.clear",
                "forEach" => "collection.forEach",
                "entries" => "collection.entries",
                "values" => "collection.values",
                "keys" if map => "collection.keys",
                "keys" => "collection.values",
                _ => continue,
            };
            data.fields.insert(name.into(), Builtin(operation));
        }
        if !kind.starts_with("Weak") {
            data.fields.insert(
                Symbol(0).key().unwrap(),
                Builtin(if map {
                    "collection.entries"
                } else {
                    "collection.values"
                }),
            );
        }
        let Object(id) = self.object(data) else {
            unreachable!()
        };
        self.collection_prototypes.insert(kind, id);
        id
    }
    pub(super) fn construct_collection(
        &mut self,
        kind: &'static str,
        source: Option<&Value>,
    ) -> Result<Value> {
        let proto = self.collection_prototype(kind);
        let Object(id) = self.object(ObjectData {
            prototype: Some(proto),
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.collections.insert(
            id,
            Collection {
                kind,
                size: 0,
                entries: vec![],
            },
        );
        if let Some(source) = source.filter(|s| !matches!(s, Undefined | Null)) {
            let map = self.collections[&id].map();
            let method = self.get_js(Object(id), if map { "set" } else { "add" })?;
            for item in self.iterable_values(source, false, &Undefined)? {
                let args = if map {
                    if !matches!(item, Object(_) | Host(_)) {
                        return self.raise("TypeError", "expected entry object");
                    }
                    vec![self.get_js(item.clone(), "0")?, self.get_js(item, "1")?]
                } else {
                    vec![item]
                };
                self.call(method.clone(), args, Object(id))?;
            }
        }
        Ok(Object(id))
    }
    pub(super) fn collection_values(&mut self, source: Value) -> Result<Value> {
        let items = self.iterable_values(&source, false, &Undefined)?;
        Ok(self.list_value(items))
    }
    pub(super) fn collection_method(
        &mut self,
        op: &'static str,
        receiver: Value,
        args: Vec<Value>,
    ) -> Result<Value> {
        let Object(id) = receiver else {
            return self.raise("TypeError", "invalid collection receiver");
        };
        if op == "iterator" && self.collection_iterators.contains_key(&id) {
            return Ok(receiver);
        }
        if op == "next" {
            let Some((source, cursor, mode)) = self.collection_iterators.get_mut(&id) else {
                return self.raise("TypeError", "invalid iterator");
            };
            let entries = &self.collections[source].entries;
            while *cursor < entries.len() {
                let item = entries[*cursor].clone();
                *cursor += 1;
                if let Some((key, value)) = item {
                    let value = match *mode {
                        "keys" => key,
                        "entries" => self.list_value(vec![key, value]),
                        _ => value,
                    };
                    return Ok(self.iterator_result(value, false));
                }
            }
            *cursor = usize::MAX;
            return Ok(self.iterator_result(Undefined, true));
        }
        let Some(data) = self.collections.get(&id) else {
            return self.raise("TypeError", "invalid collection receiver");
        };
        let key = args.first().cloned().unwrap_or(Undefined);
        match op {
            "keys" | "values" | "entries" => {
                let Object(iter) = self.object(ObjectData {
                    fields: IndexMap::from([
                        ("next".into(), Builtin("collection.next")),
                        (Symbol(0).key()?, Builtin("collection.iterator")),
                    ]),
                    ..Default::default()
                }) else {
                    unreachable!()
                };
                self.collection_iterators.insert(iter, (id, 0, op));
                return Ok(Object(iter));
            }
            "clear" => {
                let data = self.collections.get_mut(&id).unwrap();
                data.entries.fill(None);
                data.size = 0;
                return Ok(Undefined);
            }
            "forEach" => {
                if !self.callable(&key) {
                    return self.raise("TypeError", "invalid callback");
                }
                let this = args.get(1).cloned().unwrap_or(Undefined);
                let mut pos = 0;
                while pos < self.collections[&id].entries.len() {
                    let item = self.collections[&id].entries[pos].clone();
                    pos += 1;
                    if let Some((k, v)) = item {
                        self.call(key.clone(), vec![v, k, receiver.clone()], this.clone())?;
                    }
                }
                return Ok(Undefined);
            }
            "has" | "delete" => {}
            "get" | "set" if data.map() => {}
            "add" if !data.map() => {}
            _ => return self.raise("TypeError", "incompatible collection"),
        }
        if data.weak() && !matches!(key, Object(_) | Host(_) | Builtin(_) | Symbol(4..)) {
            return match op {
                "set" | "add" => self.raise("TypeError", "invalid weak key"),
                "get" => Ok(Undefined),
                _ => Ok(Bool(false)),
            };
        }
        self.fuel = self
            .fuel
            .checked_sub(data.entries.len())
            .ok_or("collection operation limit")?;
        let pos = data.entries.iter().position(|row| {
            row.as_ref().is_some_and(|(k, _)| {
                *k == key || matches!((k,&key),(Number(x),Number(y))if x.is_nan()&&y.is_nan())
            })
        });
        let data = self.collections.get_mut(&id).unwrap();
        match op {
            "has" => Ok(Bool(pos.is_some())),
            "get" => Ok(pos
                .and_then(|i| data.entries[i].as_ref())
                .map_or(Undefined, |row| row.1.clone())),
            "delete" => {
                if let Some(i) = pos {
                    data.entries[i] = None;
                    data.size -= 1
                }
                Ok(Bool(pos.is_some()))
            }
            _ => {
                let key = if key == Number(0.) { Number(0.) } else { key };
                let value = if data.map() {
                    args.get(1).cloned().unwrap_or(Undefined)
                } else {
                    key.clone()
                };
                if let Some(i) = pos {
                    data.entries[i] = Some((key, value))
                } else {
                    if data.entries.len() >= 100000 {
                        return Err("collection limit".into());
                    }
                    data.entries.push(Some((key, value)));
                    data.size += 1
                }
                Ok(receiver)
            }
        }
    }
}
