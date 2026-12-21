use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn interactive_page() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = r#"<style>section > .result {color:green} @media print {p {display:none}}</style>
 <form><input name="user"><button>Update</button></form><section></section>
 <script>
 const f=document.querySelector('form');
 f.addEventListener('submit',async e=>{
 e.preventDefault();
 const name=await Promise.resolve(f.user.value.toUpperCase());
 document.querySelector('section').innerHTML='<p class="result">'+name+'</p>';
 console.log('ok');
 });
 fetch('https://different.invalid/test').catch(()=>console.log('blocked'));
 </script>"#;
    writeln!(
        input,
        "{}",
        json!({"url":"https://test.invalid/","html":html})
    )
    .unwrap();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert!(first[2].as_array().unwrap().contains(&json!("blocked")));
    let id = |tag: &str| {
        first[1]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[1] == tag)
            .unwrap()[2]["data-frost"]
            .as_str()
            .unwrap()
    };
    writeln!(
        input,
        "{}",
        json!({"id":id("button"),"fields":{(id("input")):"frost"}})
    )
    .unwrap();
    let next: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next[2], json!(["ok"]));
    assert!(next[1].as_array().unwrap().iter().any(|r| r[3] == "FROST"));
    assert!(next[1]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[1] == "p" && r[2]["style"] == "color:green;"));
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn wiki_preferences_and_dark_theme() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let html = r#"<style>body{color:var(--text)} :root{--text:black}
    @media (prefers-color-scheme: dark){:root{--text:white}}</style>
    <script>const cookie=document.cookie.match(/clientpreferences/);
    if(!cookie && matchMedia('(prefers-color-scheme: dark)').matches)console.log('dark');
    document.cookie='x=1; Path=/';console.log(document.cookie)</script>
    <script>throw new Error('test-source')</script>"#;
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"url":"https://test.invalid/","dark":true,"html":html})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let v: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v[2][0], "dark");
    assert_eq!(v[2][1], "x=1");
    assert!(v[2][2].as_str().unwrap().contains("inline-2.js"));
    assert!(v[1][0][2]["style"]
        .as_str()
        .unwrap()
        .contains("color:white"));
}
