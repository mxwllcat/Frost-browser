//! Opt-in worker diagnostics. Do not retain JS objects or call into page
//! getters while Boa is processing an exception or scheduling a reaction.
use boa_engine::{
    builtins::promise::PromiseState, object::builtins::JsPromise, Context, JsError, JsObject,
    JsString, JsValue,
};
use std::cell::RefCell;
use std::time::Instant;

struct Trace {
    start: Instant,
    remaining: u16,
}
thread_local! { static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) }; }
pub(super) fn init() {
    if std::env::var_os("FROST_TRACE_ERRORS").as_deref() == Some(std::ffi::OsStr::new("1")) {
        TRACE.set(Some(Trace {
            start: Instant::now(),
            remaining: 96,
        }));
    }
}

fn label(name: &str) -> String {
    name.chars()
        .take(80)
        .filter(|c| c.is_ascii_alphanumeric() || "_.$-".contains(*c))
        .collect()
}

fn source_name(source: &str) -> String {
    let name = source
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default();
    label(name)
}

fn summary(message: &str) -> String {
    // Match engine diagnostics rather than printing arbitrary thrown data.
    let first = message
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(['\'', '"', '`']);
    for suffix in [
        " is not defined",
        " is not a function",
        " is not a constructor",
        " is not callable",
    ] {
        if message.ends_with(suffix)
            && first.len() <= 72
            && message.split_whitespace().count() == suffix.split_whitespace().count() + 1
        {
            return format!("{}{suffix}", label(first));
        }
    }
    for hint in [
        "cannot read property",
        "cannot convert",
        "not callable",
        "not a function",
        "not defined",
        "invalid receiver",
        "not supported",
        "is not a constructor",
        "is undefined",
        "is null",
        "stack overflow",
        "recursion limit",
        "Метод запрещён",
        "Запрос отклонён",
    ] {
        if message.contains(hint) {
            return hint.into();
        }
    }
    "exception".into()
}

fn description(reason: &JsValue, c: &Context) -> String {
    let Some(obj) = reason.as_object() else {
        return "non-object rejection".into();
    };
    let Ok(data) = obj.try_borrow() else {
        return "object".into();
    };
    if !obj.is::<boa_engine::builtins::error::Error>() {
        return "object".into();
    }
    let property = |name: &str| {
        let d = data.properties().get(&JsString::from(name).into())?;
        let v = d.value()?.as_string()?;
        (v.len() <= 512).then(|| v.to_std_string_escaped())
    };
    let constructors = c.intrinsics().constructors();
    let proto = data.prototype();
    let kind = if proto == Some(constructors.reference_error().prototype()) {
        "ReferenceError"
    } else if proto == Some(constructors.type_error().prototype()) {
        "TypeError"
    } else if proto == Some(constructors.syntax_error().prototype()) {
        "SyntaxError"
    } else if proto == Some(constructors.range_error().prototype()) {
        "RangeError"
    } else {
        "Error"
    };
    let reason = property("message").map(|m| summary(&m)).unwrap_or_default();
    format!("{kind} {reason}")
}

fn emit(stage: &str, details: impl FnOnce() -> String) {
    TRACE.with_borrow_mut(|state| {
        if let Some(trace) = state {
            if trace.remaining > 0 {
                trace.remaining -= 1;
                eprintln!(
                    "Glacier JS +{}ms {stage} {}",
                    trace.start.elapsed().as_millis(),
                    details()
                );
            }
        }
    })
}

pub(super) fn exception(stage: &str, source: &str, error: &JsError, c: &Context) {
    emit(stage, || {
        let kind = if let Some(engine) = error.as_engine() {
            use boa_engine::error::{EngineError, RuntimeLimitError};
            let cause = match engine {
                EngineError::RuntimeLimit(RuntimeLimitError::StackSize) => "VM stack",
                EngineError::RuntimeLimit(RuntimeLimitError::Recursion) => "recursion",
                EngineError::RuntimeLimit(RuntimeLimitError::LoopIteration) => "iteration count",
                _ => "engine",
            };
            format!("EngineError {cause}")
        } else if let Some(native) = error.as_native() {
            let class = if native.is_type() {
                "TypeError"
            } else if native.is_reference() {
                "ReferenceError"
            } else if native.is_syntax() {
                "SyntaxError"
            } else {
                "Error"
            };
            format!("{class} {}", summary(native.message()))
        } else {
            error
                .as_opaque()
                .map(|reason| description(reason, c))
                .unwrap_or_default()
        };
        format!("{} {kind}", source_name(source))
    })
}

fn trace_value(stage: &str, reason: &JsValue, c: &Context) {
    emit(stage, || {
        let mut details = description(reason, c);
        for frame in c.stack_trace().take(4) {
            let loc = frame.position();
            let path = loc.path.to_string();
            if let Some(pos) = loc.position {
                details.push_str(&format!(
                    " {}:{}:{}",
                    source_name(&path),
                    pos.line_number(),
                    pos.column_number()
                ));
            }
        }
        details
    })
}

pub(super) fn rejected(object: &JsObject, c: &Context) {
    if !TRACE.with_borrow(|t| t.as_ref().is_some_and(|t| t.remaining > 0)) {
        return;
    }
    if let Ok(p) = JsPromise::from_object(object.clone()) {
        if let PromiseState::Rejected(reason) = p.state() {
            trace_value("reject", &reason, c)
        }
    }
}

pub(super) fn install(c: &mut Context) {
    if !TRACE.with_borrow(Option::is_some) {
        return;
    }
    c.register_global_builtin_callable(
        JsString::from("__traceFault"),
        2,
        boa_engine::NativeFunction::from_fn_ptr(|_, args, c| {
            let stage = match args.first().and_then(JsValue::as_number) {
                Some(1.) => "timer",
                Some(2.) => "listener",
                Some(3.) => "element",
                Some(4.) => "microtask",
                _ => "callback",
            };
            if let Some(reason) = args.get(1) {
                trace_value(stage, reason, c)
            }
            Ok(JsValue::undefined())
        }),
    )
    .unwrap()
}
