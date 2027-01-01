use glacier_js::{execute, parse};

fn js(source: &str) -> String {
    execute(&parse(source).unwrap()).unwrap()
}

#[test]
fn closures_capture_lexical_environments() {
    assert_eq!(js("function make(n){return function(x){n+=x;return n}} let f=make(3); let g=make(11); f(2)+g(1)+f(1)"),"23");
    assert_eq!(
        js("let a=[]; for(let i=0;i<3;i++){a[i]=function(){return i}} a[0]()+a[1]()+a[2]()"),
        "3"
    );
    assert_eq!(js("let x=2; {let x=3; x++} x"), "2");
}

#[test]
fn numeric_and_logical_operations() {
    assert_eq!(js("1 + 2 * 3 ** 2 + 'a' + (0/0)"), "19aNaN");
    assert_eq!(js("1 / -0"), "-Infinity");
    assert_eq!(js("false && missing || typeof missing"), "undefined");
    assert_eq!(js("new Number(4) + true"), "5");
    assert_eq!(js("let x=0; (x++ ? bad : ++x) + x"), "4");
    assert_eq!(js("-1 >>> 1"), "2147483647");
}

#[test]
fn references_and_functions() {
    assert_eq!(
        js("let x=f(5); function f(n){return n<2 ? 1 : n*f(n-1)} x"),
        "120"
    );
    assert_eq!(
        js("function C(x){this.x=x} let o=new C(8); o.inc=function(){return ++this.x}; o.inc()"),
        "9"
    );
    assert_eq!(
        js("let a=[2,4,6]; let i=0; a[i++] += 2; a[0]+i+a.length"),
        "8"
    );
    assert_eq!(js("let a={}; a.self=a; a.self===a"), "true");
}

