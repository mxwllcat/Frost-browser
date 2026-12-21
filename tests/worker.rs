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

#[test]
fn timer_graphics_and_socket_policy() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = r#"<svg viewBox="0 0 10 10"><circle r="4"/></svg>
 <video><source src="/clip.webm"></video><canvas></canvas><p></p>
 <script>
 const ctx=document.querySelector('canvas').getContext('2d');
 ctx.fillRect(1,2,10,5);ctx.fillText('a & b',0,10);
 clearTimeout(setTimeout(()=>console.log('bad'),1));
 const timer=setInterval((msg)=>{clearInterval(timer);queueMicrotask(()=>document.querySelector('p').textContent=msg)},16,'done');
 const ws=new WebSocket('wss://another.invalid/ws');
 ws.onerror=()=>console.log('origin blocked')
 </script>"#;
    writeln!(
        input,
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert!(first[2]
        .as_array()
        .unwrap()
        .contains(&json!("origin blocked")));
    assert!(first[3].as_u64().unwrap() > 0);
    let row = |tag: &str| {
        first[1]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[1] == tag)
            .unwrap()
    };
    assert!(row("svg")[3].as_str().unwrap().contains("<circle"));
    assert!(row("canvas")[3].as_str().unwrap().contains("a &amp; b"));
    assert_eq!(row("video")[2]["src"], "/clip.webm");
    std::thread::sleep(std::time::Duration::from_millis(32));
    writeln!(input, "{}", json!({"id":0})).unwrap();
    let next: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next[3], 0);
    assert_eq!(next[2], json!([]));
    assert!(next[1].as_array().unwrap().iter().any(|r| r[3] == "done"));
    drop(input);
    assert!(child.wait().unwrap().success());
}
#[test]
fn cookie_scope_and_expiry() {
    let tmp = std::env::temp_dir().join(format!(
        "frost-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&tmp).unwrap();
    let run = |url: &str, session: &str, code: &str| {
        let dir = tmp.join(session);
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
            .arg("--worker")
            .env("FROST_PROFILE", tmp.join("profile"))
            .env("FROST_SESSION", dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let html = format!("<script>{code};console.log(document.cookie)</script>");
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"url":url,"html":html})
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v[2][0].as_str().unwrap().to_string()
    };
    let url = "https://demo.invalid/test/";
    let first = run(
        url,
        "one",
        "document.cookie='temp=1; Path=/';document.cookie='color=blue; Max-Age=600; Path=/test'",
    );
    assert!(first.contains("temp=1") && first.contains("color=blue"));
    assert_eq!(run("https://demo.invalid/", "one", ""), "temp=1");
    assert_eq!(run("https://other.invalid/test/", "one", ""), "");
    assert_eq!(run(url, "two", ""), "color=blue");
    assert_eq!(
        run(
            url,
            "two",
            "document.cookie='color=; Path=/test; Max-Age=0'"
        ),
        ""
    );
    assert_eq!(run(url, "three", ""), "");
    std::fs::remove_dir_all(tmp).unwrap();
}
