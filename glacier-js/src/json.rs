//! JSON conversions copy values into the realm. Parsing never evaluates
//! JavaScript, and JSON "__proto__" is an ordinary own data field.
use super::{Host, ObjectData, Result, Value, Value::*, Vm};
use serde_json::Value as Json;

impl<H: Host> Vm<'_, H> {
    pub fn from_json(&mut self, data: Json, level: u8) -> Result<Value> {
        if level > 64 || self.objects.len() >= 200_000 || self.fuel == 0 {
            return Err("JSON limit".into());
        }
        self.fuel -= 1;
        Ok(match data {
            Json::Null => Null,
            Json::Bool(v) => Bool(v),
            Json::Number(v) => Number(v.as_f64().ok_or("invalid number")?),
            Json::String(v) => Text(v),
            Json::Array(values) => {
                let elements = values
                    .into_iter()
                    .map(|value| self.from_json(value, level + 1))
                    .collect::<Result<Vec<_>>>()?;
                self.list_value(elements)
            }
            Json::Object(map) => {
                let mut obj = ObjectData::default();
                for (k, v) in map {
                    obj.fields.insert(k, self.from_json(v, level + 1)?);
                }
                self.object(obj)
            }
        })
    }

    pub fn stringify(&mut self, value: &Value) -> Result<Value> {
        let mut out = String::new();
        if self.json_value(value, &mut vec![], &mut out)? {
            Ok(Text(out))
        } else {
            Ok(Undefined)
        }
    }

    fn json_value(&mut self, v: &Value, path: &mut Vec<usize>, out: &mut String) -> Result<bool> {
        if self.fuel == 0 || path.len() > 64 || out.len() > 8 * 1024 * 1024 {
            return Err("JSON limit".into());
        }
        self.fuel -= 1;
        match v {
            BigInt(_) => return Err("TypeError: BigInt cannot be serialized".into()),
            Null => out.push_str("null"),
            Number(x) if !x.is_finite() => out.push_str("null"),
            Number(_) | Bool(_) => out.push_str(&v.text()?),
            Units(units) => {
                use std::fmt::Write;
                out.push('"');
                for unit in units {
                    write!(out, "\\u{unit:04x}").unwrap()
                }
                out.push('"');
            }
            Text(s) => out.push_str(&serde_json::to_string(s).unwrap()),
            Undefined | Builtin(_) | Symbol(_) => return Ok(false),
            Host(_) => return Err("unsupported host object serialization".into()),
            Object(i) => {
                if self.objects[*i].closure.is_some() {
                    return Ok(false);
                }
                if path.contains(i) {
                    return Err("TypeError: circular JSON".into());
                }
                path.push(*i);
                let obj = &self.objects[*i];
                if let Some(value) = obj.primitive.clone() {
                    self.json_value(&value, path, out)?;
                } else if let Some(len) = obj.length {
                    if len > 100_000 {
                        return Err("array limit".into());
                    }
                    out.push('[');
                    for n in 0..len {
                        if n > 0 {
                            out.push(',')
                        }
                        let field = self.property(*i, &n.to_string());
                        if !self.json_value(&field, path, out)? {
                            out.push_str("null")
                        }
                    }
                    out.push(']');
                } else {
                    // Array-index keys precede other own keys in insertion order.
                    let mut keys = obj
                        .fields
                        .keys()
                        .filter(|k| !k.starts_with('\0'))
                        .cloned()
                        .collect::<Vec<_>>();
                    keys.sort_by_key(|s| {
                        s.parse::<u32>()
                            .ok()
                            .filter(|n| n.to_string() == *s)
                            .unwrap_or(u32::MAX)
                    });
                    out.push('{');
                    let mut first = true;
                    for k in keys {
                        let offset = out.len();
                        if !first {
                            out.push(',')
                        }
                        out.push_str(&serde_json::to_string(&k).unwrap());
                        out.push(':');
                        let field = self.property(*i, &k);
                        if !self.json_value(&field, path, out)? {
                            out.truncate(offset)
                        } else {
                            first = false
                        }
                    }
                    out.push('}');
                }
                path.pop();
            }
        }
        Ok(true)
    }
}
