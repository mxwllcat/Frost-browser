//! Run one classic script in a fresh JS realm for comparison with glacier-js.
use boa_engine::{Context, Script, Source};
use std::time::Instant;

fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("usage: boa_js FILE.js")?;
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let mut context = Context::default();
    let script = Script::parse(Source::from_bytes(&source), None, &mut context)
        .map_err(|e| e.to_string())?;
    script.codeblock(&mut context).map_err(|e| e.to_string())?;
    let compiled = start.elapsed();
    let value = script.evaluate(&mut context).map_err(|e| e.to_string())?;
    context.run_jobs().map_err(|e| e.to_string())?;
    let done = start.elapsed();
    eprintln!(
        "{} {} us",
        compiled.as_micros(),
        (done - compiled).as_micros()
    );
    if std::env::var_os("FROST_JS_BENCH").is_some() {
        std::io::stdin()
            .read_line(&mut String::new())
            .map_err(|e| e.to_string())?;
    }
    println!(
        "{}",
        value
            .to_string(&mut context)
            .map_err(|e| e.to_string())?
            .to_std_string_escaped()
    );
    Ok(())
}
