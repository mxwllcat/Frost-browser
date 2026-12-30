use super::Result;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Object(usize),
    Builtin(&'static str),
}
use Value::*;

impl Value {
    pub fn truth(&self) -> bool {
        match self {
            Undefined | Null => false,
            Bool(b) => *b,
            Number(n) => *n != 0. && !n.is_nan(),
            Text(s) => !s.is_empty(),
            _ => true,
        }
    }
    pub fn number(&self) -> Result<f64> {
        Ok(match self {
            Undefined => f64::NAN,
            Null => 0.,
            Bool(b) => u8::from(*b) as f64,
            Number(n) => *n,
            Text(s) if s.trim().is_empty() => 0.,
            Text(s) => s.trim().parse().unwrap_or(f64::NAN),
            _ => return Err("object coercion unsupported".into()),
        })
    }
    pub fn text(&self) -> Result<String> {
        Ok(match self {
            Undefined => "undefined".into(),
            Null => "null".into(),
            Bool(b) => b.to_string(),
            Number(n) if *n == 0. => "0".into(),
            Number(n) if n.is_infinite() => if n.is_sign_negative() {
                "-Infinity"
            } else {
                "Infinity"
            }
            .into(),
            Number(n) if n.abs() >= 1e21 || (n.abs() > 0. && n.abs() < 1e-6) => {
                let s = format!("{n:e}");
                if n.abs() >= 1e21 {
                    s.replace('e', "e+")
                } else {
                    s
                }
            }
            Number(n) => n.to_string(),
            Text(s) => s.clone(),
            _ => return Err("object coercion unsupported".into()),
        })
    }
}

fn uint(n: f64) -> u32 {
    n.trunc().rem_euclid(4294967296.) as u32
}

pub fn binary(op: &str, a: Value, b: Value) -> Result<Value> {
    use Value::*;
    match op {
        "===" | "!==" => return Ok(Bool((a == b) == (op == "==="))),
        "==" | "!=" => {
            let equal = match (&a, &b) {
                (Null | Undefined, Null | Undefined) => true,
                (Null | Undefined, _) | (_, Null | Undefined) => false,
                (Bool(_), _) | (_, Bool(_)) | (Text(_), Number(_)) | (Number(_), Text(_)) => {
                    a.number()? == b.number()?
                }
                (Object(_), Text(_) | Number(_)) | (Text(_) | Number(_), Object(_)) => {
                    return Err("object coercion unsupported".into())
                }
                _ => a == b,
            };
            return Ok(Bool(equal == (op == "==")));
        }
        "+" if matches!(a, Text(_)) || matches!(b, Text(_)) => {
            let mut s = a.text()?;
            let other = b.text()?;
            if s.len() + other.len() > 8 * 1024 * 1024 {
                return Err("string limit".into());
            }
            s.push_str(&other);
            return Ok(Text(s));
        }
        "<" | ">" | "<=" | ">=" => {
            let ordering = if let (Text(x), Text(y)) = (&a, &b) {
                Some(x.encode_utf16().cmp(y.encode_utf16()))
            } else {
                a.number()?.partial_cmp(&b.number()?)
            };
            return Ok(Bool(ordering.is_some_and(|o| match op {
                "<" => o.is_lt(),
                ">" => o.is_gt(),
                "<=" => o.is_le(),
                _ => o.is_ge(),
            })));
        }
        _ => {}
    }
    let (x, y) = (a.number()?, b.number()?);
    Ok(Number(match op {
        "+" => x + y,
        "-" => x - y,
        "*" => x * y,
        "/" => x / y,
        "%" => x % y,
        "**" if x.abs() == 1. && !y.is_finite() => f64::NAN,
        "**" => x.powf(y),
        "|" => (uint(x) as i32 | uint(y) as i32) as f64,
        "&" => (uint(x) as i32 & uint(y) as i32) as f64,
        "^" => (uint(x) as i32 ^ uint(y) as i32) as f64,
        "<<" => ((uint(x) as i32) << (uint(y) & 31)) as f64,
        ">>" => ((uint(x) as i32) >> (uint(y) & 31)) as f64,
        ">>>" => (uint(x) >> (uint(y) & 31)) as f64,
        _ => return Err(format!("unknown operator {op}")),
    }))
}

pub fn builtin(name: &str, args: &[Value]) -> Result<Value> {
    let x = args.first().unwrap_or(&Undefined);
    Ok(match name {
        "String" => Text(if args.is_empty() {
            String::new()
        } else {
            x.text()?
        }),
        "Number" => Number(if args.is_empty() { 0. } else { x.number()? }),
        "Boolean" => Bool(x.truth()),
        "floor" => Number(x.number()?.floor()),
        "ceil" => Number(x.number()?.ceil()),
        "abs" => Number(x.number()?.abs()),
        "trunc" => Number(x.number()?.trunc()),
        "sqrt" => Number(x.number()?.sqrt()),
        "pow" => binary("**", x.clone(), args.get(1).cloned().unwrap_or(Undefined))?,
        "isNaN" => Bool(x.number()?.is_nan()),
        "isFinite" => Bool(x.number()?.is_finite()),
        _ => return Err(format!("unsupported builtin {name}")),
    })
}
