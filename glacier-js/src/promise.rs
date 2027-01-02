//! Document-local promises and microtasks. Only the interpreter thread owns JS values.
use super::*;
use std::collections::VecDeque;
type Outcome = std::result::Result<Value, Value>;

#[derive(Default)]
pub(super) struct Promise {
    pub(super) result: Option<Outcome>,
    handled: bool,
    reactions: Vec<Reaction>,
}
enum Reaction {
    Adopt(usize, Value, Value),
    Chain(usize, Value, Value),
    Resume(Box<AsyncRun>),
    Forward(usize),
    Collect(usize, usize),
    Finally(usize, Value),
    Restore(usize, Outcome),
    Microtask(Value),
}
#[derive(Clone, Copy)]
pub(super) struct Resolver {
    target: usize,
    reject: bool,
    pair: usize,
}

#[derive(Clone, Copy)]
enum GroupMode {
    All,
    Settled,
    Any,
}
struct Group {
    values: Vec<Value>,
    left: usize,
    mode: GroupMode,
}

#[derive(Default)]
pub(super) struct Tasks<'a> {
    prototype: Option<usize>,
    generators: HashMap<usize, Generator<'a>>,
    pub(super) promises: HashMap<usize, Promise>,
    pub(super) names: HashMap<usize, String>,
    unhandled: std::collections::BTreeSet<usize>,
    called: std::collections::HashSet<usize>,
    pub(super) functions: HashMap<usize, Resolver>,
    pub(super) external: HashMap<u32, usize>,
    jobs: VecDeque<(Reaction, Outcome)>,
    groups: HashMap<usize, Group>,
    suspended: HashMap<usize, &'a Program<'a>>,
}

