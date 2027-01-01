//! An asynchronous module request belongs to the realm. Downloads can
//! complete in any order. Evaluate each URL after all its dependencies.
use super::*;

struct Link<'a> {
    program: &'a Program<'a>,
    children: Vec<String>,
}

#[derive(Default)]
pub(super) struct Loader<'a> {
    pub(super) active: HashMap<u32, String>,
    pub(super) ready: HashMap<String, Exports>,
    graph: IndexMap<String, Link<'a>>,
    waiters: HashMap<String, Vec<usize>>,
    failures: HashMap<String, Value>,
    namespaces: HashMap<String, Value>,
    pumping: bool,
    started: usize,
}
impl<'a, H: Host> Vm<'a, H> {
    fn module_url(&mut self, spec: String, base: Value) -> Result<String> {
        self.host
            .invoke(None, "resolveModule", &[Text(spec), base])?
            .text()
    }
    fn request_module(&mut self, url: &str) -> Result<()> {
        if self.loader.ready.contains_key(url)
            || self.loader.graph.contains_key(url)
            || self.loader.failures.contains_key(url)
            || self.loader.active.values().any(|entry| entry == url)
        {
            return Ok(());
        }
        if self.loader.started >= 128 {
            return Err("module count limit".into());
        }
        let Host(id) = self.host.invoke(None, "loadModule", &[Text(url.into())])? else {
            return Err("invalid module request".into());
        };
        self.loader.started += 1;
        self.loader.active.insert(id, url.into());
        Ok(())
    }
    fn module_failure(&mut self, reason: String) -> Value {
        self.object(ObjectData {
            fields: IndexMap::from([
                ("name".into(), Text("TypeError".into())),
                ("message".into(), Text(reason)),
            ]),
            error: Some("TypeError"),
            ..Default::default()
        })
    }
    pub(super) fn import_module(&mut self, spec: String, base: Value) -> Result<Value> {
        let target = self.pending();
        let result = (|| -> Result<String> {
            let url = self.module_url(spec, base)?;
            self.request_module(&url)?;
            Ok(url)
        })();
        match result {
            Ok(url) => self.loader.waiters.entry(url).or_default().push(target),
            Err(msg) => {
                let cause = self.module_failure(msg);
                self.settle(target, true, cause)?
            }
        }
        Ok(Object(target))
    }
    pub(super) fn namespace_object(&mut self, module: &Exports) -> Value {
        let mut keys: Vec<_> = module.0.keys().cloned().collect();
        keys.sort();
        let Object(id) = self.object(ObjectData {
            fields: keys.into_iter().map(|name| (name, Undefined)).collect(),
            frozen: true,
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.namespaces.insert(id, module.0.clone());
        Object(id)
    }
    pub(super) fn import_response(
        &mut self,
        url: String,
        failed: bool,
        value: Value,
    ) -> Result<()> {
        if failed {
            self.loader.failures.insert(url, value);
            return Ok(());
        }
        let result = (|| -> Result<Link<'a>> {
            let Text(source) = value else {
                return Err("module source is not text".into());
            };
            let program = self
                .dynamic
                .ok_or("dynamic import disabled")?
                .compile_source(source, true)?;
            if program.imports.len() > 128 {
                return Err("module fanout limit".into());
            }
            let mut children = vec![];
            for request in &program.imports {
                let location = self.module_url(request.specifier.clone(), Text(url.clone()))?;
                if location == url {
                    return Err("module cycle".into());
                }
                self.request_module(&location)?;
                children.push(location);
            }
            Ok(Link { program, children })
        })();
        match result {
            Ok(link) => {
                self.loader.graph.insert(url, link);
            }
            Err(msg) => {
                let cause = self.module_failure(msg);
                self.loader.failures.insert(url, cause);
            }
        }
        Ok(())
    }

    pub(super) fn pump_modules(&mut self) -> Result<()> {
        if self.loader.pumping || self.loader.waiters.is_empty() {
            return Ok(());
        }
        self.loader.pumping = true;
        let result = self.link_modules();
        self.loader.pumping = false;
        result
    }
    fn link_modules(&mut self) -> Result<()> {
        loop {
            let mut pending = false;
            let leaf = self
                .loader
                .graph
                .iter()
                .find(|(_, link)| {
                    if link
                        .children
                        .iter()
                        .any(|url| self.loader.failures.contains_key(url))
                    {
                        return true;
                    }
                    link.children.iter().all(|url| {
                        let Some(module) = self.loader.ready.get(url) else {
                            return false;
                        };
                        if let Some(id) = module.1 {
                            if self.tasks.promises[&id].result.is_none() {
                                pending = true;
                                return false;
                            }
                        }
                        true
                    })
                })
                .map(|(url, _)| url.clone());
            let Some(url) = leaf else {
                if !pending && self.loader.active.is_empty() && !self.loader.graph.is_empty() {
                    let reason = self.module_failure("cyclic module dependency".into());
                    for (url, _) in self.loader.graph.drain(..) {
                        self.loader.failures.insert(url, reason.clone());
                    }
                }
                break;
            };
            let Link { program, children } = self.loader.graph.shift_remove(&url).unwrap();
            if let Some(reason) = children
                .iter()
                .find_map(|s| self.loader.failures.get(s))
                .cloned()
            {
                self.loader.failures.insert(url, reason);
                continue;
            }
            let deps = children
                .iter()
                .map(|s| self.loader.ready[s].clone())
                .collect::<Vec<_>>();
            if let Some(reason) = deps
                .iter()
                .filter_map(|dep| dep.1)
                .find_map(|p| self.tasks.promises[&p].result.as_ref()?.as_ref().err())
            {
                self.loader.failures.insert(url, reason.clone());
                continue;
            }
            let prior = (
                self.program,
                self.thrown.take(),
                self.returning.take(),
                self.active.take(),
            );
            let outcome = self.module(program, &url, &deps);
            let failure = self.thrown.take();
            (self.program, self.thrown, self.returning, self.active) = prior;
            if let Err(message) = outcome {
                let reason = failure.unwrap_or_else(|| self.module_failure(message));
                self.loader.failures.insert(url, reason);
            }
        }
        for url in self.loader.waiters.keys().cloned().collect::<Vec<_>>() {
            let (rejected, value) = if let Some(error) = self.loader.failures.get(&url) {
                (true, error.clone())
            } else if let Some(module) = self.loader.ready.get(&url).cloned() {
                if let Some(p) = module.1 {
                    let Some(outcome) = self.tasks.promises[&p].result.clone() else {
                        continue;
                    };
                    if let Err(error) = outcome {
                        self.loader.failures.insert(url.clone(), error.clone());
                        for target in self.loader.waiters.remove(&url).unwrap_or_default() {
                            self.settle(target, true, error.clone())?
                        }
                        continue;
                    }
                }
                let object = if let Some(ns) = self.loader.namespaces.get(&url) {
                    ns.clone()
                } else {
                    let value = self.namespace_object(&module);
                    self.loader.namespaces.insert(url.clone(), value.clone());
                    value
                };
                (false, object)
            } else {
                continue;
            };
            for target in self.loader.waiters.remove(&url).unwrap_or_default() {
                self.settle(target, rejected, value.clone())?
            }
        }
        Ok(())
    }
}