#[test]
fn comments_strings_and_line_terminators() {
    assert_eq!(js("let a=1 // hi\n++a\na"), "2");
    assert_eq!(js("function f(){ return /*\n*/ 1; } f()"), "undefined");
    assert_eq!(js(r#"'\u0061\x62' + '😸'.length"#), "ab2");
    assert!(parse("throw\n1").is_err());
    assert!(parse("var x=1 var y=2").is_err());
}

#[test]
fn error_paths() {
    for s in [
        "const a=1; a=2",
        "missing",
        "throw 'bad'",
        "let x=1; let x=2",
        "function f(){return f()} f()",
    ] {
        assert!(execute(&parse(s).unwrap()).is_err(), "{s}");
    }
    assert!(parse("1 + ;").is_err());
    assert!(parse("/*").is_err());
    assert!(parse(&"(".repeat(5000)).is_err());
}

#[test]
fn lexical_this_and_arrow_bodies() {
    assert_eq!(
        js("let o={a:5,get:function(){return (v)=>this.a+v}};let f=o.get(); f(3)"),
        "8"
    );
    assert_eq!(js("((a,b)=>{return a*b})(4,3)"), "12");
    assert_eq!(js("let f=x=>y=>x+y; f(1)(3)"), "4");
    assert!(execute(&parse("const f=()=>0; new f()").unwrap()).is_err());
}

#[test]
fn prototype_and_exception_flow() {
    assert_eq!(js("function A(a){this.n=a} A.prototype.f=function(){return this.n}; let obj=new A(3); obj instanceof A && obj.f()"),"3");
    assert_eq!(
        js("function f(){try{throw 7}catch(x){return x*2}finally{return 1}} f()"),
        "1"
    );
    assert_eq!(
        js("function f(){try{throw 4}finally{let a=1}} let y=0;try{f()}catch(x){y=x} y"),
        "4"
    );
    assert_eq!(
        js("let error; try{missing+2}catch(e){error=e} error instanceof ReferenceError"),
        "true"
    );
    assert_eq!(js("let a={valueOf:function(){return 2}}; a+3"), "5");
    assert_eq!(
        js("function f(){ return 2; } f.toString()"),
        "function f(){ return 2; }"
    );
    assert!(execute(&parse("try{function f(){f()} f()}catch(e){0}").unwrap()).is_err());
}

#[test]
fn classic_script_bindings() {
    assert_eq!(js("function set(){y=8} set(); y"), "8");
    assert!(execute(&parse("x=x").unwrap()).is_err());
    assert!(execute(&parse("'use strict'; missing=1").unwrap()).is_err());
    assert!(execute(&parse("let a=1; try{throw 0}finally{a=3}").unwrap()).is_err());
}

#[test]
fn arithmetic_loops_check_types_before_writing() {
    assert_eq!(js("let a=3,b=1;for(let i=0;i<5;i++){a=a*2; b+=a} b"), "187");
    assert_eq!(js("let s='';for(let i=0;i<4;i++){s+=i} s"), "0123");
    assert_eq!(js("let a=1;let i=3;while(i>0){a*=i;i--} a"), "6");
    assert_eq!(
        js("let x=2; function f(){return 2} for(let k=1;k<=2;k++){x+=1;x+=f()}x"),
        "8"
    );
    assert!(execute(&parse("const x=1;for(let y=0;y<2;y++){x=4}").unwrap()).is_err());
}

#[test]
fn json_and_array_iteration() {
    assert_eq!(
        js("JSON.parse('{\"a\":[1,2,3]}').a.map(x=>2*x).join(':')"),
        "2:4:6"
    );
    assert_eq!(
        js("JSON.stringify({b:2,a:1,c:undefined,items:[null,undefined]})"),
        r#"{"b":2,"a":1,"items":[null,null]}"#
    );
    assert!(execute(&parse("const x={};x.x=x;JSON.stringify(x)").unwrap()).is_err());
    assert_eq!(js("' Hello '.trim().toUpperCase()"), "HELLO");
}

#[test]
fn imports_are_live_and_immutable() {
    use glacier_js::{parse_module, Vm};
    let classic = parse("let total=0;").unwrap();
    let a = parse_module("export let n=1;export function inc(){n+=2}", 1024).unwrap();
    let b = parse_module(
        "import {inc,n as value} from './a';inc(); total=value;",
        1024,
    )
    .unwrap();
    let c = parse_module("import {n} from './a';n=9", 1024).unwrap();
    let mut vm = Vm::new(&classic, ());
    vm.script(&classic).unwrap();
    let exports = vm.module(&a, "https://demo.invalid/a", &[]).unwrap();
    vm.module(&b, "https://demo.invalid/b", std::slice::from_ref(&exports))
        .unwrap();
    assert!(vm.module(&c, "https://demo.invalid/c", &[exports]).is_err());
    let read = parse("total").unwrap();
    assert_eq!(vm.script(&read).unwrap().number().unwrap(), 3.);
}

#[test]
fn utf16_direct_eval_and_dynamic_closures() {
    assert_eq!(
        js(r#"'\uD800' < '\uDC00' && '\u{10000}' < '\uFFFF'"#),
        "true"
    );
    assert_eq!(js(r#"'\uD800' + '\uDC00' === '\u{10000}'"#), "true");
    assert_eq!(
        js(r#"function f(x){return eval("()=>x+1")} const g=f(41); g()"#),
        "42"
    );
    assert_eq!(
        js(r#"let n=4; function f(n){return new Function('a','return a+n')(1)} f(70)"#),
        "5"
    );
    assert_eq!(
        js(r#"const d=new Date(-1); d.toISOString()"#),
        "1969-12-31T23:59:59.999Z"
    );
    assert_eq!(
        js("new Date(951782400000).toISOString()"),
        "2000-02-29T00:00:00.000Z"
    );
    assert_eq!(js("let d=new Date(3);d.setTime(1); d.getTime()"), "1");
}

#[test]
fn async_order_and_continuations() {
    let source = r#"
    let trace='';
    let release;
    const pending=new Promise(resolve=>{release=resolve});
    async function read(){
        trace+='start';
        let n=1;
        const v=n++ + await pending;
        trace+=v;
        return n;
    }
    const result=read();
    result.then(v=>{trace+=v});
    queueMicrotask(()=>{trace+='Q'});
    trace+='sync';
    release(6);
    release(100);
    "#;
    let code = glacier_js::parse(source).unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(
        vm.script(&glacier_js::parse("trace").unwrap())
            .unwrap()
            .text()
            .unwrap(),
        "startsyncQ72"
    );
}

#[test]
fn rejection_identity_all_order_and_finally() {
    let check = glacier_js::parse("trace").unwrap();
    let code = glacier_js::parse(
        r#"
    let trace='';
    let reason={code:42};
    async function run(){
        try {await Promise.reject(reason)}
        catch(e){trace+=String(e===reason)}
        finally{trace+='f'}
        return (await Promise.all([Promise.resolve(2),3])).join(',');
    }
    run().finally(()=>{trace+='!'}).then(v=>{trace+=v});
    "#,
    )
    .unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&check).unwrap().text().unwrap(), "truef!2,3");
}

#[test]
fn iterators_and_finally_resume_without_repeating_side_effects() {
    let check = glacier_js::parse("trace").unwrap();
    let code = glacier_js::parse(
        r#"
    let trace='';
    async function read(){
        let n=1;
        for(const x of [3,4])n+=await Promise.resolve(x);
        try{return n}finally{trace+='f';await 0}
    }
    async function fail(){
        try{throw 9}finally{trace+='g';await 0}
    }
    read().then(v=>{trace+=v;return fail()}).catch(e=>{trace+=e});
    "#,
    )
    .unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&check).unwrap().text().unwrap(), "f8g9");
}

#[test]
fn any_preserves_input_order_and_resolves_on_the_first_success() {
    let code = glacier_js::parse(
        r#"
    let trace='';
    async function check(){
        trace+=await Promise.any([Promise.reject(2),7]);
        let fail;
        const late=new Promise((_,reject)=>{fail=reject});
        const group=Promise.any([late,Promise.reject(4)]);
        fail(3);
        try{await group}catch(e){trace+=e.name+e.errors.join('')}
        try{await Promise.any([])}catch(e){trace+=e.errors.length}
    }
    check();
    "#,
    )
    .unwrap();
    let check = glacier_js::parse("trace").unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(
        vm.script(&check).unwrap().text().unwrap(),
        "7AggregateError340"
    );
}

#[test]
fn template_literals_in_async_expressions() {
    assert_eq!(
        js(r#"let n=2; `raw\n${n+1} ${`nested ${n}`} \${n} \``"#),
        "raw\n3 nested 2 ${n} `"
    );
    assert!(parse("`missing end").is_err());
    let check = parse("text").unwrap();
    let code = parse(
        "let text='';let i=0; (async()=>{text=`v${i++}:${await Promise.resolve(7)}:${i}`})();",
    )
    .unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&check).unwrap().text().unwrap(), "v0:7:1");
}

#[test]
fn promises_consume_iterators_in_order_and_reject_abrupt_steps() {
    let code = parse(
        r#"
    let mark='', secret={};
    const values={
        [Symbol.iterator](){
            let i=0;
            return {next(){i++;return {value:Promise.resolve(i),done:i>2}}}
        }
    };
    (async()=>{
        mark+=(await Promise.all(values)).join('/');
        const bad={[Symbol.iterator](){return {next(){throw secret}}}};
        try{await Promise.race(bad)}catch(e){mark+=':'+String(e===secret)}
        try{await Promise.any({[Symbol.iterator]:null})}catch(e){mark+=':'+e.name}
    })();
    "#,
    )
    .unwrap();
    let query = parse("mark").unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(
        vm.script(&query).unwrap().text().unwrap(),
        "1/2:true:TypeError"
    );
}

#[test]
fn modules_default_namespace_and_live_aliases() {
    let source = glacier_js::parse_module(
        "export let n=2;export function inc(){n++} export default ()=>n",
        500,
    )
    .unwrap();
    let main = glacier_js::parse_module(
        "import read,* as ns from './dep.js'; ns.inc(); export const result=read()+ns.n;",
        500,
    )
    .unwrap();
    let check = glacier_js::parse_module(
        "import {result}from './main.js';if(result!==6)throw 'wrong binding'",
        500,
    )
    .unwrap();
    let mut vm = glacier_js::Vm::new(&source, ());
    let a = vm
        .module(&source, "https://demo.invalid/dep.js", &[])
        .unwrap();
    let b = vm
        .module(&main, "https://demo.invalid/main.js", &[a])
        .unwrap();
    vm.module(&check, "https://demo.invalid/check.js", &[b])
        .unwrap();
}

#[test]
fn control_flow_in_bundles() {
    assert_eq!(
        js("let n=0;exit:if(true){for(let i=0;i<5;i++){if(i===2)break exit;n+=i}}n"),
        "1"
    );
    assert_eq!(js("let x=''; for(let i=0;i<4;i++){switch(i){case 0:continue;case 1:x+='a';case 2:x+='b';break;default:x+='c'}}x"),"abbc");
    assert_eq!(js("let k=0,v;let a=null;v=a?.[k++].x??(k+=2,k*3);v+k"), "8");
    assert_eq!(
        js("function f({x:y=8,...rest},z=3){return y+z+rest.q} f({q:2})"),
        "13"
    );
    assert_eq!(
        js("let a={set x(v){this.y=v*2},get x(){return this.y}};a.x=9;a.x"),
        "18"
    );
    assert_eq!(js("let n=1; do {n+=1}while(n<3); n"), "3");
    assert_eq!(js("let n=4n; (n+2n)**3n"), "216");
    assert_eq!(js(r#"let p=/[a/b]+/gi; p.test('B/a') && p.lastIndex"#), "3");
    assert_eq!(js("class A{value=1;add(x){this.value+=x}}class B extends A{bump(){super.add(3)}}let x=new B();x.bump();x.value"),"4");
}

#[test]
fn keyed_collections_keep_identity_and_order() {
    assert_eq!(
        js(r#"
        const key={},weak=new WeakSet([key]), memo=new WeakMap();
        const table=new Map([[key,4],[NaN,7]]);
        memo.set(key,table);
        let trace='';
        table.forEach((v,k)=>{trace+=v;if(k===key)table.set('end',8)});
        const seen=new Set([1,1,3]);
        trace+='/'+Array.from(seen).join(',')+'/'+memo.get(key).get(NaN);
        weak.delete(key);
        trace+'/'+weak.has(key)+'/'+table.size;
    "#),
        "478/1,3/7/false/3"
    );
}
#[test]
fn regex_matches_and_property_copy() {
    assert_eq!(
        js(
            r#"const a={};Object.assign(a,{val:'a2b3'});a.val.match(new RegExp('[0-9]','g')).join('-')+'/'+Object.prototype.hasOwnProperty.call(a,'val')"#
        ),
        "2-3/true"
    );
}
#[test]
fn bundles_keep_temporary_and_retained_syntax_separate() {
    let body = "x+=1;".repeat(18000);
    let code = format!("function make(x){{{body}return ()=>x}} make(2)()");
    let first = glacier_js::parse_limited(&code, 100_000).unwrap();
    assert!(first.node_count() < 50);
    assert!(first.peak_nodes > 48_000);
    let second = glacier_js::parse_limited(&code, first.peak_nodes + 1).unwrap();
    assert_eq!(execute(&second).unwrap(), "18002");
}

#[test]
fn cyclic_modules_share_hoisted_functions_and_live_bindings() {
    use glacier_js::{parse_module, Vm};
    let root = parse("let total=0").unwrap();
    let a=parse_module("import {read} from './b';export let n=7; export function value(){return n} total=read(); n++;total+=read()",500).unwrap();
    let b = parse_module(
        "import {value} from './a';export function read(){return value()}",
        500,
    )
    .unwrap();
    let mut vm = Vm::new(&root, ());
    vm.script(&root).unwrap();
    let record = vm.instantiate_module(&a, "https://demo.invalid/a").unwrap();
    let dep = vm
        .module(&b, "https://demo.invalid/b", &[record.exports()])
        .unwrap();
    vm.evaluate_module(record, &a, "https://demo.invalid/a", &[dep])
        .unwrap();
    assert_eq!(
        vm.script(&parse("total").unwrap())
            .unwrap()
            .number()
            .unwrap(),
        15.
    );
}
#[test]
fn async_first_statement_preserves_hoisted_functions() {
    let code=parse("let read=0;async function run(){const x=await Promise.resolve(6);function f(){return x}read=f()}run()").unwrap();
    let query = parse("read").unwrap();
    let mut vm = glacier_js::Vm::new(&code, ());
    vm.script(&code).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&query).unwrap().number().unwrap(), 6.);
}

#[test]
fn deferred_module_functions_retain_import_meta() {
    let source = format!(
        "export function read(){{{}return import.meta.url}}",
        "let x=2;".to_string() + &"x++;".repeat(9300)
    );
    let module = glacier_js::parse_module(&source, 60_000).unwrap();
    let main = glacier_js::parse_module("import {read} from './mod';answer=read()", 100).unwrap();
    let init = parse("let answer").unwrap();
    let check = parse("answer").unwrap();
    let dynamic = glacier_js::CodeStore::default();
    let mut vm = glacier_js::Vm::new(&init, ());
    vm.dynamic = Some(&dynamic);
    vm.script(&init).unwrap();
    let bindings = vm.module(&module, "https://demo.invalid/mod", &[]).unwrap();
    vm.module(&main, "https://demo.invalid/main", &[bindings])
        .unwrap();
    assert_eq!(
        vm.script(&check).unwrap().text().unwrap(),
        "https://demo.invalid/mod"
    )
}

#[test]
fn array_insert_delete_and_same_value_zero() {
    assert_eq!(js("let a=[3,4]; a.unshift(1,2); let n=a.shift(); [n,a.indexOf(3),a.slice(-2).join(','),[NaN].includes(NaN)].join('/')"),"1/1/3,4/true")
}

#[test]
fn hoisting_does_not_depend_on_the_taken_branch() {
    assert_eq!(
        js("function f(){let value=name; if(false){var name=42}return value}String(f())"),
        "undefined"
    );
}

#[test]
fn utf16_positions_and_array_accumulators() {
    assert_eq!(js("let s=String.fromCodePoint(128512);[s.length,s.charCodeAt(0),s.codePointAt(0),[1,2,3].reduce((a,b)=>a+b),[1,2,3].reduceRight((a,b)=>a-b,8)].join('/')"),"2/55357/128512/6/2")
}

#[test]
fn sort_is_stable_and_own_keys_distinguish_symbols() {
    assert_eq!(js("const k=Symbol.for('a');let obj={a:1,b:2,[k]:4};[Symbol.keyFor(k),Object.entries(obj).length,Object.getOwnPropertyNames(obj).join('-'),Object.getOwnPropertySymbols(obj)[0]===k,[3,1,2].sort((a,b)=>a-b).join('')].join('/')"),"a/2/a-b/true/123")
}

#[test]
fn uri_escapes_reserve_delimiters_and_reject_malformed_utf8() {
    assert_eq!(js("let bad=false;try{decodeURI('%80')}catch(e){bad=e instanceof URIError};[encodeURIComponent('a/b Я'),decodeURI('%3f%20%2F'),bad].join('/')"),"a%2Fb%20%D0%AF/%3f %2F/true")
}
#[test]
fn promise_combinators_observe_overrides_and_throwing_accessors() {
    let source = parse(
        r#"
        let trace='', before=Promise.resolve;
        Promise.resolve=function(v){trace+=v;return before.call(this,v)};
        Promise.all([1,2]).then(v=>trace+=v.join(''));
        Object.defineProperty(Promise,'resolve',{get(){throw 42}});
        Promise.race([]).catch(v=>trace+='!'+v);
    "#,
    )
    .unwrap();
    let query = parse("trace").unwrap();
    let mut vm = glacier_js::Vm::new(&source, ());
    vm.script(&source).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&query).unwrap().text().unwrap(), "12!4212");
}

#[test]
fn keyed_collection_weak_keys_and_value_identity() {
    assert_eq!(js("let set=new WeakSet();let outcome;try{set.add('x')}catch(e){outcome=e instanceof TypeError}outcome && !set.has('x')"),"true")
}

#[test]
fn await_and_then_do_not_reassimilate_the_fulfilled_object() {
    let source = parse(
        r#"
    let count=0,value={get then(){count++;return undefined}};
    Promise.resolve(value).then().then(()=>{count+=10});
    "#,
    )
    .unwrap();
    let result = parse("count").unwrap();
    let mut vm = glacier_js::Vm::new(&source, ());
    vm.script(&source).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&result).unwrap(), glacier_js::Value::Number(11.))
}

#[test]
fn arrays_inherit_late_accessors_and_promise_combinators_observe_them() {
    let source = parse(
        r#"
        const marker={}; let result=false;
        Object.defineProperty(Array.prototype,'then',{get(){throw marker},configurable:true});
        const p=Promise.all([]);
        delete Array.prototype.then;
        p.catch(e=>result=e===marker);
    "#,
    )
    .unwrap();
    let check = parse("result").unwrap();
    let mut vm = glacier_js::Vm::new(&source, ());
    vm.script(&source).unwrap();
    vm.checkpoint().unwrap();
    assert_eq!(vm.script(&check).unwrap(), glacier_js::Value::Bool(true))
}

#[test]
fn escaped_member_names_work_at_every_position() {
    assert_eq!(js(r#"let o={a\u{62}c:4};o.\u0061\u0062c+=2;o.abc"#), "6");
    assert!(parse(r#"x.\u0030bad"#).is_err());
}

#[test]
fn arrays_resize_by_truncating_elements_and_preserve_holes() {
    assert_eq!(js("let a=[3,2,1];a.length=1;a.length=4;[a.length,a[0],1 in a,a.includes(undefined)].join('-')"),"4-3-false-true")
}