// A suspended tree walk retains only the current path, completed operands of
// each unfinished expression and the next statement of each enclosing block.
#[derive(Default)]
pub(super) struct Frame {
    children: Vec<Value>,
    cursor: usize,
    pc: usize,
    pub(super) scope: Option<usize>,
    pub(super) completion: Option<(Option<Value>, Option<Value>)>,
    iterator: Option<IteratorState>,
}
pub(super) struct AsyncRun {
    target: usize,
    body: Id,
    env: usize,
    generator: Option<usize>,
    yielding: Option<Value>,
    frames: Vec<Frame>,
    depth: usize,
    await_site: Option<Id>,
    resume: Option<Outcome>,
    waiting: Option<usize>,
}
impl AsyncRun {
    pub(super) fn new(target: usize, body: Id, env: usize) -> Self {
        Self {
            target,
            body,
            env,
            generator: None,
            yielding: None,
            frames: vec![],
            await_site: None,
            depth: 0,
            resume: None,
            waiting: None,
        }
    }
    pub(super) fn current(&mut self) -> &mut Frame {
        &mut self.frames[self.depth - 1]
    }
}
// Keep generator requests in arrival order, including requests made while
// a previous next() is waiting on a promise owned by another script.
struct Generator<'a> {
    program: &'a Program<'a>,
    run: Option<AsyncRun>,
    requests: VecDeque<(usize, Value)>,
    started: bool,
    finished: bool,
}
struct IteratorState {
    source: Value,
    index: usize,
    env: Option<usize>,
}
impl<'a, H: Host> Vm<'a, H> {
    pub(super) fn async_generator(&mut self, body: Id, env: usize) -> Value {
        let Object(id) = self.object(ObjectData {
            fields: IndexMap::from([("next".into(), Builtin("Promise.next"))]),
            ..Default::default()
        }) else {
            unreachable!()
        };
        let mut run = AsyncRun::new(0, body, env);
        run.generator = Some(id);
        self.tasks.generators.insert(
            id,
            Generator {
                program: self.program,
                run: Some(run),
                requests: VecDeque::new(),
                started: false,
                finished: false,
            },
        );
        Object(id)
    }
    pub(super) fn iterator_result(&mut self, value: Value, done: bool) -> Value {
        self.object(ObjectData {
            fields: IndexMap::from([("value".into(), value), ("done".into(), Bool(done))]),
            ..Default::default()
        })
    }
    fn next_generator(&mut self, id: usize, input: Value) -> Result<Value> {
        if !self.tasks.generators.contains_key(&id) {
            return self.raise("TypeError", "invalid async iterator");
        }
        let target = self.pending();
        let state = self.tasks.generators.get_mut(&id).unwrap();
        if state.requests.len() >= 1024 {
            return Err("iterator queue limit".into());
        }
        state.requests.push_back((target, input));
        self.advance_generator(id)?;
        Ok(Object(target))
    }
    fn advance_generator(&mut self, id: usize) -> Result<()> {
        loop {
            let state = self.tasks.generators.get_mut(&id).unwrap();
            if state.run.is_none() && !state.finished {
                return Ok(());
            }
            let Some((target, reply)) = state.requests.pop_front() else {
                return Ok(());
            };
            if state.finished {
                let end = self.iterator_result(Undefined, true);
                self.settle(target, false, end)?;
                continue;
            }
            let mut run = state.run.take().unwrap();
            run.target = target;
            let response = state.started.then_some(Ok(reply));
            state.started = true;
            let outer = std::mem::replace(&mut self.program, state.program);
            let result = self.resume(run, response);
            self.program = outer;
            return result;
        }
    }
    pub(super) fn yield_value(&mut self, id: Id, env: usize) -> Result<Value> {
        if self.frame_pc() == 1 {
            let run = self.active.as_mut().unwrap();
            return run
                .resume
                .take()
                .unwrap_or(Ok(Undefined))
                .map_err(|reason| {
                    self.thrown = Some(reason);
                    "generator rejected".into()
                });
        }
        let value = self.await_value(id, env)?;
        self.frame_step(1);
        self.active.as_mut().unwrap().yielding = Some(value);
        Err("yield suspension".into())
    }
    pub(super) fn delegate(&mut self, source: Id, env: usize) -> Result<Value> {
        if self.active.is_none() {
            return Err("yield outside generator".into());
        }
        let mut state = if self.frame_pc() == 0 {
            let input = self.eval(source, env)?;
            self.frame_step(1);
            IteratorState {
                source: input,
                index: 0,
                env: None,
            }
        } else {
            self.active
                .as_mut()
                .unwrap()
                .current()
                .iterator
                .take()
                .ok_or("missing delegation state")?
        };
        let reply = if self.frame_pc() > 1 {
            let outcome = self
                .active
                .as_mut()
                .unwrap()
                .resume
                .take()
                .ok_or("missing iterator result")?;
            outcome.map_err(|reason| {
                self.thrown = Some(reason);
                "iterator rejected".to_string()
            })?
        } else {
            Undefined
        };
        let (step, pending) = match self.frame_pc() {
            1 | 4 => {
                let record = if let Object(id) = state.source {
                    if self.tasks.generators.contains_key(&id) {
                        self.next_generator(id, reply)?
                    } else {
                        self.next_value(&mut state)?
                    }
                } else {
                    self.next_value(&mut state)?
                };
                (2, self.assimilate(record)?)
            }
            2 => {
                let value = self.field(&reply, "value");
                if self.field(&reply, "done").truth() {
                    return Ok(value);
                }
                (3, self.assimilate(value)?)
            }
            3 => {
                self.frame_step(4);
                let run = self.active.as_mut().unwrap();
                run.current().iterator = Some(state);
                run.yielding = Some(reply);
                return Err("delegated yield".into());
            }
            _ => return Err("invalid generator state".into()),
        };
        self.frame_step(step);
        let run = self.active.as_mut().unwrap();
        run.current().iterator = Some(state);
        run.waiting = Some(pending);
        Err("delegation suspended".into())
    }
    fn next_value(&mut self, iter: &mut IteratorState) -> Result<Value> {
        let index = iter.index;
        iter.index += 1;
        let key = index.to_string();
        let item = match iter.source {
            Object(id) if self.tasks.generators.contains_key(&id) => {
                return self.next_generator(id, Undefined)
            }
            Object(id)
                if self.objects[id]
                    .length
                    .is_some_and(|len| index < len as usize) =>
            {
                Some(self.property(id, &key))
            }
            Object(id) if self.objects[id].length.is_some() => None,
            Host(id) if self.host.get(id, "length")?.number()? > index as f64 => {
                Some(self.host.get(id, &key)?)
            }
            Host(_) => None,
            Text(ref s) => s.chars().nth(index).map(|c| Text(c.to_string())),
            _ => return self.raise("TypeError", "expected iterable"),
        };
        Ok(self.iterator_result(item.clone().unwrap_or(Undefined), item.is_none()))
    }
    pub(super) fn iterate(
        &mut self,
        kind: &str,
        key: &'a str,
        source: Id,
        body: Id,
        asynchronous: bool,
        env: usize,
        loop_id: usize,
    ) -> Result<Value> {
        let mut state = if self.frame_pc() == 0 {
            let mut input = self.eval(source, env)?;
            if matches!(input,Object(i) if self.collections.contains_key(&i)) {
                input = self.collection_values(input)?;
            }
            self.frame_step(1);
            IteratorState {
                source: input,
                index: 0,
                env: None,
            }
        } else {
            self.active
                .as_mut()
                .unwrap()
                .current()
                .iterator
                .take()
                .ok_or("missing iterator")?
        };
        loop {
            if self.fuel == 0 || self.objects.len() > 199_990 {
                return Err("iterator limit".into());
            }
            self.fuel -= 1;
            if self.frame_pc() <= 1 {
                let record = self.next_value(&mut state)?;
                if asynchronous {
                    let p = self.assimilate(record)?;
                    self.frame_step(2);
                    let run = self.active.as_mut().unwrap();
                    run.current().iterator = Some(state);
                    run.waiting = Some(p);
                    return Err("async suspension".into());
                }
                if self.field(&record, "done").truth() {
                    break;
                }
                let value = self.field(&record, "value");
                let scope = self.scope(env, false);
                self.scopes[scope]
                    .bindings
                    .push((key, value, kind == "const"));
                state.env = Some(scope);
                self.frame_step(3);
            } else if self.frame_pc() == 2 {
                let reply = self
                    .active
                    .as_mut()
                    .unwrap()
                    .resume
                    .take()
                    .ok_or("missing iterator response")?;
                let record = reply.map_err(|reason| {
                    self.thrown = Some(reason);
                    "iteration rejected".to_string()
                })?;
                if self.field(&record, "done").truth() {
                    break;
                }
                let value = self.field(&record, "value");
                let scope = self.scope(env, false);
                self.scopes[scope]
                    .bindings
                    .push((key, value, kind == "const"));
                state.env = Some(scope);
                self.frame_step(3);
            }
            let scope = state.env.ok_or("missing iteration binding")?;
            let saved = self.captures;
            let result = self.eval(body, scope);
            if let Some(run) = &mut self.active {
                if run.waiting.is_some() || run.yielding.is_some() {
                    run.current().iterator = Some(state);
                    return result;
                }
            }
            result?;
            if self.captures == saved && scope + 1 == self.scopes.len() {
                self.scopes.truncate(scope)
            }
            if self.loop_done(loop_id) {
                break;
            }
            self.frame_step(1);
        }
        Ok(Undefined)
    }
    pub(super) fn frame_pc(&self) -> usize {
        self.active
            .as_ref()
            .map_or(0, |run| run.frames[run.depth - 1].pc)
    }
    pub(super) fn frame_step(&mut self, index: usize) {
        if let Some(run) = &mut self.active {
            let frame = run.current();
            frame.pc = index;
            frame.cursor = 0;
            frame.children.clear();
        }
    }
    pub(super) fn frame_scope(&mut self, env: usize) -> usize {
        if let Some(scope) = self.active.as_mut().and_then(|a| a.current().scope) {
            return scope;
        }
        let scope = self.scope(env, false);
        if let Some(run) = &mut self.active {
            run.current().scope = Some(scope)
        }
        scope
    }
    pub(super) fn eval_frame(&mut self, id: Id, env: usize) -> Result<Value> {
        let active = self.active.as_mut().unwrap();
        if active.depth > 0 {
            let frame = active.current();
            if let Some(v) = frame.children.get(frame.cursor) {
                frame.cursor += 1;
                return Ok(v.clone());
            }
        }
        if active.depth == active.frames.len() {
            active.frames.push(Frame::default())
        }
        active.depth += 1;
        active.current().cursor = 0;
        let result = self.run(id, env);
        let run = self.active.as_mut().unwrap();
        run.depth -= 1;
        if run.waiting.is_none() && run.yielding.is_none() {
            run.frames.pop();
            if run.depth > 0 {
                let frame = run.current();
                if let Ok(value) = &result {
                    frame.children.push(value.clone());
                    frame.cursor += 1;
                }
            }
        }
        result
    }
    pub(super) fn await_value(&mut self, id: Id, env: usize) -> Result<Value> {
        let run = self.active.as_mut().ok_or("await outside async function")?;
        if run.await_site == Some(id) {
            run.await_site = None;
            let outcome = run.resume.take().ok_or("missing await outcome")?;
            return outcome.map_err(|reason| {
                self.thrown = Some(reason);
                "await rejected".into()
            });
        }
        let value = self.eval(id, env)?;
        let p = self.assimilate(value)?;
        let run = self.active.as_mut().unwrap();
        run.await_site = Some(id);
        run.waiting = Some(p);
        Err("async suspension".into())
    }
    pub(super) fn resume(&mut self, mut run: AsyncRun, reply: Option<Outcome>) -> Result<()> {
        let target = run.target;
        let env = run.env;
        let body = run.body;
        run.resume = reply;
        let outer = self.active.replace(run);
        let saved_return = self.returning.take();
        let saved_throw = self.thrown.take();
        let result = self.eval(body, env);
        let mut run = std::mem::replace(&mut self.active, outer).unwrap();
        let value = std::mem::replace(&mut self.returning, saved_return);
        let error = std::mem::replace(&mut self.thrown, saved_throw);
        if let Some(chunk) = run.yielding.take() {
            let id = run.generator.ok_or("yield outside generator")?;
            self.tasks.generators.get_mut(&id).unwrap().run = Some(run);
            let record = self.iterator_result(chunk, false);
            self.settle(target, false, record)?;
            return self.advance_generator(id);
        }
        if let Some(source) = run.waiting.take() {
            self.tasks.suspended.insert(target, self.program);
            self.watch(source, Reaction::Resume(Box::new(run)))
        } else if let Some(id) = run.generator {
            let state = self.tasks.generators.get_mut(&id).unwrap();
            state.finished = true;
            match result {
                Ok(_) => {
                    let end = self.iterator_result(value.unwrap_or(Undefined), true);
                    self.settle(target, false, end)?;
                }
                Err(message) => self.settle(target, true, error.unwrap_or(Text(message)))?,
            }
            self.advance_generator(id)
        } else {
            match result {
                Ok(_) => self.settle(target, false, value.unwrap_or(Undefined)),
                Err(e) => self.settle(target, true, error.unwrap_or(Text(e))),
            }
        }
    }
    pub(super) fn module_body(&mut self, env: usize) -> Result<Option<usize>> {
        let target = self.pending();
        self.resume(AsyncRun::new(target, self.program.root, env), None)?;
        self.checkpoint()?;
        match &self.tasks.promises[&target].result {
            Some(Ok(_)) => Ok(None),
            Some(Err(_)) => Err("module evaluation rejected".into()),
            None => Ok(Some(target)),
        }
    }
    pub(super) fn module_ready(&self, id: usize) -> Result<()> {
        match self.tasks.promises[&id].result {
            Some(Ok(_)) => Ok(()),
            Some(Err(_)) => Err("module dependency rejected".into()),
            None => Err("pending asynchronous module dependency".into()),
        }
    }
    pub(super) fn promise_prototype(&mut self) -> Value {
        if let Some(id) = self.tasks.prototype {
            return Object(id);
        }
        let mut data = ObjectData::default();
        for (k, v) in [
            ("then", "Promise.then"),
            ("catch", "Promise.catch"),
            ("finally", "Promise.finally"),
        ] {
            data.fields.insert(k.into(), Builtin(v));
        }
        let Object(id) = self.object(data) else {
            unreachable!()
        };
        self.tasks.prototype = Some(id);
        Object(id)
    }
    pub(super) fn pending(&mut self) -> usize {
        let Object(proto) = self.promise_prototype() else {
            unreachable!()
        };
        let Object(id) = self.object(ObjectData {
            prototype: Some(proto),
            ..Default::default()
        }) else {
            unreachable!()
        };
        self.tasks.promises.insert(id, Promise::default());
        id
    }
    fn enqueue(&mut self, reaction: Reaction, outcome: Outcome) -> Result<()> {
        if self.tasks.jobs.len() >= 4096 {
            return Err("microtask limit".into());
        }
        self.tasks.jobs.push_back((reaction, outcome));
        Ok(())
    }
    fn watch(&mut self, source: usize, reaction: Reaction) -> Result<()> {
        let state = self
            .tasks
            .promises
            .get_mut(&source)
            .ok_or("invalid Promise")?;
        state.handled = true;
        self.tasks.unhandled.remove(&source);
        if let Some(outcome) = state.result.clone() {
            self.enqueue(reaction, outcome)
        } else {
            if state.reactions.len() >= 4096 {
                return Err("reaction limit".into());
            }
            state.reactions.push(reaction);
            Ok(())
        }
    }
    pub(super) fn settle(&mut self, target: usize, failed: bool, value: Value) -> Result<()> {
        if self.tasks.promises[&target].result.is_some() {
            return Ok(());
        }
        if !failed {
            if let Object(other) = value {
                if other == target {
                    let reason = self.error_value("TypeError", "cyclic promise");
                    return self.settle(target, true, reason);
                }
                let then = match self.get_js(Object(other), "then") {
                    Ok(value) => value,
                    Err(message) => {
                        let problem = self.thrown.take().unwrap_or(Text(message));
                        return self.settle(target, true, problem);
                    }
                };
                if self.callable(&then) {
                    return self
                        .enqueue(Reaction::Adopt(target, Object(other), then), Ok(Undefined));
                }
            }
        }
        self.complete(target, failed, value)
    }
    // A missing handler forwards the settled value without reading then again.
    fn complete(&mut self, target: usize, failed: bool, value: Value) -> Result<()> {
        if self.tasks.promises[&target].result.is_some() {
            return Ok(());
        }
        if failed {
            let kind = match value {
                Object(i) => self.objects[i].error.unwrap_or("Error"),
                _ => "Error",
            };
            self.host.report_error("reject", kind, None);
        }
        let outcome = if failed { Err(value) } else { Ok(value) };
        let p = self.tasks.promises.get_mut(&target).unwrap();
        if failed && !p.handled {
            self.tasks.unhandled.insert(target);
        }
        p.result = Some(outcome.clone());
        for r in std::mem::take(&mut p.reactions) {
            self.enqueue(r, outcome.clone())?
        }
        Ok(())
    }
    fn assimilate(&mut self, value: Value) -> Result<usize> {
        if let Object(id) = value {
            if self.tasks.promises.contains_key(&id) {
                return Ok(id);
            }
        }
        let p = self.pending();
        self.settle(p, false, value)?;
        Ok(p)
    }
    pub(super) fn promise_static(key: &str) -> Value {
        match key {
            "resolve" => Builtin("Promise.resolve"),
            "reject" => Builtin("Promise.reject"),
            "all" => Builtin("Promise.all"),
            "allSettled" => Builtin("Promise.allSettled"),
            "any" => Builtin("Promise.any"),
            "race" => Builtin("Promise.race"),
            _ => Undefined,
        }
    }
    pub(super) fn resolver(&mut self, action: Resolver, value: Value) -> Result<Value> {
        if !self.tasks.called.insert(action.pair) {
            return Ok(Undefined);
        }
        self.settle(action.target, action.reject, value)?;
        Ok(Undefined)
    }
    pub(super) fn callable(&self, v: &Value) -> bool {
        matches!(v, Builtin(_))
            || matches!(v,Object(i) if self.objects[*i].closure.is_some()||self.tasks.functions.contains_key(i)||self.bound.contains_key(i))
    }
    fn resolve_pair(&mut self, target: usize, executor: Value, receiver: Value) -> Result<()> {
        if self.objects.len() > 199_990 {
            return Err("resolver object limit".into());
        }
        let pair = self.objects.len();
        let mut callbacks = vec![];
        for reject in [false, true] {
            let id = self.objects.len();
            self.tasks.functions.insert(
                id,
                Resolver {
                    target,
                    reject,
                    pair,
                },
            );
            callbacks.push(self.object(Default::default()));
        }
        if let Err(e) = self.call(executor, callbacks, receiver) {
            let reason = self.thrown.take().unwrap_or(Text(e));
            if let Some(action) = self.tasks.functions.get(&pair).copied() {
                self.resolver(
                    Resolver {
                        reject: true,
                        ..action
                    },
                    reason,
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn construct_promise(&mut self, args: Vec<Value>) -> Result<Value> {
        let executor = args.first().cloned().unwrap_or(Undefined);
        if !self.callable(&executor) {
            return self.raise("TypeError", "executor is not callable");
        }
        let target = self.pending();
        self.resolve_pair(target, executor, Undefined)?;
        Ok(Object(target))
    }
    // Consume iterator results one at a time; a throwing getter must
    // stop iteration before the next property or step is evaluated.
    pub(super) fn iterable_values(
        &mut self,
        source: &Value,
        array: bool,
        map: &Value,
    ) -> Result<Vec<Value>> {
        let mut output = vec![];
        let method = match source {
            Object(_) => self.get_js(source.clone(), &Symbol(0).key()?)?,
            _ => Undefined,
        };
        let mut iterator = None;
        let mut chars = None;
        let limit = match (source, method) {
            (Object(id), Undefined | Builtin("Array.values"))
                if self.objects[*id].length.is_some() =>
            {
                self.objects[*id].length.unwrap() as usize
            }
            (Object(id), Null | Undefined) if array => {
                self.property(*id, "length").number().unwrap_or(0.) as usize
            }
            (Text(s), _) => {
                chars = Some(s.chars());
                s.chars().count()
            }
            (Host(i), _) => self.host.get(*i, "length")?.number()? as usize,
            (Object(_), function) if self.callable(&function) => {
                let iter = self.call(function, vec![], source.clone())?;
                if !matches!(iter, Object(_) | Host(_)) {
                    return self.raise("TypeError", "iterator is not an object");
                }
                let next = self.get_js(iter.clone(), "next")?;
                if !self.callable(&next) {
                    return self.raise("TypeError", "invalid iterator.next");
                }
                iterator = Some((iter, next));
                4097
            }
            _ => return self.raise("TypeError", "expected iterable"),
        };
        if iterator.is_none() && limit > 4096 {
            return Err("iteration limit".into());
        }
        for index in 0..limit {
            let value = if let Some((iter, next)) = &iterator {
                let step = self.call(next.clone(), vec![], iter.clone())?;
                if !matches!(step, Object(_) | Host(_)) {
                    return self.raise("TypeError", "invalid iterator result");
                }
                if self.get_js(step.clone(), "done")?.truth() {
                    break;
                }
                self.get_js(step, "value")?
            } else if let Some(chars) = &mut chars {
                Text(chars.next().unwrap().to_string())
            } else {
                self.read(&match source {
                    Object(id) => Place::Field(*id, index.to_string()),
                    Host(i) => Place::Native(*i, index.to_string()),
                    _ => unreachable!(),
                })?
            };
            if index >= 4096 {
                return Err("iteration limit".into());
            }
            let value = if array && *map != Undefined {
                self.call(map.clone(), vec![value, Number(index as f64)], Undefined)?
            } else {
                value
            };
            output.push(value)
        }
        Ok(output)
    }
    pub(super) fn promise_method(
        &mut self,
        op: &str,
        receiver: Value,
        args: Vec<Value>,
    ) -> Result<Value> {
        let first = args.first().cloned().unwrap_or(Undefined);
        let second = args.get(1).cloned().unwrap_or(Undefined);
        if op == "next" {
            let Object(id) = receiver else {
                return self.raise("TypeError", "invalid generator");
            };
            return self.next_generator(id, first);
        }
        match op {
            "queue" => {
                self.enqueue(Reaction::Microtask(first), Ok(Undefined))?;
                Ok(Undefined)
            }
            "resolve" => Ok(Object(self.assimilate(first)?)),
            "reject" => {
                let id = self.pending();
                self.settle(id, true, first)?;
                Ok(Object(id))
            }
            "then" | "catch" | "finally" => {
                let Object(source) = receiver else {
                    return Err("Promise receiver".into());
                };
                let id = self.pending();
                let reaction = match op {
                    "catch" => Reaction::Chain(id, Undefined, first),
                    "finally" => Reaction::Finally(id, first),
                    _ => Reaction::Chain(id, first, second),
                };
                self.watch(source, reaction)?;
                Ok(Object(id))
            }
            "arrayFrom" | "all" | "allSettled" | "race" | "any" => {
                let resolve = if op == "arrayFrom" {
                    Undefined
                } else {
                    let method =
                        self.native_static("Promise", "resolve", Builtin("Promise.resolve"));
                    match method {
                        Ok(callback) if self.callable(&callback) => callback,
                        Ok(_) => {
                            let cause = self.error_value("TypeError", "resolve is not a function");
                            let fail = self.pending();
                            self.settle(fail, true, cause)?;
                            return Ok(Object(fail));
                        }
                        Err(message) => {
                            let cause = self.thrown.take().unwrap_or(Text(message));
                            let fail = self.pending();
                            self.settle(fail, true, cause)?;
                            return Ok(Object(fail));
                        }
                    }
                };
                let values = match self.iterable_values(&first, op == "arrayFrom", &second) {
                    Ok(items) => items,
                    Err(message) if op != "arrayFrom" && self.thrown.is_some() => {
                        let cause = self.thrown.take().unwrap_or(Text(message));
                        let target = self.pending();
                        self.settle(target, true, cause)?;
                        return Ok(Object(target));
                    }
                    Err(e) => return Err(e),
                };
                if op == "arrayFrom" {
                    return Ok(self.list_value(values));
                }
                let len = values.len();
                let p = self.pending();
                if op != "race" {
                    let mode = match op {
                        "any" => GroupMode::Any,
                        "allSettled" => GroupMode::Settled,
                        _ => GroupMode::All,
                    };
                    if len == 0 {
                        self.finish_group(p, mode, vec![])?
                    } else {
                        self.tasks.groups.insert(
                            p,
                            Group {
                                values: vec![Undefined; len],
                                left: len,
                                mode,
                            },
                        );
                    }
                }
                for (i, v) in values.into_iter().enumerate() {
                    let next = self.call(resolve.clone(), vec![v], Builtin("Promise"));
                    let result = match next {
                        Ok(Object(id))
                            if self.tasks.promises.contains_key(&id)
                                && !self.objects[id].fields.contains_key("then") =>
                        {
                            Ok(id)
                        }
                        Ok(object @ Object(_)) => match self.get_js(object.clone(), "then") {
                            Ok(then) if self.callable(&then) => {
                                let source = self.pending();
                                self.resolve_pair(source, then, object).map(|_| source)
                            }
                            Ok(_) => self.raise("TypeError", "then not callable"),
                            Err(e) => Err(e),
                        },
                        Ok(_) => self.raise("TypeError", "resolve did not return an object"),
                        Err(e) => Err(e),
                    };
                    let source = match result {
                        Ok(src) => src,
                        Err(msg) if self.thrown.is_some() => {
                            let error = self.thrown.take().unwrap_or(Text(msg));
                            self.tasks.groups.remove(&p);
                            self.settle(p, true, error)?;
                            break;
                        }
                        Err(e) => return Err(e),
                    };
                    self.watch(
                        source,
                        if op == "race" {
                            Reaction::Forward(p)
                        } else {
                            Reaction::Collect(p, i)
                        },
                    )?;
                }
                Ok(Object(p))
            }
            _ => Err("unknown Promise method".into()),
        }
    }
    fn finish_group(&mut self, id: usize, mode: GroupMode, values: Vec<Value>) -> Result<()> {
        let list = self.list_value(values);
        if matches!(mode, GroupMode::Any) {
            let error = self.error_value("AggregateError", "All promises were rejected");
            if let Object(i) = error {
                self.objects[i].fields.insert("errors".into(), list);
            }
            self.settle(id, true, error)
        } else {
            self.settle(id, false, list)
        }
    }
    fn collect_result(&mut self, id: usize, index: usize, result: Outcome) -> Result<()> {
        let Some(group) = self.tasks.groups.get(&id) else {
            return Ok(());
        };
        let value = match (group.mode, result) {
            (GroupMode::Settled, outcome) => {
                let (status, key, v) = match outcome {
                    Ok(v) => ("fulfilled", "value", v),
                    Err(v) => ("rejected", "reason", v),
                };
                self.object(ObjectData {
                    fields: IndexMap::from([
                        ("status".into(), Text(status.into())),
                        (key.into(), v),
                    ]),
                    ..Default::default()
                })
            }
            (GroupMode::All, Ok(v)) | (GroupMode::Any, Err(v)) => v,
            (_, outcome) => {
                self.tasks.groups.remove(&id);
                return self.settle(id, outcome.is_err(), outcome.unwrap_or_else(|e| e));
            }
        };
        let group = self.tasks.groups.get_mut(&id).unwrap();
        group.values[index] = value;
        group.left -= 1;
        if group.left == 0 {
            let group = self.tasks.groups.remove(&id).unwrap();
            self.finish_group(id, group.mode, group.values)?;
        }
        Ok(())
    }
    pub(super) fn accept_settlements(&mut self) -> Result<()> {
        while let Some((key, failed, value)) = self.host.settled() {
            if let Some(url) = self.loader.active.remove(&key) {
                self.import_response(url, failed, value)?;
                continue;
            }
            if let Some(target) = self.tasks.external.remove(&key) {
                let reason = match value {
                    Text(msg)
                        if failed
                            && (msg.starts_with("AbortError:")
                                || msg.starts_with("TimeoutError:")) =>
                    {
                        let kind = msg.split_once(':').unwrap().0.to_string();
                        let key = self.object(ObjectData {
                            fields: IndexMap::from([
                                ("name".into(), Text(kind)),
                                ("message".into(), Text(msg)),
                            ]),
                            ..Default::default()
                        });
                        key
                    }
                    Text(msg)
                        if failed
                            && (msg.starts_with("TypeError:")
                                || msg.starts_with("TimeoutError:")) =>
                    {
                        let kind = if msg.starts_with("AbortError:") {
                            "AbortError"
                        } else {
                            "TypeError"
                        };
                        self.object(ObjectData {
                            fields: IndexMap::from([
                                ("name".into(), Text(kind.into())),
                                ("message".into(), Text(msg)),
                            ]),
                            error: Some(kind),
                            ..Default::default()
                        })
                    }
                    v => v,
                };
                self.settle(target, failed, reason)?;
            }
        }
        Ok(())
    }
    pub fn report_rejections(&mut self) {
        for key in std::mem::take(&mut self.tasks.unhandled) {
            let Some(Err(reason)) = self.tasks.promises[&key].result.clone() else {
                continue;
            };
            let mut description = self.tasks.names.remove(&key).unwrap_or_default();
            if let Object(id) = reason {
                if let Some(kind) = self.objects[id].error {
                    description.push_str(&format!(" {kind}"));
                    if let Text(message) = self.property(id, "message") {
                        description.push_str(": ");
                        description.extend(message.chars().take(240));
                    }
                }
            }
            self.host.unhandled(Object(key), reason, &description);
        }
    }
    pub fn checkpoint(&mut self) -> Result<()> {
        self.accept_settlements()?;
        self.pump_modules()?;
        loop {
            let Some((reaction, result)) = self.tasks.jobs.pop_front() else {
                // Resuming top-level await may unblock a module or settle an import.
                self.pump_modules()?;
                if self.tasks.jobs.is_empty() {
                    break;
                }
                continue;
            };
            if self.fuel == 0 {
                return Err("microtask execution limit".into());
            }
            self.fuel -= 1;
            match reaction {
                Reaction::Adopt(target, receiver, then) => {
                    self.resolve_pair(target, then, receiver)?
                }
                Reaction::Resume(task) => {
                    let program = self
                        .tasks
                        .suspended
                        .remove(&task.target)
                        .ok_or("missing async function")?;
                    let outer = std::mem::replace(&mut self.program, program);
                    let status = self.resume(*task, Some(result));
                    self.program = outer;
                    status?;
                }
                Reaction::Microtask(f) => {
                    if let Err(e) = self.call(f, vec![], Undefined) {
                        let error = self.thrown.take();
                        let name = match error {
                            Some(Object(i)) => self.objects[i].error.unwrap_or("Error"),
                            _ => "Error",
                        };
                        if self.host.global("console").is_none() {
                            return Err(e);
                        }
                        self.host.invoke(None, "jobError", &[Text(name.into())])?;
                    }
                }
                Reaction::Forward(target) => {
                    self.settle(target, result.is_err(), result.unwrap_or_else(|e| e))?
                }
                Reaction::Collect(target, index) => self.collect_result(target, index, result)?,
                Reaction::Restore(target, prior) => {
                    let next = result.and(prior);
                    self.settle(target, next.is_err(), next.unwrap_or_else(|e| e))?;
                }
                Reaction::Chain(target, _, _) | Reaction::Finally(target, _) => {
                    let failed = result.is_err();
                    let (handler, cleanup) = match reaction {
                        Reaction::Chain(_, yes, no) => (if failed { no } else { yes }, false),
                        Reaction::Finally(_, f) => (f, true),
                        _ => unreachable!(),
                    };
                    let value = result.clone().unwrap_or_else(|e| e);
                    if !self.callable(&handler) {
                        self.complete(target, failed, value)?;
                        continue;
                    }
                    let args = if cleanup { vec![] } else { vec![value] };
                    match self.call(handler, args, Undefined) {
                        Ok(v) if cleanup => {
                            let p = self.assimilate(v)?;
                            self.watch(p, Reaction::Restore(target, result))?;
                        }
                        Ok(v) => self.settle(target, false, v)?,
                        Err(e) => {
                            self.trace_exception("job callback", &e);
                            let reason = self.thrown.take().unwrap_or(Text(e));
                            self.settle(target, true, reason)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
