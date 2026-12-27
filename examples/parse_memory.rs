//! Measure Boa's parser and bytecode compiler on a local bundle without executing it.
use boa_engine::{Context, Script, Source};
fn report(stage: &str) {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|l| l.starts_with("VmRSS:") || l.starts_with("VmHWM:"))
        {
            println!("{stage} {line}");
        }
    }
}
fn main() {
    let code = std::fs::read(std::env::args_os().nth(1).expect("JS file")).unwrap();
    let mut context = Context::default();
    report("start");
    if std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--module")) {
        let module =
            boa_engine::Module::parse(Source::from_bytes(&code), None, &mut context).unwrap();
        report("module parse");
        std::hint::black_box(module);
        return;
    }
    let script = Script::parse(Source::from_bytes(&code), None, &mut context).unwrap();
    report("parse");
    let _bytecode = script.codeblock(&mut context).unwrap();
    report("compile");
    boa_engine::gc::force_collect();
    report("collect");
}
