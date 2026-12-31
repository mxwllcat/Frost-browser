use glacier_js::{execute, parse, Result};
use std::time::Instant;

// A process exit with a pending promise must never count as a passing
// asynchronous test. The runner also rejects repeated completion signals.
#[derive(Default)]
struct AsyncHarness {
    done: bool,
    failed: bool,
}
impl glacier_js::Host for AsyncHarness {
    fn global(&mut self, key: &str) -> Option<glacier_js::Value> {
        (key == "$DONE").then_some(glacier_js::Value::Builtin("web:done"))
    }
    fn invoke(
        &mut self,
        _: Option<u32>,
        name: &str,
        args: &[glacier_js::Value],
    ) -> Result<glacier_js::Value> {
        if name != "done" {
            return Err("unknown harness method".into());
        }
        self.failed |= self.done
            || args
                .first()
                .is_some_and(|v| *v != glacier_js::Value::Undefined);
        self.done = true;
        Ok(glacier_js::Value::Undefined)
    }
}
fn run_async(program: &glacier_js::Program<'_>) -> Result<String> {
    let mut vm = glacier_js::Vm::new(program, AsyncHarness::default());
    vm.script(program)?;
    vm.checkpoint()?;
    if !vm.host.done {
        return Err("missing $DONE".into());
    }
    if vm.host.failed {
        return Err("failed or repeated $DONE".into());
    }
    Ok("completed".into())
}

fn main() -> Result<()> {
    let mut paths: Vec<_> = std::env::args().skip(1).collect();
    let asynchronous = paths.first().is_some_and(|name| name == "--async-test");
    if asynchronous {
        paths.remove(0);
    }
    if paths.is_empty() {
        return Err("usage: glacier-js FILE.js ...".into());
    }

    for path in paths {
        let source = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let start = Instant::now();
        let program = parse(&source).map_err(|err| format!("{path}: {err}"))?;
        let parsed = start.elapsed();
        let value = (if asynchronous {
            run_async(&program)
        } else {
            execute(&program)
        })
        .map_err(|err| format!("{path}: {err}"))?;
        let elapsed = start.elapsed();
        eprintln!(
            "{} {} us",
            parsed.as_micros(),
            (elapsed - parsed).as_micros()
        );
        if std::env::var_os("FROST_JS_BENCH").is_some() {
            std::io::stdin()
                .read_line(&mut String::new())
                .map_err(|e| e.to_string())?;
        }
        println!("{value}");
    }
    Ok(())
}
