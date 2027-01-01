//! Same-origin classic document modules. Discover direct imports in waves.
//! The request policy, resource budgets and ordered capture are shared with
//! classic scripts. Dependencies execute once, before their dependents.
use super::*;
use std::collections::HashMap;

type Source = (String, String, usize);
struct Entry {
    url: Url,
    source: Result<usize, String>,
    imports: Vec<usize>,
}
#[derive(Default)]
pub(super) struct Graph {
    entries: Vec<Entry>,
    roots: Vec<usize>,
    waiting: Vec<(usize, Script)>,
    by_url: HashMap<Url, usize>,
    pub(super) syntax: HashMap<usize, usize>,
    pub(super) node_count: usize,
}

pub(super) fn resolve(base: &Url, specifier: &str) -> Result<Url, String> {
    if !["./", "../", "/"]
        .iter()
        .any(|prefix| specifier.starts_with(prefix))
        && Url::parse(specifier).is_err()
    {
        return Err("unsupported bare specifier".into());
    }
    let url = base.join(specifier).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || base.origin() != url.origin()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("module URL denied".into());
    }
    Ok(url)
}

impl Graph {
    pub(super) fn enqueue_roots(
        base: &Url,
        roots: Vec<(Option<String>, Script)>,
        queue: &mut Pipeline,
    ) -> Self {
        let mut graph = Self::default();
        for (name, script) in roots {
            let url = match name {
                Some(path) => resolve(base, &path),
                None => Ok(base.clone()),
            };
            let index = match url {
                Ok(url) => graph.register(url, script, queue),
                Err(message) => {
                    let id = graph.entries.len();
                    graph.entries.push(Entry {
                        url: base.clone(),
                        imports: vec![],
                        source: Err(message),
                    });
                    id
                }
            };
            graph.roots.push(index)
        }
        graph
    }

    pub(super) fn root_count(&self) -> usize {
        self.roots.len()
    }

    pub(super) fn discover(
        &mut self,
        sources: &mut Vec<Source>,
        used: &mut usize,
        queue: &mut Pipeline,
    ) {
        let graph = self;
        let mut depth = 0;
        while !graph.waiting.is_empty() {
            queue.fill();
            for (index, script) in std::mem::take(&mut graph.waiting) {
                let base = graph.entries[index].url.clone();
                let result = (|| -> Result<(), String> {
                    let source = script.load(queue)?;
                    if *used + source.len() > 28 * 1024 * 1024 {
                        return Err("module bytes limit".into());
                    }
                    *used += source.len();
                    // The pre-scan uses the JS grammar, so commented or
                    // stringified imports cannot issue requests.
                    let module = glacier_js::parse_module(
                        &source,
                        glacier_js::document_node_limit(source.len(), 0),
                    )?;
                    if module.imports.len() > 128 {
                        return Err("module fanout limit".into());
                    }
                    // The syntax pass already gave the exact cost including
                    // the compact representation of deferred function bodies.
                    let count = module.node_count();
                    if graph.node_count + count > glacier_js::DOCUMENT_NODES {
                        return Err("module tree budget".into());
                    }
                    graph.node_count += count;
                    graph.syntax.insert(sources.len(), module.peak_nodes);
                    let mut imports = vec![];
                    for request in &module.imports {
                        if graph.entries.len() >= 256 || depth >= 32 {
                            return Err("module graph limit".into());
                        }
                        let url = resolve(&base, &request.specifier)?;
                        let script = Script::External(url.to_string(), Mode::SameOrigin);
                        imports.push(graph.register(url, script, queue));
                    }
                    graph.entries[index].imports = imports;
                    graph.entries[index].source = Ok(sources.len());
                    sources.push((base.path().to_string(), source, 0));
                    Ok(())
                })();
                if let Err(e) = result {
                    graph.entries[index].source = Err(format!("{} · {e}", base.path()))
                }
            }
            depth += 1;
        }
    }
    fn register(&mut self, url: Url, script: Script, queue: &mut Pipeline) -> usize {
        let i = self.entries.len();
        if matches!(script, Script::External(..)) {
            if let Some(id) = self.by_url.get(&url) {
                return *id;
            }
            self.by_url.insert(url.clone(), i);
            queue.enqueue(&script);
        }
        self.entries.push(Entry {
            url,
            imports: vec![],
            source: Err("module not loaded".into()),
        });
        self.waiting.push((i, script));
        i
    }
    pub fn evaluate<'a>(
        &self,
        vm: &mut Vm<'a, dom::Dom>,
        programs: &'a [Result<glacier_js::Program<'a>, String>],
        logs: &mut Vec<String>,
    ) -> usize {
        let mut cache = HashMap::new();
        let mut count = 0;
        for &root in &self.roots {
            match self.visit(root, vm, programs, &mut cache) {
                Ok(_) => count += 1,
                Err(e) => logs.push(format!(
                    "Module · {} · {}",
                    self.entries[root].url.path(),
                    e.chars().take(360).collect::<String>()
                )),
            }
            dispatch(vm);
        }
        count
    }
    fn visit<'a>(
        &self,
        i: usize,
        vm: &mut Vm<'a, dom::Dom>,
        programs: &'a [Result<glacier_js::Program<'a>, String>],
        cache: &mut HashMap<usize, Result<glacier_js::Exports, String>>,
    ) -> Result<glacier_js::Exports, String> {
        if let Some(item) = cache.get(&i) {
            return item.clone();
        }
        let current = &self.entries[i];
        let result = (|| {
            let code = programs[*current.source.as_ref().map_err(Clone::clone)?]
                .as_ref()
                .map_err(|msg| format!("{} · {msg}", current.url.path()))?;
            let record = vm.instantiate_module(code, current.url.as_str())?;
            cache.insert(i, Ok(record.exports()));
            let deps = current
                .imports
                .iter()
                .map(|&j| self.visit(j, vm, programs, cache))
                .collect::<Result<Vec<_>, _>>()?;
            let _guard = ExecutionGuard::arm();
            vm.evaluate_module(record, code, current.url.as_str(), &deps)
                .map_err(|why| format!("{} · {why}", current.url.path()))
        })();
        cache.insert(i, result.clone());
        result
    }
}
