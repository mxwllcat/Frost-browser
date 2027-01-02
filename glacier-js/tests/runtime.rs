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

#[test]
fn regexp_exec_converts_object_and_array_input() {
    assert_eq!(js("let calls=0;let v={toString(){calls++;return 'x=12'}};[/[0-9]+/.exec(v)[0],/2,3/.test([2,3]),calls].join('/')"),"12/true/1")
}

#[test]
fn plain_objects_use_a_shared_prototype_and_can_opt_out() {
    assert_eq!(js("let a={},p=Object.getPrototypeOf(a);Object.getPrototypeOf(p)===null&&p===Object.prototype&&Object.getPrototypeOf(Object.create(null))===null"),"true")
}

#[test]
fn string_replace_substitutions_callbacks_and_offsets() {
    assert_eq!(
        js(r#"'xx yy'.replace(/(x+) (y+)/,'$2:$$:$1:$&')"#),
        "yy:$:xx:xx yy"
    );
    assert_eq!(
        js(r#"'😀12a34'.replace(/(\d+)/g,(m,c,idx)=>idx+'#'+c)"#),
        "😀2#12a5#34"
    );
    assert_eq!(js(r#"'foo'.replaceAll('','/')"#), "/f/o/o/");
    assert_eq!(
        js(r#"'red=5'.replace(/(?<key>[a-z]+)=(\d+)/,'$<key>:$2')"#),
        "red:5"
    );
}

#[test]
fn symbols_are_valid_in_operands() {
    assert_eq!(js("let id=Symbol('key');let rec={[id]:3};id in rec&&!(Symbol('key') in rec) && Object.prototype.propertyIsEnumerable.call(rec,id)"),"true")
}

#[test]
fn prototype_methods_can_be_applied_to_an_array() {
    assert_eq!(js("let a=[3];let p=Array.prototype.unshift;p.apply(a,[1,2]);Object.hasOwn(a,'2')&&a.join('-')"),"1-2-3")
}

#[test]
fn own_descriptors_copy_getters_without_invoking_them() {
    assert_eq!(js("let n=0;let a={get x(){return ++n},y:1};let b=Object.defineProperties({},Object.getOwnPropertyDescriptors(a));[n,b.x,n,b.y].join('/')"),"0/1/1/1")
}
#[test]
fn splice_moves_overlapping_tails_and_preserves_holes() {
    assert_eq!(js("let a=[0,1,,3];let b=a.splice(-3,1,7,9);[b.length,3 in a,a.some(x=>x===7),a.join('+'),a.splice(2).length,a.length].join('/')"),"1/false/true/0+7+9++3/3/2")
}

#[test]
fn from_entries_overwrites_keys_and_preserves_symbol_identity() {
    assert_eq!(js("let k=Symbol();let o=Object.fromEntries([[k,4],['x',1],['x',2],['__proto__',8]]);[o[k],o.x,o.__proto__].join('/')"),"4/2/8")
}

#[test]
fn array_holes_survive_slice_and_map() {
    assert_eq!(js("let n=0;let a=[,undefined,,].slice().map(x=>++n);[a.length,n,0 in a,1 in a,2 in a].join('/')"),"3/1/false/true/false")
}

#[test]
fn spread_uses_iterators_for_arrays_collections_and_arguments() {
    assert_eq!(js("let a=[3,4];let i=a.values();i.next();a.push(7);let b=[,...new Set([2,2,3]),...i];[0 in b,b.join('-'),Math.max(...new Set([3,5])),Object.fromEntries(a.entries())[1]].join('/')"),"false/-2-3-4-7/5/4")
}

#[test]
fn aggregate_errors_preserve_cause_and_prototype() {
    assert_eq!(js("let e=new AggregateError(new Set(['x','y']),'msg',{cause:5});[e instanceof Error,e instanceof AggregateError,Object.getPrototypeOf(e)===AggregateError.prototype,e.errors.join('-'),e.message,e.cause].join('/')"),"true/true/true/x-y/msg/5")
}

#[test]
fn date_parse_accounts_for_offset_leap_day_and_fraction() {
    assert_eq!(js("let parse=Date.parse; [parse('1970-01-01T01:00+01:00'),parse('1969-12-31T23:59:59.999Z'),new Date('2000-02-29T24:00:00Z').toISOString(),parse('2026-01-01T24:01Z'),parse('2026-13'),parse('2025-01-01T10:10:01.2Z')%1000].join('/')"),"0/-1/2000-03-01T00:00:00.000Z/NaN/NaN/200")
}

#[test]
fn prototype_membership_follows_explicit_and_intrinsic_links() {
    assert_eq!(js("let a={},b=Object.create(a);let p=Object.prototype;[p.hasOwnProperty('isPrototypeOf'),p.isPrototypeOf(b),a.isPrototypeOf(b),p.isPrototypeOf(Object.create(null)),p.isPrototypeOf(p)].join('/')"),"true/true/true/false/false")
}

#[test]
fn iterator_accessors_override_intrinsic_array_iteration() {
    assert_eq!(js("let a=[8];Object.defineProperty(a,Symbol.iterator,{get(){throw 42}});let reason=0;try{Object.fromEntries(a)}catch(e){reason=e};reason"),"42")
}

#[test]
fn language_sensitive_sorting_and_detached_collator() {
    assert_eq!(js("let c=new Intl.Collator('sv',{numeric:true});let cmp=c.compare;[cmp('ä','z')>0,cmp('2','10')<0,c.resolvedOptions().numeric,c instanceof Intl.Collator,typeof cmp,Intl.Collator('de',{sensitivity:'base'}).compare('a','ä'),Intl.getCanonicalLocales(['en-us','en-US','de']).join('+')].join('/')"),"true/true/true/true/function/0/en-US+de")
}

#[test]
fn prefix_number_parsers_accept_partial_inputs_and_radices() {
    assert_eq!(js("let read=Number.parseInt;[read('  -0X1a!'),read('013'),parseInt({toString(){return '101z'}},2),parseInt('1',37),parseFloat('-.5e+02px'),parseFloat('3e-'),Number.parseFloat('0x1'),1/parseInt('-0')].join('/')"),"-26/13/5/NaN/-50/3/0/-Infinity")
}

#[test]
fn string_search_uses_utf16_and_preserves_regex_position() {
    assert_eq!(js("let pat=/x/g;pat.lastIndex=7;['😀x'.search(pat),pat.lastIndex,'ax'.search(/x/y),'demo'.search(),'abcd'.search('cd')].join('/')"),"2/7/-1/0/2")
}

#[test]
fn decimal_grouping_respects_locale_digits_and_rounding() {
    assert_eq!(js("let n=12345.555;let o={maximumFractionDigits:2};[n.toLocaleString('de-DE',o),n.toLocaleString('en-US',o),(1).toLocaleString('en',{minimumFractionDigits:2}),({toString(){return 'ok'}}).toLocaleString()].join('/')"),"12.345,56/12,345.56/1.00/ok")
}

#[test]
fn percent_formatting_scales_before_rounding() {
    assert_eq!(js("let n=.125;[n.toLocaleString('en-US',{style:'percent'}),n.toLocaleString('ru-RU',{style:'percent',minimumFractionDigits:1})].join('/')"),"13%/12,5\u{a0}%")
}

#[test]
fn arguments_are_retained_by_lexical_arrows() {
    assert_eq!(js("function outer(x){return ()=>arguments[0]}function f(y){return y*2}let get=outer(7);f(1)+get()"),"9")
}

#[test]
fn function_prototype_is_stable_and_can_be_reassigned_before_first_use() {
    assert_eq!(js("function F(){}function G(){}let proto={id:9};G.prototype=proto;let f=new F();[F.hasOwnProperty('prototype'),'prototype' in F,delete F.prototype,f.constructor===F,f instanceof F,F.prototype===Object.getPrototypeOf(f),new G().id,Object.keys(F).length].join('/')"),"true/true/false/true/true/true/9/0")
}

#[test]
fn string_search_positions_are_code_units_and_allow_overlap() {
    assert_eq!(js("['😀aaa'.lastIndexOf('aa',2),'😀aaa'.lastIndexOf('aa',NaN),'aaa'.includes('aa',2),'abc'.endsWith('b',2),'abc'.startsWith('bc',1),'abc'.lastIndexOf('',-4)].join('/')"),"2/3/false/true/true/0")
}
#[test]
fn collections_require_construction_even_through_apply() {
    assert_eq!(
        js("let caught=false;try{Map.apply(null,[])}catch(e){caught=e instanceof TypeError}caught"),
        "true"
    )
}
