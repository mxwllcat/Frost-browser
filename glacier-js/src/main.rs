use glacier_js::{execute, parse, Result};
use std::time::Instant;

fn main() -> Result<()> {
    let paths: Vec<_> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        return Err("usage: glacier-js FILE.js ...".into());
    }

    for path in paths {
        let source = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let start = Instant::now();
        let program = parse(&source).map_err(|err| format!("{path}: {err}"))?;
        let parsed = start.elapsed();
        let value = execute(&program).map_err(|err| format!("{path}: {err}"))?;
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
