use super::Result;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(i128),
    Symbol(usize),
    Text(String),
    Units(Vec<u16>),
    Object(usize),
    Host(u32),
    Builtin(&'static str),
}
use Value::*;

impl Value {
    // Symbol keys occupy a separate key space. Escape ordinary strings
    // starting with the sentinel to keep computed property keys distinct.
    pub(crate) fn key(&self) -> Result<String> {
        match self {
            Symbol(i) => Ok(format!("\0symbol:{i}")),
            _ => {
                let mut key = self.text()?;
                if key.starts_with('\0') {
                    key.insert(0, '\0')
                }
                Ok(key)
            }
        }
    }

    pub fn truth(&self) -> bool {
        match self {
            Undefined | Null => false,
            Bool(b) => *b,
            BigInt(n) => *n != 0,
            Number(n) => *n != 0. && !n.is_nan(),
            Units(v) => !v.is_empty(),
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
            Units(_) => f64::NAN,
            Text(s) if s.trim().is_empty() => 0.,
            Text(s) => {
                let t = s.trim();
                match t {
                    "Infinity" | "+Infinity" => f64::INFINITY,
                    "-Infinity" => f64::NEG_INFINITY,
                    _ if ["0x", "0X", "0b", "0B", "0o", "0O"]
                        .iter()
                        .any(|prefix| t.starts_with(prefix)) =>
                    {
                        let base = match t.as_bytes()[1].to_ascii_lowercase() {
                            b'x' => 16,
                            b'o' => 8,
                            _ => 2,
                        };
                        if t.len() == 2 {
                            f64::NAN
                        } else {
                            t[2..]
                                .chars()
                                .try_fold(0f64, |sum, c| {
                                    Some(sum * base as f64 + c.to_digit(base)? as f64)
                                })
                                .unwrap_or(f64::NAN)
                        }
                    }
                    _ if t
                        .bytes()
                        .any(|c| c.is_ascii_alphabetic() && !matches!(c, b'e' | b'E')) =>
                    {
                        f64::NAN
                    }
                    _ => t.parse().unwrap_or(f64::NAN),
                }
            }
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
            BigInt(n) => n.to_string(),
            Number(n) => n.to_string(),
            Units(v) => String::from_utf16_lossy(v),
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
    if matches!(a, Units(_)) || matches!(b, Units(_)) {
        let units = |v: &Value| match v {
            Units(v) => Ok(v.clone()),
            other => other.text().map(|t| t.encode_utf16().collect::<Vec<_>>()),
        };
        if op == "+" {
            let mut x = units(&a)?;
            let y = units(&b)?;
            if x.len() + y.len() > 4 * 1024 * 1024 {
                return Err("string limit".into());
            }
            x.extend(y);
            return Ok(String::from_utf16(&x).map_or(Units(x), Text));
        }
        if matches!(op, "<" | ">" | "<=" | ">=")
            && matches!((&a, &b), (Units(_) | Text(_), Units(_) | Text(_)))
        {
            let (x, y) = (units(&a)?, units(&b)?);
            return Ok(Bool(match op {
                "<" => x < y,
                ">" => x > y,
                "<=" => x <= y,
                _ => x >= y,
            }));
        }
    }
    if let (BigInt(x), BigInt(y)) = (&a, &b) {
        let n = match op {
            "<" => return Ok(Bool(x < y)),
            ">" => return Ok(Bool(x > y)),
            "<=" => return Ok(Bool(x <= y)),
            ">=" => return Ok(Bool(x >= y)),
            "==" | "===" => return Ok(Bool(x == y)),
            "!=" | "!==" => return Ok(Bool(x != y)),
            "+" => x.checked_add(*y),
            "-" => x.checked_sub(*y),
            "*" => x.checked_mul(*y),
            "/" => x.checked_div(*y),
            "%" => x.checked_rem(*y),
            "**" => u32::try_from(*y).ok().and_then(|n| x.checked_pow(n)),
            "&" => Some(x & y),
            "|" => Some(x | y),
            "^" => Some(x ^ y),
            "<<" => u32::try_from(*y).ok().and_then(|n| x.checked_shl(n)),
            ">>" => u32::try_from(*y).ok().and_then(|n| x.checked_shr(n)),
            _ => return Err("invalid BigInt operation".into()),
        };
        return n
            .map(BigInt)
            .ok_or("BigInt range or division by zero".into());
    }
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
        "round" => {
            let n = x.number()?;
            Number(if n < 0. && n >= -0.5 {
                -0.
            } else if n - n.floor() >= 0.5 {
                n.ceil()
            } else {
                n.floor()
            })
        }
        "max" | "min" => {
            let max = name == "max";
            let mut selected = if max {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
            for a in args {
                let n = a.number()?;
                if n.is_nan() {
                    selected = n;
                    break;
                }
                if (if max { n > selected } else { n < selected })
                    || n == 0. && selected == 0. && n.is_sign_positive() == max
                {
                    selected = n
                }
            }
            Number(selected)
        }
        "log" => Number(x.number()?.ln()),
        "log2" => Number(x.number()?.log2()),
        "exp" => Number(x.number()?.exp()),
        "sin" => Number(x.number()?.sin()),
        "cos" => Number(x.number()?.cos()),
        "imul" => Number(
            uint(x.number()?).wrapping_mul(uint(args.get(1).unwrap_or(&Undefined).number()?)) as i32
                as f64,
        ),
        "floor" => Number(x.number()?.floor()),
        "ceil" => Number(x.number()?.ceil()),
        "abs" => Number(x.number()?.abs()),
        "trunc" => Number(x.number()?.trunc()),
        "sqrt" => Number(x.number()?.sqrt()),
        "pow" => binary("**", x.clone(), args.get(1).cloned().unwrap_or(Undefined))?,
        "Number.isNaN" => Bool(matches!(x,Number(n) if n.is_nan())),
        "Number.isFinite" => Bool(matches!(x,Number(n) if n.is_finite())),
        "Number.isInteger" => Bool(matches!(x,Number(n) if n.fract()==0.)),
        "Number.isSafeInteger" => {
            Bool(matches!(x,Number(n) if n.fract()==0.&&n.abs()<9007199254740992.))
        }
        "isNaN" => Bool(x.number()?.is_nan()),
        "isFinite" => Bool(x.number()?.is_finite()),
        _ => return Err(format!("unsupported builtin {name}")),
    })
}
