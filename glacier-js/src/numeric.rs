//! A numeric path for side-effect-free arithmetic inside loops. Validate the
//! entire loop before the first write. There are no calls, property accesses,
//! new bindings, closures or type changes on this path. All other loops keep
//! the normal interpreter's coercions and lexical environment semantics.
use super::{Host, Id, Node, Result, Value::Number, Vm};

type Slot = (usize, usize);

enum Op {
    Load(Slot),
    Constant(f64),
    Calculate(fn(f64, f64) -> f64),
    Store(Slot),
}

fn arithmetic(op: &str) -> Option<Op> {
    Some(Op::Calculate(match op {
        "+" => |x, y| x + y,
        "-" => |x, y| x - y,
        "*" => |x, y| x * y,
        "/" => |x, y| x / y,
        "%" => |x, y| x % y,
        _ => return None,
    }))
}

struct Code {
    operations: Vec<Op>,
    cost: usize,
}

impl<H: Host> Vm<'_, H> {
    fn numeric_slot(&self, id: Id, env: usize) -> Option<Slot> {
        let Node::Name(key) = self.program.nodes[id] else {
            return None;
        };
        let slot = self.lookup(env, key)?;
        matches!(self.scopes[slot.0].bindings[slot.1].1, Number(_)).then_some(slot)
    }

    fn emit_number(&self, id: Id, env: usize, code: &mut Code, depth: u8) -> Option<()> {
        if depth > 24 || code.operations.len() > 256 {
            return None;
        }
        code.cost += 1;
        match self.program.nodes[id] {
            Node::Number(x) => code.operations.push(Op::Constant(x)),
            Node::Name(_) => code.operations.push(Op::Load(self.numeric_slot(id, env)?)),
            Node::Binary(op, a, b) => {
                self.emit_number(a, env, code, depth + 1)?;
                self.emit_number(b, env, code, depth + 1)?;
                code.operations.push(arithmetic(op)?);
            }
            _ => return None,
        }
        Some(())
    }

    fn emit_statement(&self, id: Id, env: usize, code: &mut Code) -> Option<()> {
        let slot = match self.program.nodes[id] {
            Node::Assign(op, key, rhs) => {
                let slot = self.numeric_slot(key, env)?;
                if op != "=" {
                    code.operations.push(Op::Load(slot))
                }
                self.emit_number(rhs, env, code, 0)?;
                if op != "=" {
                    code.operations.push(arithmetic(op.strip_suffix('=')?)?)
                }
                slot
            }
            Node::Update(key, delta, _) => {
                let slot = self.numeric_slot(key, env)?;
                code.operations.push(Op::Load(slot));
                code.operations.push(Op::Constant(delta));
                code.operations.push(arithmetic("+")?);
                slot
            }
            _ => return None,
        };
        if self.scopes[slot.0].bindings[slot.1].2 {
            return None;
        }
        code.cost += 1;
        code.operations.push(Op::Store(slot));
        Some(())
    }

    fn compile_loop(
        &self,
        env: usize,
        test: Id,
        body: Id,
        next: Option<Id>,
    ) -> Option<(Code, Code)> {
        let Node::Binary(op, left, right) = self.program.nodes[test] else {
            return None;
        };
        let mut condition = Code {
            operations: vec![],
            cost: 1,
        };
        self.emit_number(left, env, &mut condition, 0)?;
        self.emit_number(right, env, &mut condition, 0)?;
        condition.operations.push(Op::Calculate(match op {
            "<" => |x, y| u8::from(x < y) as f64,
            ">" => |x, y| u8::from(x > y) as f64,
            "<=" => |x, y| u8::from(x <= y) as f64,
            ">=" => |x, y| u8::from(x >= y) as f64,
            "===" | "==" => |x, y| u8::from(x == y) as f64,
            "!==" | "!=" => |x, y| u8::from(x != y) as f64,
            _ => return None,
        }));
        let mut step = Code {
            operations: vec![],
            cost: 0,
        };
        if let Node::Block(stmts) = &self.program.nodes[body] {
            step.cost += 1;
            for &stmt in stmts {
                self.emit_statement(stmt, env, &mut step)?
            }
        } else {
            self.emit_statement(body, env, &mut step)?;
        }
        if let Some(update) = next {
            self.emit_statement(update, env, &mut step)?;
        }
        Some((condition, step))
    }

    pub(super) fn numeric_loop(
        &mut self,
        env: usize,
        test: Id,
        body: Id,
        next: Option<Id>,
    ) -> Result<bool> {
        let Some((condition, step)) = self.compile_loop(env, test, body, next) else {
            return Ok(false);
        };
        // The emitter bounds expression height and stores consume one result.
        let mut stack = [0f64; 32];
        loop {
            for code in [&condition, &step] {
                self.fuel = self
                    .fuel
                    .checked_sub(code.cost)
                    .ok_or("interpreter limit")?;
                let mut top = 0;
                for op in &code.operations {
                    match *op {
                        Op::Load((scope, slot)) => {
                            let Number(x) = self.scopes[scope].bindings[slot].1 else {
                                unreachable!()
                            };
                            stack[top] = x;
                            top += 1;
                        }
                        Op::Constant(n) => {
                            stack[top] = n;
                            top += 1;
                        }
                        Op::Calculate(f) => {
                            top -= 1;
                            stack[top - 1] = f(stack[top - 1], stack[top]);
                        }
                        Op::Store((scope, slot)) => {
                            top -= 1;
                            self.scopes[scope].bindings[slot].1 = Number(stack[top])
                        }
                    }
                }
                if top == 1 && stack[0] == 0. {
                    return Ok(true);
                }
            }
        }
    }
}

// Prefix parsers stop at the first invalid digit. Number(), in contrast,
// requires the entire input to be a valid numeric string.
pub(super) fn parse_int(input: &str, radix: f64) -> f64 {
    let mut rest = input.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let sign = if rest.starts_with('-') { -1. } else { 1. };
    if rest.starts_with(['-', '+']) {
        rest = &rest[1..]
    }
    let mut base = radix.trunc().rem_euclid(4294967296.) as u32;
    if base == 0 || base == 16 {
        if rest.starts_with("0x") || rest.starts_with("0X") {
            rest = &rest[2..];
            base = 16
        } else if base == 0 {
            base = 10
        }
    }
    if !(2..=36).contains(&base) {
        return f64::NAN;
    }
    let mut value = 0.;
    let mut seen = false;
    for c in rest.chars() {
        let Some(n) = c.to_digit(base) else { break };
        seen = true;
        value = value * base as f64 + n as f64;
    }
    if seen {
        sign * value
    } else {
        f64::NAN
    }
}

pub(super) fn parse_float(input: &str) -> f64 {
    let s = input.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let bytes = s.as_bytes();
    let mut i = usize::from(s.starts_with(['+', '-']));
    if s[i..].starts_with("Infinity") {
        return if s.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let start = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1
        }
    }
    if i == start {
        return f64::NAN;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let exponent = i;
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1
        }
        let digits = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1
        }
        if i == digits {
            i = exponent
        }
    }
    s[..i].parse().unwrap_or(f64::NAN)
}
