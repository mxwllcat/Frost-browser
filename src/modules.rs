use crate::engine::script_source;
use boa_engine::{
    builtins::promise::PromiseState,
    module::{ModuleLoader, ModuleRequest, Referrer},
    Context, JsNativeError, JsResult, Module, Source,
};
use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc};
use url::Url;

#[derive(Default)]
pub struct Loader {
    cache: RefCell<HashMap<String, Module>>,

    pub base: RefCell<Option<Url>>,
}
impl Loader {
    fn parse(&self, url: &str, code: &str, c: &mut Context) -> JsResult<Module> {
        if let Some(m) = self.cache.borrow().get(url) {
            return Ok(m.clone());
        }
        let _pause = crate::engine::ExecutionGuard::pause();
        let m = Module::parse(Source::from_bytes(code).with_path(Path::new(url)), None, c)?;
        self.cache.borrow_mut().insert(url.into(), m.clone());
        Ok(m)
    }
}
impl ModuleLoader for Loader {
    fn init_import_meta(
        self: Rc<Self>,
        meta: &boa_engine::object::JsObject,
        module: &Module,
        c: &mut Context,
    ) {
        if let Some(path) = module.path().and_then(Path::to_str) {
            let _ = meta.create_data_property(
                boa_engine::js_string!("url"),
                boa_engine::JsString::from(path),
                c,
            );
        }
    }

    async fn load_imported_module(
        self: Rc<Self>,
        from: Referrer,
        request: ModuleRequest,
        c: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let error = |s: String| JsNativeError::typ().with_message(s);
        let spec = request.specifier().to_std_string_escaped();
        let base = from
            .path()
            .and_then(Path::to_str)
            .and_then(|s| Url::parse(s).ok())
            .or_else(|| self.base.borrow().clone())
            .ok_or_else(|| error("Нет URL документа".into()))?;
        if !spec.starts_with('/')
            && !spec.starts_with("./")
            && !spec.starts_with("../")
            && Url::parse(&spec).is_err()
        {
            return Err(error(format!("Неизвестный модуль {spec}")).into());
        }
        let url = base.join(&spec).map_err(|e| error(e.to_string()))?;
        let key = url.as_str();
        if let Some(m) = self.cache.borrow().get(key) {
            return Ok(m.clone());
        }
        let code = script_source(key).map_err(error)?;
        self.parse(key, &code, &mut c.borrow_mut())
    }
}
pub fn evaluate(c: &mut Context, name: Option<&str>, code: &str) -> Result<(), String> {
    let loader = c.downcast_module_loader::<Loader>().unwrap();
    // Inline modules share a document URL but have distinct identities.
    let module = if let Some(name) = name {
        loader.parse(name, code, c)
    } else {
        let base = loader.base.borrow();
        let url = base.as_ref().ok_or("Нет URL документа")?;
        Module::parse(
            Source::from_bytes(code).with_path(Path::new(url.as_str())),
            None,
            c,
        )
    }
    .map_err(|e| e.to_string())?;
    let _guard = crate::engine::ExecutionGuard::arm();
    let promise = module.load_link_evaluate(c);
    c.run_jobs().map_err(|e| e.to_string())?;
    match promise.state() {
        PromiseState::Rejected(reason) => {
            let mut message = reason
                .to_string(c)
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            if let Some(obj) = reason.as_object() {
                if let Ok(stack) = obj.get(boa_engine::js_string!("stack"), c) {
                    if let Some(text) = stack.as_string() {
                        message.push('\n');
                        message.extend(text.to_std_string_escaped().chars().take(4096));
                    }
                }
            }
            Err(message)
        }
        PromiseState::Pending => Err("Ожидание асинхронного модуля".into()),
        _ => Ok(()),
    }
}
