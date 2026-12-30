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
    assert!(parse("'use strict'; missing=1").is_err());
    assert!(execute(&parse("let a=1; try{throw 0}finally{a=3}").unwrap()).is_err());
}
