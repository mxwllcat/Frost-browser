use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

// The interactive worker returns a snapshot while fetch is in flight.
// Drive scheduled ticks as the UI does, preserving logs across snapshots.
fn network_log(input: &mut impl Write, lines: &mut std::io::Lines<impl BufRead>) -> Vec<Value> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut log = vec![];
    loop {
        let page: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        log.extend_from_slice(page[2].as_array().unwrap());
        let delay = page[3].as_u64().unwrap();
        if delay == 0 {
            return log;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "request did not finish: {log:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(delay.min(20)));
        writeln!(input, "{}", json!({"id":0})).unwrap();
    }
}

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
 const timer=setInterval((msg)=>{clearInterval(timer);queueMicrotask(()=>{clearTimeout(cancelled);document.querySelector('p').textContent=msg})},16,'done');
 const cancelled=setTimeout(()=>console.log('ran before microtask checkpoint'),16);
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

#[test]
fn large_late_script_runs_and_posts_a_task() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = format!(
        r#"<p>old</p>{}<script>/*{}*/
    const ch=new MessageChannel(),p=document.querySelector('p');
    let calls=0;
    p.addEventListener('ping',()=>calls++,{{once:true}});
    p.dispatchEvent(new Event('ping'));p.dispatchEvent(new Event('ping'));
    ch.port1.onmessage=e=>p.insertBefore(document.createTextNode(e.data),p.firstChild);
    ch.port2.postMessage(self.location.hostname+':'+calls);
    </script><script src="https://other.invalid/b.js"></script>"#,
        "<script>void 0</script>".repeat(129),
        "x".repeat(1_200_000)
    );
    writeln!(
        input,
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let logs = first[2].to_string();
    assert!(logs.contains("130 из 131"), "{logs}");
    assert!(logs.contains("/b.js") && logs.contains("Запрос запрещён"));
    assert!(logs.contains("https://demo.invalid") && logs.contains("https://other.invalid"));
    std::thread::sleep(std::time::Duration::from_millis(32));
    writeln!(input, "{}", json!({"id":0})).unwrap();
    let next: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next[1][2][3], "demo.invalid:1");
    assert_eq!(next[1][3][3], "old");
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn observed_changes_refresh_styles_without_reloading() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = r#"<style id="theme">p{color:red}</style><p>Active</p>
    <script>
    const p=document.querySelector('p');
    const observer=new MutationObserver((batch,obs)=>{
      console.log(batch.map(r=>r.type).join(','));
      obs.disconnect();
      document.getElementById('theme').textContent='p{color:blue}';
    });
    observer.observe(document.body,{attributes:true,childList:true,characterData:true,subtree:true});
    setTimeout(()=>{p.className='new';p.firstChild.data='changed';p.append('!')},20);
    </script>"#;
    writeln!(
        input,
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(first[1][1][2]["style"], "color:red;");
    std::thread::sleep(std::time::Duration::from_millis(40));
    writeln!(input, "{}", json!({"id":0})).unwrap();
    let changed: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(changed[2], json!(["attributes,characterData,childList"]));
    assert_eq!(changed[1][1][2]["style"], "color:blue;");
    drop(input);
    assert!(child.wait().unwrap().success());
}

fn run_document(cmd: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{cmd}").unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    serde_json::from_slice(&result.stdout).unwrap()
}
#[test]
#[ignore = "requires DNS for example.org and a local CONNECT listener"]
fn https_proxy_receives_a_numeric_public_target_and_cannot_serve_plaintext() {
    // The test proxy never connects to an upstream server. Only DNS is real.
    use std::net::TcpListener;
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    proxy.set_nonblocking(true).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .env("https_proxy", format!("http://{address}"))
        .env("no_proxy", "")
        .env_remove("NO_PROXY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let html = r#"<script>
    fetch('https://example.org/media').then(()=>console.log('unexpected'),()=>console.log('blocked'));
    </script>"#;
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    writeln!(
        input,
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let start = std::time::Instant::now();
    let mut socket = loop {
        if let Ok((stream, _)) = proxy.accept() {
            break stream;
        }
        assert!(
            start.elapsed().as_secs() < 8 && child.try_wait().unwrap().is_none(),
            "missing CONNECT"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut words = request.split_whitespace();
    assert_eq!(words.next(), Some("CONNECT"));
    let target: std::net::SocketAddr = words.next().unwrap().parse().unwrap();
    assert_eq!(target.port(), 443);
    assert!(!target.ip().is_loopback());
    assert!(!target.ip().is_unspecified());
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
    }
    socket.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n").unwrap();
    drop(socket);
    let log = network_log(&mut input, &mut lines);
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(log.contains(&json!("blocked")), "{log:?}");
    assert!(!log.contains(&json!("unexpected")));
}

#[test]
fn original_watch_document_is_default() {
    let html = r#"<ytd-app>Hello</ytd-app><script>var ytInitialData={"contents":[]};console.log("app booted")</script>"#;
    let page =
        run_document(json!({"url":"https://www.youtube.com/watch?v=abcdefghijk","html":html}));
    assert!(page[2].to_string().contains("app booted"));
    assert!(page[1].to_string().contains("ytd-app"));
    assert!(!page[1].to_string().contains("frost-player"));
}
#[test]
fn module_stream_traversal_and_reduced_motion() {
    let html = r#"<style>@media(prefers-reduced-motion:reduce){main{color:green}}</style>
    <main><i>skip</i><b>keep</b></main><script type=module>
    const s=new ReadableStream({start(c){c.enqueue("Я");c.close()}}).pipeThrough(new TextEncoderStream());
    const r=s.getReader();
    console.log([...((await r.read()).value)].join(','),(await r.read()).done);
    const w=document.createTreeWalker(document.querySelector('main'),NodeFilter.SHOW_ELEMENT|NodeFilter.SHOW_TEXT,n=>n.tag==='i'?2:n.nodeType===3?1:3);
    console.log(w.nextNode().textContent, w.nextNode()===null, matchMedia('(prefers-reduced-motion: reduce)').matches);
    requestAnimationFrame(()=>console.error("unexpected frame"));
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","motion":false,"html":html}));
    let log = page[2].to_string();
    assert!(log.contains("208,175 true"), "{log}");
    assert!(log.contains("keep true true"), "{log}");
    assert!(page[1].to_string().contains("color:green"));
    assert_eq!(page[3], 0);
}

#[test]
fn network_records_module_and_relative_import() {
    use std::{io::Read, net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let responder = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        for (path, js) in [
            (
                "/js/main.js",
                "import {msg} from './dep.js'; console.log(msg);
                const x=new XMLHttpRequest(),states=[];
                x.onreadystatechange=()=>states.push(x.readyState);
                x.open('GET','/data.json',false);x.send();
                console.log(x.status,JSON.parse(x.responseText).msg,states.join(','))",
            ),
            ("/js/dep.js", "export const msg=import.meta.url"),
            ("/data.json", r#"{"msg":"payload"}"#),
        ] {
            let mut socket = loop {
                if let Ok((socket, _)) = server.accept() {
                    break socket;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5))
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buf = [0; 4096];
            let n = socket.read(&mut buf).unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).starts_with(&format!("GET {path} ")));
            write!(socket,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\n\r\n{js}",js.len()).unwrap();
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"url":url,"network":true,"html":"<script type=module src='/js/main.js'></script>"})
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    responder.join().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let mut lines = stdout.lines();
    for suffix in ["main.js", "dep.js", "data.json"] {
        let rec: Value =
            serde_json::from_str(lines.next().unwrap().strip_prefix("@net ").unwrap()).unwrap();
        assert!(rec[0].as_str().unwrap().ends_with(suffix));
        assert_eq!(rec[2], 200);
        assert_eq!(rec[3], 2);
        assert!(rec[5].as_i64().unwrap() >= rec[4].as_i64().unwrap());
        assert!(rec[6].as_str().unwrap().contains("msg"));
    }
    let page: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(page[2][0], format!("{url}js/dep.js"));
    assert_eq!(page[2][1], "200 payload 1,2,3,4");
}

#[test]
fn upgrade_existing_and_new_elements() {
    let html = r#"<x-card label="old"></x-card><script>
    customElements.whenDefined('x-card').then(c=>console.log('defined',c===Card));
    class Card extends HTMLElement {
      static get observedAttributes(){return ['label']}
      constructor(){super();this.built=true}
      connectedCallback(){console.log('connected',this.built,this.isConnected)}
      disconnectedCallback(){console.log('removed',this.isConnected)}
      attributeChangedCallback(k,a,b){console.log(k,String(a),String(b))}
    }
    customElements.define('x-card',Card);
    const card=document.querySelector('x-card');
    card.setAttribute('label','new');card.remove();
    document.body.append(document.createElement('x-card'));
    console.log(performance.timeOrigin,performance.timing.responseStart)
    </script>"#;
    let page = run_document(
        json!({"url":"https://demo.invalid/","html":html,"timing":{"navigationStart":100,"responseStart":125}}),
    );
    let log = page[2].to_string();
    for msg in [
        "defined true",
        "label null old",
        "label old new",
        "removed false",
        "100 125",
    ] {
        assert!(log.contains(msg), "{log}");
    }
    assert_eq!(log.matches("connected true true").count(), 2, "{log}");
}

#[test]
fn detached_document_and_inline_module_identity() {
    let html = r#"<script type=module>
      const doc=document.implementation.createHTMLDocument('Detached');
      const el=doc.createElement('template');
      el.innerHTML='<b>content</b>';
      Node.prototype.appendChild.call(doc.body,el);
      doc.body.append(doc.createComment('hidden'));
      console.log(import.meta.url,doc.title,el.ownerDocument===doc,el.content.textContent,doc.body.children.length);
    </script><script type=module>
      console.log(import.meta.url,window instanceof Window,window instanceof EventTarget);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/path","html":html}));
    assert_eq!(
        page[2][0], "https://demo.invalid/path Detached true content 1",
        "{}",
        page[2]
    );
    assert_eq!(page[2][1], "https://demo.invalid/path true true");
}

#[test]
fn script_identity_and_url_parameters() {
    let html = r#"<script type="application/json" id="data">{}</script>
    <script id="app.main">
      const el=document.getElementById('app.main');
      console.log(document.scripts.length,document.currentScript===el,el.tagName);
      const script=document.createElement('script');
      script.src='../bundle.js?x=1&x=2';
      const url=new URL(script.src);
      const params=url.searchParams;
      console.log(url.href,params.getAll('x').join(','),'abc'.substr(1));
      params.set('x','a b');params.append('y','+');
      console.log(url.search);
      url.search='?a=%2B&b=1';
      console.log(params.get('a'),new URL('./dep.js',url).href);
      setTimeout(()=>console.log(document.currentScript===null),20)
    </script><script type=module>console.log(document.currentScript===null)</script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/app/path","html":html}));
    assert_eq!(page[2][0], "3 true SCRIPT", "{}", page[2]);
    assert_eq!(page[2][1], "https://demo.invalid/bundle.js?x=1&x=2 1,2 bc");
    assert_eq!(page[2][2], "?x=a+b&y=%2B");
    assert_eq!(page[2][3], "+ https://demo.invalid/dep.js");
    assert_eq!(page[2][4], "true");
    assert!(!page[1].to_string().contains("app.main"));
}

#[test]
fn dynamic_classic_script_loads_once_and_obeys_origin() {
    use std::{io::Read, net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let responder = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut conn = loop {
            if let Ok((conn, _)) = server.accept() {
                break conn;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10))
        };
        conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut buf = [0; 4096];
        let n = conn.read(&mut buf).unwrap();
        assert!(buf[..n].starts_with(b"GET /late.js "));
        // An external script larger than the former whole-document quota.
        let code = format!(
            "/*{}*/console.log('ran',document.currentScript.id);throw Error('script failure')",
            "x".repeat(8 * 1024 * 1024)
        );
        write!(conn,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\n\r\n{code}",code.len()).unwrap();
    });
    let html = r#"<script>
    window.addEventListener('error',e=>console.log('exception',e.filename));
    const late=document.createElement('script');late.id='late';late.src='late.js';
    late.onload=()=>console.log('loaded',document.currentScript===null);
    document.head.append(late);document.head.append(late);
    const bad=document.createElement('script');bad.onerror=()=>console.log('blocked');
    document.head.append(bad);bad.src='https://other.invalid/app.js';
    </script>"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for cmd in [
        json!({"url":url,"html":html}),
        json!({"id":0}),
        json!({"id":0}),
    ] {
        writeln!(stdin, "{cmd}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    responder.join().unwrap();
    let pages: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(pages[1][2][0], "ran late");
    assert_eq!(pages[1][2][1], "exception /late.js", "{}", pages[1][2]);
    assert_eq!(pages[1][2][2], "loaded true");
    assert!(pages[1][2].to_string().contains("script failure"));
    assert_eq!(pages[2][2][0], "blocked");
    assert_eq!(pages[2][3], 0);
}

#[test]
fn template_fragment_clone_is_independent() {
    let html = r#"<script>
    const t=document.createElement('template');
    t.innerHTML='<span id="x">original</span>';
    t.content.firstChild.onclick=()=>console.log('unexpected');
    const frag=t.content.cloneNode(true);
    frag.firstChild.textContent='copy';
    frag.firstChild.click();
    document.body.appendChild(frag);
    const doc=document.implementation.createHTMLDocument();
    const imported=doc.importNode(t.content,true);
    console.log(t.content.textContent,document.getElementById('x').textContent,
        frag.childNodes.length,t.content.cloneNode().childNodes.length,
        imported.firstChild.ownerDocument===doc);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "original copy 0 0 true", "{}", page[2]);
}

#[test]
fn html_interfaces_across_dom_factories() {
    let html = r#"<img src="/photo" alt="hello"><div></div><script>
    const el=document.querySelector('img'), d=document.querySelector('div');
    d.innerHTML='<img alt="inner">';
    const pic=new Image(20,30);
    console.log([el,el.cloneNode(),pic,d.firstChild,document.createElement('IMG'),
      document.createElementNS('http://www.w3.org/1999/xhtml','img')].every(x=>x instanceof HTMLImageElement && x instanceof HTMLElement));
    console.log(pic.width,pic.height,el.src,el.alt,d.firstChild.alt,d instanceof HTMLDivElement);
    const canvas=document.createElement('canvas');
    console.log(canvas instanceof HTMLCanvasElement,!!canvas.getContext('2d'),typeof el.getContext);
    const key=new KeyboardEvent('keydown',{key:'a',ctrlKey:true});
    console.log(key.key,key.getModifierState('Control'),key instanceof UIEvent,new WheelEvent('wheel') instanceof MouseEvent);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true", "{}", page[2]);
    assert_eq!(
        page[2][1],
        "20 30 https://demo.invalid/photo hello inner true"
    );
    assert_eq!(page[2][2], "true true undefined");
    assert_eq!(page[2][3], "a true true true");
}

#[test]
fn cancellation_propagates_to_listeners_and_fetch() {
    let html = r#"<script>
    const ac=new AbortController(), signal=AbortSignal.any([ac.signal]);
    signal.onabort=()=>console.log('abort',signal.reason);
    document.addEventListener('ping',()=>console.log('unexpected'),{signal});
    ac.abort('first');ac.abort('second');
    document.dispatchEvent(new Event('ping'));
    try{signal.throwIfAborted()}catch(e){console.log('throw',e)}
    fetch('/cancel',{signal}).catch(e=>console.log('fetch',e));
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "abort first", "{}", page[2]);
    assert_eq!(page[2][1], "throw first");
    assert_eq!(page[2][2], "fetch first");
}

#[test]
fn range_across_text_and_element_boundaries() {
    let html = r#"<p>abc<b>def</b>ghi</p><script>
    const p=document.querySelector('p'),r=document.createRange();
    r.setStart(p.firstChild,1);r.setEnd(p.lastChild,2);
    console.log(r instanceof Range,String(r),r.commonAncestorContainer===p);
    const copy=r.cloneRange();r.selectNode(p.children[0]);
    console.log(String(r),String(copy),r.intersectsNode(p.firstChild));
    r.collapse();console.log(r.collapsed,r.createContextualFragment('<i>ok</i>').textContent);
    try{r.setEnd(p,12)}catch(e){console.log(e.name)}
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true bcdefgh true", "{}", page[2]);
    assert_eq!(page[2][1], "def bcdefgh false");
    assert_eq!(page[2][2], "true ok");
    assert_eq!(page[2][3], "IndexSizeError");
}

#[test]
fn xhr_abort_and_origin_policy() {
    let html = r#"<script>
    const x=new XMLHttpRequest();
    x.onabort=()=>console.log('aborted');
    x.open('GET','/cancel');x.send();x.abort();
    console.log(x.readyState===x.UNSENT);
    x.open('GET','https://different.invalid/',false);
    try{x.send()}catch(error){console.log(error.name,x.status)}
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "aborted", "{}", page[2]);
    assert_eq!(page[2][1], "true");
    assert_eq!(page[2][2], "NetworkError 0");
}

#[test]
fn custom_element_candidates_keep_document_order() {
    let html = r#"<x-item id="second"></x-item><script>
    const first=document.createElement('x-item'),detached=document.createElement('x-item');
    first.id='first';detached.id='last';
    document.body.insertBefore(first,document.getElementById('second'));
    class Item extends HTMLElement{connectedCallback(){console.log('connected',this.id)}}
    customElements.define('x-item',Item);
    document.body.append(detached);
    try{customElements.define('x-item',Item)}catch(e){console.log(e.name)}
    for(let i=0;i<100;i++)customElements.define('test-'+i,class extends HTMLElement{});
    console.log(document.createElement('test-99') instanceof customElements.get('test-99'));
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "connected first", "{}", page[2]);
    assert_eq!(page[2][1], "connected second");
    assert_eq!(page[2][2], "connected last");
    assert_eq!(page[2][3], "NotSupportedError");
    assert_eq!(page[2][4], "true");
}

#[test]
fn computed_styles_use_document_cascade() {
    let html = r#"<style>html{font-size:62.5%}p{color:red;font-size:2em}p > b{background-color:blue}</style>
    <p><b>x</b></p><script>
    const b=document.querySelector('b'),style=getComputedStyle(b);
    console.log(getComputedStyle(document.documentElement).fontSize,style.fontSize,style.color,style.getPropertyValue('background-color'));
    b.style.fontSize='75%';console.log(getComputedStyle(b).fontSize);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "10px 20px red blue", "{}", page[2]);
    assert_eq!(page[2][1], "15px");
}

#[test]
fn childnode_polyfill_cannot_reenter_remove_child() {
    let html = r#"<p>text</p><script>
    const nativeRemove=Node.prototype.removeChild;
    CharacterData.prototype.remove=function(){
      if(this.parentNode)nativeRemove.call(this.parentNode,this)
    };
    const p=document.querySelector('p'),text=p.firstChild;
    text.remove();
    console.log(text.parentNode===null,p.childNodes.length);
    p.append(text);document.body.append(text);
    console.log(text.parentNode===document.body,p.childNodes.length);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true 0", "{}", page[2]);
    assert_eq!(page[2][1], "true 0");
}

#[test]
fn nested_javascript_control_flow_and_error_locations() {
    let html = r#"<script>
    function processRows(rows) {
      const out=[];
      outer: for(const {kind,values=[]} of rows) {
        try {
          switch(kind) {
            case 'list':
              for(const x of values) {
                if(x<0)continue outer;
                if(x%2)out.push(x);else switch(x){case 2:out.push('two');break;default:break}
              }
              break;
            default: throw new Error('unknown');
          }
        } catch(e) {out.push(e.message)} finally {out.push('end')}
      }
      return out.join(',')
    }
    console.log(processRows([{kind:'list',values:[1,2,-1,3]},{}]));
    document.addEventListener('test',function brokenHandler(){null.missing()});
    document.dispatchEvent(new Event('test'));
    console.log({toString(){throw Error('bad object')}});
    </script><script type=module>function brokenModule(){throw Error('module failed')}brokenModule()</script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/page","html":html}));
    let log = &page[2];
    assert_eq!(log[0], "1,two,end,unknown,end", "{log}");
    for expected in [
        "TypeError",
        "brokenHandler",
        "inline-1.js:",
        "[unprintable value]",
        "brokenModule",
        "module failed",
    ] {
        assert!(log.to_string().contains(expected), "{expected}: {log}");
    }
}

#[test]
fn live_dom_collections_and_inert_parsed_templates() {
    let html = r#"<body><template><!--marker--><b class="one one">text</b><script>console.log('ran')</script></template>
    <script>
    const t=document.querySelector('template'), b=t.content.querySelector('b');
    console.log(t.childNodes.length,t.content.firstChild.nodeType,document.querySelector('b')===null);
    const attrs=b.attributes, cls=b.classList, attr=attrs.getNamedItem('class');
    console.log(attrs[0]===attr,attr===b.getAttributeNode('class'),[...cls].join(' '));
    cls.add('two');
    console.log(attr.value,cls[1],attrs.removeNamedItem('class')===attr);
    b.className='three';
    console.log(attr.ownerElement===null,attr.value,cls.value,attrs[0]!==attr);
    const host=document.createElement('div');
    host.innerHTML='<template><span>child</span></template><i>tail</i>';
    const clone=host.firstChild.cloneNode(true);
    console.log(clone.content.firstChild.textContent,host.lastChild.textContent,
      Object.getOwnPropertyDescriptor(Node.prototype,'parentNode').get.call(b)===t.content);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    let log = page[2].as_array().unwrap();
    assert_eq!(
        &log[..5.min(log.len())],
        &[
            "0 8 true",
            "true true one",
            "one two two true",
            "true one two three true",
            "child tail true"
        ],
        "{log:?}"
    );
    assert!(!log.iter().any(|v| v == "ran"));
}

#[test]
fn replace_child_supports_fragment_and_prototype_calls() {
    let html = r#"<body><main><b title="old"></b><i></i></main><script>
    const host=document.querySelector('main'),old=host.firstChild;
    const fragment=document.createDocumentFragment();
    fragment.append(document.createElement('a'),document.createElement('span'));
    console.log(old.hasAttributes(),Node.prototype.replaceChild.call(host,fragment,old)===old,
      fragment.childNodes.length,old.parentNode===null,host.children.map(n=>n.localName).join(','));
    try{host.replaceChild(old,old)}catch(e){console.log(e.name)}
    try{host.replaceChild(host,host.firstChild)}catch(e){console.log(e.name)}
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true true 0 true a,span,i", "{}", page[2]);
    assert_eq!(page[2][1], "NotFoundError");
    assert_eq!(page[2][2], "HierarchyRequestError");
}

#[test]
fn script_data_blocks_are_readable_but_inert() {
    let html = r#"<script type="application/json">{"value":"<tag>&amp;"}</script>
    <script type="text/plain">console.log("unexpected")</script>
    <script type=" Text/JavaScript ">
    const data=document.scripts[0];
    console.log(data.type,JSON.parse(data.text).value,document.currentScript===document.scripts[2]);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        page[2][0], "application/json <tag>&amp; true",
        "{}",
        page[2]
    );
}

#[test]
fn import_upgrades_components_before_connection_in_tree_order() {
    let html = r#"<body><template><x-test id="a"><x-test id="b"></x-test></x-test><x-test id="c"></x-test><template><x-test id="d"></x-test></template></template>
    <script>
    const calls=[];
    class Test extends HTMLElement {
      constructor(){super();calls.push(this.id+'='+this.isConnected)}
      connectedCallback(){calls.push('+'+this.id)}
    }
    customElements.define('x-test',Test);
    const original=document.querySelector('template').content;
    const inert=original.cloneNode(true);
    console.log(inert.ownerDocument!==document,inert.firstChild instanceof Test,calls.length);
    const tree=document.importNode(inert,true);
    console.log(tree.firstChild instanceof Test,calls.join(','));
    document.body.append(tree);
    console.log(calls.join(','));
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true false 0", "{}", page[2]);
    assert_eq!(page[2][1], "true a=false,b=false,c=false");
    assert_eq!(page[2][2], "a=false,b=false,c=false,+a,+b,+c");
}

#[test]
fn shadow_tree_scopes_projection_and_lifecycle() {
    let html = r#"<body><div id="host"><span slot="heading">Title</span>Body</div><script>
    const host=document.getElementById('host'),root=host.attachShadow({mode:'open'});
    root.innerHTML='<button id="inner"><slot name="heading">fallback</slot></button><slot></slot><slot name="empty">Empty</slot><x-child></x-child>';
    const button=root.getElementById('inner'),slot=button.firstChild;
    console.log(root instanceof ShadowRoot,root.host===host,host.shadowRoot===root,host.querySelector('#inner')===null,root.querySelector('button')===button);
    console.log(button.isConnected,button.getRootNode()===root,button.getRootNode({composed:true})===document,document.contains(button));
    console.log(host.firstChild.assignedSlot===slot,slot.assignedElements()[0]===host.firstChild);
    host.addEventListener('ping',e=>console.log('event',e.target===host));
    button.dispatchEvent(new Event('ping',{bubbles:true}));
    button.dispatchEvent(new Event('ping',{bubbles:true,composed:true}));
    customElements.define('x-child',class extends HTMLElement{
       connectedCallback(){console.log('connected')}
       disconnectedCallback(){console.log('disconnected')}
    });
    host.remove();document.body.append(host);
    const closed=document.createElement('span');
    const hidden=closed.attachShadow({mode:'closed'});
    console.log(closed.shadowRoot===null,hidden.host===closed);
    try{root.append(host)}catch(e){console.log(e.name)}
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    let log = page[2].as_array().unwrap();
    assert_eq!(
        &log[..9.min(log.len())],
        &[
            "true true true true true",
            "true true true false",
            "true true",
            "event true",
            "connected",
            "disconnected",
            "connected",
            "true true",
            "HierarchyRequestError"
        ],
        "{log:?}"
    );
    let rendered = page[1]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n[1] == "#text")
        .map(|n| n[3].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rendered, ["Title", "Body", "Empty"]);
}

#[test]
fn native_fragment_accessors_survive_a_virtual_child_list() {
    let html = r#"<body><script>
    const fragment=document.createDocumentFragment(),container=document.createElement('div');
    fragment.append(document.createElement('button'),document.createElement('span'));
    const first=Object.getOwnPropertyDescriptor(Node.prototype,'firstChild').get;
    Object.defineProperty(fragment,'childNodes',{get(){return []}});
    console.log(first.call(fragment).nextSibling.localName,fragment.lastChild.localName);
    Node.prototype.appendChild.call(container,fragment);
    console.log(first.call(fragment)===null,container.children.length,container.firstChild.parentNode===container);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "span span", "{}", page[2]);
    assert_eq!(page[2][1], "true 2 true");
}

#[test]
fn media_query_list_uses_document_viewport_and_change_listeners() {
    let html = r#"<script>
    const mq=matchMedia('screen and (min-width: 720px) and (prefers-color-scheme: dark)');
    let calls=0;
    function handler(e){if(e.target===mq)calls++}
    mq.addListener(handler);mq.addEventListener('change',handler);
    mq.dispatchEvent(new Event('change'));
    mq.removeListener(handler);mq.dispatchEvent(new Event('change'));
    console.log(innerWidth,mq.matches,matchMedia('(max-width: 719px)').matches,calls);
    function deep(n){return n===0?1:1+deep(n-1)}
    console.log(deep(280));
    </script>"#;
    let page =
        run_document(json!({"url":"https://demo.invalid/","html":html,"dark":true,"viewport":720}));
    assert_eq!(page[2][0], "720 true false 1", "{}", page[2]);
    assert_eq!(page[2][1], "281", "{}", page[2]);
}

#[test]
fn hyperlink_components_follow_href_and_resolve_relative_paths() {
    let html = r#"<body><a href="../one?q=1#tab"></a><script>
    const link=document.querySelector('a');
    console.log(link.pathname,link.search,link.hash,link.origin,String(link));
    link.pathname='/two words';link.hash='';
    console.log(link.getAttribute('href'));
    const area=document.createElement('area');
    area.href='/foo';area.setAttribute('href','../updated');
    console.log(area.pathname,area.hostname);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/dir/index","html":html}));
    assert_eq!(
        page[2][0], "/one ?q=1 #tab https://demo.invalid https://demo.invalid/one?q=1#tab",
        "{}",
        page[2]
    );
    assert_eq!(page[2][1], "https://demo.invalid/two%20words?q=1");
    assert_eq!(page[2][2], "/updated demo.invalid");
}

#[test]
fn dynamic_stylesheet_applies_late_rules_and_is_shared_with_computed_style() {
    use std::{io::Read, net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let responder = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut conn = loop {
            if let Ok((conn, _)) = server.accept() {
                break conn;
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(10))
        };
        let mut buf = [0; 2048];
        let n = conn.read(&mut buf).unwrap();
        assert!(buf[..n].starts_with(b"GET /bundle "));
        let css = format!(
            "/*{}*/{}{} .upload{{display:none}} .field{{color:blue}}",
            "x".repeat(1_100_000),
            ".absent{color:red}".repeat(4500),
            ".field{color:red}".repeat(2100)
        );
        write!(conn,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/css\r\nContent-Length: {}\r\n\r\n{css}",css.len()).unwrap();
    });
    let html = r#"<body><input class="upload" type="file"><input class="field"><script>
      const link=document.createElement('link');
      link.rel='stylesheet';link.href='/bundle';document.head.append(link);
      console.log(getComputedStyle(document.querySelector('.upload')).display);
    </script>"#;
    let page = run_document(json!({"url":url,"html":html}));
    responder.join().unwrap();
    assert_eq!(page[2][0], "none", "{}", page[2]);
    assert!(page[1][1][2]["style"]
        .as_str()
        .unwrap()
        .contains("display:none"));
    assert!(page[1][2][2]["style"]
        .as_str()
        .unwrap()
        .ends_with("color:blue;"));
    assert_eq!(page[2].to_string().matches("GET /bundle ").count(), 1);
}

#[test]
fn document_root_applies_to_body_snapshot_and_unhandled_promises_are_reported() {
    let html = r#"<html class="large" style="font-size:62.5%"><style>html.large input{width:24rem;font-size:1.6rem}</style><body><input><script>
 const delayed=Promise.reject('handled later');
 queueMicrotask(()=>delayed.catch(()=>{}));
 async function renderList(){throw Error('missing component')}
 renderList()
 </script></body></html>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    let style = page[1][1][2]["style"].as_str().unwrap();
    assert!(
        style.contains("width:240px") && style.contains("font-size:16px"),
        "{style}"
    );
    let log = page[2].to_string();
    assert!(
        log.contains("missing component")
            && log.contains("renderList")
            && !log.contains("handled later"),
        "{log}"
    );
}

#[test]
fn component_data_survives_upgrade_and_template_import() {
    let html = r#"<body><x-panel></x-panel><template><x-panel></x-panel></template>
    <script>
    const calls=[];
    class Panel extends HTMLElement {
      set data(model){calls.push(model.title);this.textContent=model.title}
      get data(){return this.textContent}
    }
    customElements.define('x-panel',Panel);
    const copy=document.importNode(document.querySelector('template').content,true);
    const panels=[document.querySelector('x-panel'),copy.firstChild,document.createElement('x-panel')];
    panels.forEach((el,i)=>el.data={title:'item'+i});
    console.log(calls.join(','),panels.map(el=>el.textContent).join(','));
    console.log('data' in document.body,document.createTextNode('text').data,document.createComment('note').data);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        page[2][0], "item0,item1,item2 item0,item1,item2",
        "{}",
        page[2]
    );
    assert_eq!(page[2][1], "false text note");
}

#[test]
fn class_tokens_use_attribute_even_with_custom_class_name() {
    let html = r#"<body><x-label class="first second"></x-label><script>
    customElements.define('x-label',class extends HTMLElement {
      get className(){return undefined}
      get value(){return 'custom'}
    });
    const label=document.querySelector('x-label');
    label.classList.add('third');
    console.log([...label.classList].join(','),label.getAttribute('class'),label.value);
    const text=document.createTextNode('old');
    text.nodeValue='new';
    label.append(text);
    label.nodeValue='ignored';
    console.log(label.textContent,text.nodeValue,label.nodeValue===null);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        page[2][0], "first,second,third first second third custom",
        "{}",
        page[2]
    );
    assert_eq!(page[2][1], "new new true");
}

#[test]
fn selectors_preserve_tree_order_and_scope() {
    let html = r#"<body><article id="same"></article><section><article id="same"></article></section>
    <script>
    const all=document.querySelectorAll('ARTICLE');
    const section=document.querySelector('section');
    console.log(all.length,document.querySelector('#same')===all[0],
        section.querySelector('#same')===all[1],section.querySelector('section')===null,
        document.querySelector('section article')===all[1]);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "2 true true true true");
}

#[test]
fn geometry_tracks_mutations_and_component_accessors() {
    let html = r#"<style>body{margin:0}x-box{display:block;width:40px;height:20px}</style>
    <x-box></x-box><script>
    class Box extends HTMLElement {
      get listeners(){return 'custom'}
      get style(){return 'custom'}
    }
    customElements.define('x-box', Box);
    const el=document.querySelector('x-box');
    el.addEventListener('ping',()=>console.log(el.style,el.listeners));
    el.dispatchEvent(new Event('ping'));
    const rect=el.getBoundingClientRect();
    console.log(rect.right-rect.left,rect.bottom-rect.top,document.documentElement.clientHeight);
    el.setAttribute('style','width:65px');
    console.log(el.offsetWidth,getComputedStyle(el).width);
    const d=document.createElement('div');
    d.style.width='15px';d.style.setProperty('height','10px','important');
    document.body.append(d);
    console.log(d.clientWidth,d.clientHeight,d.style.getPropertyPriority('height'));
    console.log(d.style.removeProperty('width'),d.style.width==='');
    d.remove();console.log(d.clientHeight);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html,"height":480}));
    assert_eq!(
        json!(&page[2].as_array().unwrap()[..6]),
        json!([
            "custom custom",
            "40 20 480",
            "65 65px",
            "15 10 important",
            "15px true",
            "0"
        ])
    );
}

#[test]
fn enter_submits_only_uncancelled_same_origin_get_forms() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = r#"<form action="/find"><input name="term"><input type="hidden" name="p" value="1"></form>
    <script>
    const field=document.querySelector('input'),form=document.querySelector('form');
    field.addEventListener('keydown',e=>{if(field.value==='cancel')e.preventDefault()});
    form.addEventListener('submit',e=>{
      if(field.value==='block')e.preventDefault();
      if(field.value==='external')form.action='https://other.invalid/search';
    });
    </script>"#;
    let mut send = |cmd: Value| -> Value {
        writeln!(input, "{cmd}").unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };
    let page = send(json!({"url":"https://demo.invalid/","html":html}));
    let id = page[1][2][2]["data-frost"]
        .as_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    for text in ["cancel", "block", "blue & sky", "external"] {
        let next = send(json!({"id":id,"fields":{(id.to_string()):text}}));
        assert_eq!(next[2], json!([]));
        if text == "blue & sky" {
            assert_eq!(next[4], "https://demo.invalid/find?term=blue+%26+sky&p=1");
        } else {
            assert!(next[4].is_null());
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn computed_spacing_exposes_missing_sides_and_shorthands() {
    let html = r#"<div style="padding:1px 2px 3px;margin:0 10px 0 12px"></div><script>
    const div=document.querySelector('div'),css=getComputedStyle(div);
    console.log(css.marginLeft,css.paddingLeft,css.paddingBottom);
    console.log(getComputedStyle(document.body).paddingRight);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "12px 2px 3px");
    assert_eq!(page[2][1], "0px");
}

#[test]
fn inner_text_preserves_line_breaks_and_skips_hidden_children() {
    let html = r#"<div>A<span hidden>hidden</span><br>B</div><script>
    const div=document.querySelector('div');
    console.log(div.innerText==='A\nB');
    div.innerText='C\r\nD';
    console.log(div.children[0].localName,div.textContent,div.innerText==='C\nD');
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true");
    assert_eq!(page[2][1], "br CD true");
}

#[test]
fn local_fetch_decodes_percent_bytes_without_touching_the_network() {
    let html = r#"<script>
    globalThis.__request=()=>{throw Error('Network request')};
    (async()=>{
      const reply=await fetch('data:application/octet-stream,%00%FF%2B+%20#fragment');
      console.log(reply.headers.get('content-type'),[...new Uint8Array(await reply.arrayBuffer())].join(','));
      const r=new Request('/upload',{method:'POST',body:'data'});
      await fetch(r).catch(()=>{});
      console.log(r.bodyUsed);
      try{await fetch(r)}catch(e){console.log(e.name)}
    })()
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "application/octet-stream 0,255,43,43,32");
    assert_eq!(page[2][1], "true");
    assert_eq!(page[2][2], "TypeError");
}

#[test]
fn shadowed_request_getters_cannot_change_fetch_or_clone() {
    let html = r#"<script>
    const r=new Request('data:application/json;base64,eyJ4IjoxfQ==');
    for(const k of ['url','method','mode','body','bodyUsed','headers']){
      Object.defineProperty(r,k,{get(){throw Error('shadow '+k)}})
    }
    const copy=r.clone();
    console.log(copy.method,copy.body===null,copy.bodyUsed);
    fetch(r).then(async response=>console.log(response.status,(await response.json()).x)).catch(console.error);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "GET true false");
    assert_eq!(page[2][1], "200 1");
}

#[test]
fn fetch_reads_stream_and_rejects_bad_uploads_before_sending() {
    let html = r#"<script>
    let sent=0;
    globalThis.__request=(url,method,bytes)=>{
      console.log(method,[...new Uint8Array(bytes)].join(','));
      sent++;
      return [204,new Uint8Array(),'[]']
    };
    (async()=>{
      let i=0;
      const body=new ReadableStream({pull(c){
        if(i===2)c.close();else c.enqueue(Uint8Array.of(i++,255))
      }});
      await fetch('/upload',{method:'POST',body,duplex:'half'});
      for(const value of ['invalid',new Uint8Array(65537)]){
        const body=new ReadableStream({start(c){c.enqueue(value);c.close()}});
        try{await fetch('/upload',{method:'POST',body,duplex:'half'})}catch(e){console.log(e.name)}
      }
      console.log(sent,body.locked)
    })();
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        &page[2].as_array().unwrap()[..4],
        &["POST 0,255,1,255", "TypeError", "TypeError", "1 false"]
    );
}

#[test]
fn blob_request_preserves_bytes_and_mime_type() {
    let html = r#"<script>
    const data=new Uint8Array([0,255,42,19]);
    const body=new Blob(['é',data.subarray(1,3),new Blob(['!'])],{type:'Application/Octet-Stream'});
    data.fill(0);
    const req=new Request('/upload',{method:'POST',body});
    console.log(body.size,req.headers.get('content-type'));
    console.log(new Request(req,{headers:{'Content-Type':'text/plain'}}).headers.get('content-type'));
    body.arrayBuffer().then(buffer=>console.log([...new Uint8Array(buffer)].join(',')));
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "5 application/octet-stream");
    assert_eq!(page[2][1], "text/plain");
    assert_eq!(page[2][2], "195,169,255,42,33");
}

#[test]
fn binary_fetch_keeps_view_bounds_and_content_encoding() {
    use std::{io::Read, net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let responder = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut socket = loop {
            if let Ok((socket, _)) = server.accept() {
                break socket;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        while !bytes.ends_with(&[31, 139, 0, 255]) {
            let n = socket.read(&mut chunk).unwrap();
            assert!(n > 0 && bytes.len() < 8192);
            bytes.extend_from_slice(&chunk[..n]);
        }
        let headers = String::from_utf8_lossy(&bytes).to_lowercase();
        assert!(headers.contains("content-encoding: gzip\r\n"));
        assert_eq!(headers.matches("accept-language:").count(), 1);
        assert!(headers.contains("accept-language: fr-ca\r\n"));
        assert!(headers.contains("content-length: 4\r\n"));
        assert!(!headers.contains("cookie: injected"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .unwrap();
    });
    let html = r#"<button>send</button><script>
    document.querySelector('button').onclick=async()=>{
      const data=new Uint8Array([99,31,139,0,255,42]);
      const request=new Request('/upload',{method:'POST',headers:{'Content-Encoding':'gzip','Accept-Language':'fr-CA',Cookie:'injected'},body:data.subarray(1,5)});
      const reply=await fetch(request);
      console.log(await reply.clone().text(),await reply.text(),reply.bodyUsed);
    };
    console.log(btoa(atob(' /wA ')));
    </script>"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    writeln!(input, "{}", json!({"url":url,"html":html})).unwrap();
    let page: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(page[2][0], "/wA=");
    let id = page[1][1][2]["data-frost"]
        .as_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    writeln!(input, "{}", json!({"id":id,"fields":{}})).unwrap();
    let log = network_log(&mut input, &mut lines);
    assert!(log.contains(&json!("ok ok true")), "{log:?}");
    drop(input);
    assert!(child.wait().unwrap().success());
    responder.join().unwrap();
}

#[test]
fn event_path_survives_removal_and_timer_bursts_keep_late_tasks() {
    let html = r#"<section><button></button></section>
    <script>
    const calls=[],button=document.querySelector('button');
    window.addEventListener('ping',()=>calls.push('window'),true);
    document.addEventListener('ping',{handleEvent(){calls.push('document')}});
    button.addEventListener('ping',function(e){
      calls.push(e.composedPath().at(-1)===window);this.remove();
    });
    button.dispatchEvent(new Event('ping',{bubbles:true}));
    console.log(calls.join(','));
    const ids=Array.from({length:200},()=>setTimeout(()=>{},1000));
    console.log(ids.every(Boolean),new Set(ids).size);
    ids.forEach(clearTimeout);
    history.pushState({ok:true},'', '/find?q=test#hello');
    console.log(location.pathname,location.search,location.hash,history.state.ok);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "window,true,document");
    assert_eq!(page[2][1], "true 200");
    assert_eq!(page[2][2], "/find ?q=test #hello true");
}

#[test]
fn legacy_all_is_falsy_but_distinct_from_missing_properties() {
    let html = r#"<section id="test"></section><script>
    const list=document.all, section=document.getElementById('test');
    console.log(typeof list,Boolean(list),list==null,list===undefined,list===document.all);
    const count=list.length;
    section.appendChild(document.createElement('span'));
    console.log(list.length-count,list.namedItem('test')===section,list.item(0)===document.documentElement);
    const model={};
    section.hidden=model.hidden===document.all?'redacted':model.hidden;
    console.log(section.hidden);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "undefined false true false true");
    assert_eq!(page[2][1], "1 true true");
    assert_eq!(page[2][2], "false");
}

#[test]
fn js_diagnostics_distinguish_parse_execution_and_job_failures() {
    let html = r#"<script>let broken=;</script>
        <script>MissingGlobalAPI()</script>
        <script>queueMicrotask(()=>{throw new RangeError("hidden")})</script>"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .env("FROST_TRACE_ERRORS", "1")
        .env_remove("FROST_TRACE_JS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let trace = String::from_utf8_lossy(&output.stderr);
    assert!(trace.contains("parse inline-1.js SyntaxError"), "{trace}");
    assert!(
        trace.contains("execute inline-2.js ReferenceError MissingGlobalAPI"),
        "{trace}"
    );
    assert!(trace.contains("microtask RangeError"), "{trace}");
    assert!(!trace.contains("hidden"));
}

#[test]
fn js_diagnostics_are_opt_in_bounded_and_do_not_invoke_rejection_getters() {
    let html = r#"<script>
    let touched=0;
    const err=new Error("never print request body");
    Object.defineProperty(err, "message",{get(){ touched++;throw Error("getter invoked") }});
    Promise.reject(err).catch(()=>{});
    Promise.resolve().then(()=>MissingJobAPI()).catch(()=>{});
    Promise.reject("private value").catch(()=>{});
    window.addEventListener("probe",()=>MissingListenerAPI());
    window.dispatchEvent(new Event("probe"));
    Promise.reject(new TypeError("private message")).catch(()=>{});
    for(let i=0;i<130;i++)Promise.resolve().then(()=>{throw i}).catch(()=>{});
    console.log("getters",touched);
    </script>"#;
    for enabled in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_frost"));
        cmd.arg("--worker")
            .env_remove("FROST_TRACE_JS")
            .env_remove("FROST_TRACE_ERRORS");
        if enabled {
            cmd.env("FROST_TRACE_ERRORS", "1");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"url":"https://demo.invalid/","html":html})
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let record: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(record[2]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "getters 0"));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("private") && !err.contains("never print"));
        assert_eq!(
            err.lines()
                .filter(|l| l.starts_with("Glacier JS +"))
                .count(),
            if enabled { 96 } else { 0 }
        );
        if enabled {
            assert!(
                err.contains("listener ReferenceError MissingListenerAPI is not defined"),
                "{err}"
            );
            assert!(
                err.contains("job callback ReferenceError MissingJobAPI is not defined"),
                "{err}"
            );
            assert!(err.contains("reject TypeError"), "{err}");
        }
    }
}

#[test]
fn rejection_event_preserves_identity_and_allows_cancellation() {
    let html = r#"<script>
    const err=new Error('caught by page');
    const pending=Promise.reject(err);
    window.addEventListener('unhandledrejection', e=>{
        console.log(e instanceof PromiseRejectionEvent,e.promise===pending,e.reason===err);
        e.preventDefault();
    });
    Promise.reject('handled').catch(()=>{});
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true true true");
    assert!(!page[2].to_string().contains("Unhandled promise rejection"));
}

#[test]
fn excess_fetch_gets_resume_on_next_tick() {
    use std::{io::Read, net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let responder = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        for _ in 0..33 {
            let mut socket = loop {
                if let Ok((conn, _)) = server.accept() {
                    break conn;
                }
                assert!(start.elapsed() < Duration::from_secs(8));
                std::thread::sleep(Duration::from_millis(2))
            };
            let mut buf = [0; 1024];
            let read = socket.read(&mut buf).unwrap();
            assert!(read > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        }
    });
    let html = r#"<script>
    Promise.all(Array.from({length:33},(_,i)=>fetch('/'+i).then(r=>r.text())))
        .then(rows=>console.log('finished',rows.length,rows[32]));
    </script>"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    writeln!(input, "{}", json!({"url":url,"html":html})).unwrap();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert!(first[3].as_i64().unwrap() > 0);
    writeln!(input, "{}", json!({"id":0})).unwrap();
    let log = network_log(&mut input, &mut lines);
    assert!(log.contains(&json!("finished 33 ok")), "{log:?}");
    drop(input);
    assert!(child.wait().unwrap().success());
    responder.join().unwrap();
}

#[test]
fn utf8_chunks_and_decode_failures() {
    let html = r#"<script type="module">
    const bytes=new TextEncoder().encode("\ufeffЯ🙂");
    const decoder=new TextDecoder();
    let result="";
    for(const byte of bytes)result+=decoder.decode(Uint8Array.of(byte),{stream:true});
    console.log(result+decoder.decode());
    const bad=Uint8Array.of(0xe2,0x41,0xf0);
    console.log(decoder.decode(bad));
    try{new TextDecoder("utf8",{fatal:true}).decode(bad)}catch(e){console.log(e.name)}
    const stream=new ReadableStream({start(c){c.enqueue(bytes.subarray(0,6));c.enqueue(bytes.subarray(6));c.close()}});
    const reader=stream.pipeThrough(new TextDecoderStream()).getReader();
    console.log((await reader.read()).value+(await reader.read()).value,(await reader.read()).done);
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        &page[2].as_array().unwrap()[..4],
        &[
            json!("Я🙂"),
            json!("�A�"),
            json!("TypeError"),
            json!("Я🙂 true")
        ]
    );
}

#[test]
fn svg_namespace_and_media_bytes() {
    let html = r#"<script>
    const svg="http://www.w3.org/2000/svg",link="http://www.w3.org/1999/xlink";
    const icon=document.createElementNS(svg,'use');
    icon.setAttribute('href','regular');icon.setAttributeNS(link,'xlink:href','first');
    const a=icon.getAttributeNodeNS(link,'href');
    icon.setAttributeNS(link,'xlink:href','second');
    console.log(icon.namespaceURI,a.value,a.prefix,icon.getAttributeNS(null,'href'));
    icon.removeAttributeNS(link,'href');
    console.log(a.value,icon.hasAttributeNS(link,'href'),a.ownerElement);
    const raw=Uint8Array.of(0,255,1,128);
    const response=new Response(raw.subarray(1,3));
    raw[1]=7;
    response.arrayBuffer().then(buffer=>console.log([...new Uint8Array(buffer)].join(','),response.bodyUsed));
    </script>"#;
    let r = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(r[2][0], "http://www.w3.org/2000/svg second xlink regular");
    assert_eq!(r[2][1], "second false null");
    assert_eq!(r[2][2], "255,1 true");
}

#[test]
fn preview_precedes_ordered_execution_of_overlapping_downloads() {
    use std::{net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    // Hold the first reply until the second request arrives. A sequential loader
    // times out here even when script execution order looks correct.
    server.set_nonblocking(true).unwrap();
    let handler = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut replies = Vec::new();
        while replies.len() < 2 {
            if let Ok((connection, _)) = server.accept() {
                connection
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&connection);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let script = if line.starts_with("GET /one.js ") {
                    "globalThis.order='first'"
                } else {
                    assert!(line.starts_with("GET /two.js "));
                    "document.querySelector('p').textContent=order+' second'"
                };
                let mut language = None;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("accept-language") {
                            assert!(language.replace(value.trim().to_owned()).is_none());
                        }
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                assert_eq!(
                    language.as_deref(),
                    Some("ru-RU, ru;q=0.9, en-US;q=0.8, en;q=0.7")
                );
                replies.push((connection, script));
            } else {
                assert!(std::time::Instant::now() < deadline, "no parallel requests");
                std::thread::sleep(Duration::from_millis(5))
            }
        }
        for (mut connection, script) in replies.into_iter().rev() {
            write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}",
                script.len()
            )
            .unwrap();
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let html = "<p>preview</p><script src='/one.js'></script><script src='/two.js'></script>";
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"url":url,"html":html,"early":true})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    handler.join().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let mut lines = text.lines();
    let first: Value =
        serde_json::from_str(lines.next().unwrap().strip_prefix("@preview ").unwrap()).unwrap();
    let last: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert!(first[1]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[3] == "preview"));
    assert!(last[1]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[3] == "first second"));
    assert!(lines.next().is_none());
}

#[test]
fn response_readers_share_body_state_and_clone_independently() {
    let data = r#"<script>
 (async()=>{
  const value=new Response(new Uint8Array([0,255,1]),{headers:[['Content-Type','application/octet-stream'],['X-Sample','a'],['x-sample','b']]});
  const copy=value.clone(),reader=value.body.getReader();
  console.log(value.bodyUsed,value.body.locked,value.headers.get('x-sample'));
  try{value.clone()}catch(e){console.log(e.name)}
  const chunk=await reader.read();
  chunk.value[1]=7;
  console.log(value.bodyUsed,chunk.value[1],(await reader.read()).done);
  const bytes=new Uint8Array(await copy.arrayBuffer());
  console.log(bytes[1],copy.headers.get('CONTENT-TYPE'));
  try{await value.arrayBuffer()}catch(e){console.log(e.name)}
 })()
 </script>"#;
    let response = run_document(json!({"url":"https://demo.invalid/","html":data}));
    assert_eq!(
        &response[2].as_array().unwrap()[..5],
        &[
            "false true a, b",
            "TypeError",
            "true 7 true",
            "255 application/octet-stream",
            "TypeError"
        ]
    );
}

#[test]
fn response_clone_isolates_mutable_bytes_and_utf8_bom() {
    let html = r#"<script>
 (async()=>{
  const text=new Response(new Uint8Array([239,187,191,65,0,208,175,255]));
  const clone=text.clone();
  const data=new Uint8Array(await clone.arrayBuffer());
  data.fill(32);
  console.log((await text.text())==='A\x00Я�',text.bodyUsed,clone.bodyUsed);
  const el=document.createElement('video');const m=new MediaSource();
  const url=URL.createObjectURL(m);
  URL.revokeObjectURL(url);
  el.setAttribute('src',url);
  console.log(m.readyState,el.paused,el.readyState,MediaSource.isTypeSupported('text/html'));
 })()
 </script>"#;
    let record = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(record[2][0], "true true true");
    assert_eq!(record[2][1], "closed true 0 false");
}

#[test]
fn media_frame_log_does_not_force_a_new_document() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let html = "<p>early</p><script>setTimeout(()=>console.log('timer fired'),1)</script>";
    writeln!(
        input,
        "{}",
        json!({"url":"https://demo.invalid/","early":true,"html":html})
    )
    .unwrap();
    assert!(output.next().unwrap().unwrap().starts_with("@preview "));
    let first: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
    assert!(first[1].is_array());
    std::thread::sleep(std::time::Duration::from_millis(40));
    writeln!(input, "{}", json!({"id":0})).unwrap();
    let second: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
    assert!(second[1].is_null());
    assert_eq!(second[2], json!(["timer fired"]));
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn excessive_operand_stack_is_reported_without_panicking_on_snapshot() {
    let html = r#"<script>
    function count(){return arguments.length}
    const items=new Array(100000);
    function inner(){return count(...items)}
    function outer(){return inner(...items)}
    console.log(outer(...items))
    </script>"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .env("FROST_TRACE_ERRORS", "1")
        .env_remove("FROST_TRACE_JS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"url":"https://demo.invalid/","html":html})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    let trace = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{trace}");
    assert!(trace.contains("EngineError VM stack"), "{trace}");
    assert!(!trace.contains("panicked"));
}

#[test]
fn nested_spread_calls_return_normally_after_a_large_allocation() {
    // All three argument lists coexist on the VM stack. Each individual
    // call stays below the usual 64K arguments of a large generated call.
    let html = r#"<script>
    function count(){return arguments.length}
    const items=new Array(48000);
    function inner(){return count(...items)}
    function outer(){return inner(...items)}
    console.log(outer(...items))
    </script><script>console.log('next script')</script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "48000");
    assert_eq!(page[2][1], "next script");
}

#[test]
fn large_argument_list_survives_nested_calls() {
    let html = r#"<script>
        function count() { return arguments.length }
        console.log(count(...Array(12000)))
    </script>"#;
    let response = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(response[2][0], "12000");
}

#[test]
fn first_play_settles_if_a_slow_task_spans_the_entire_first_segment() {
    let html = r#"<video></video><script>
    (()=>{
      const timers=[],video=document.querySelector('video'),src=new MediaSource();
      let now=0,end=0;
      globalThis.setTimeout=fn=>timers.push(fn);
      globalThis.__media=op=>op==='time'?now:op==='dimensions'?640*65536+360:1;
      src.onsourceopen=()=>{
        const track=src.addSourceBuffer('video/webm');
        Object.defineProperty(track,'buffered',{get:()=>({
          length:+!!end,start:()=>0,end:()=>end
        })});
        for(const name of ['playing','waiting','canplay'])
          video.addEventListener(name,()=>console.log(name,video.currentTime));
        video.play().then(()=>console.log('started'));
        const tick=()=>{for(const task of timers.splice(0))task()};
        tick();
        console.log('before frames');
        now=end=4;tick();tick();
        console.log('boundary');
        end=10;tick();tick()
      };
      video.src=URL.createObjectURL(src);timers.shift()()
    })()
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    let entries = page[2].as_array().unwrap();
    assert_eq!(
        entries.get(..7).unwrap_or(entries),
        &[
            "before frames",
            "canplay 4",
            "playing 4",
            "waiting 4",
            "boundary",
            "canplay 4",
            "playing 4",
        ]
    );
    assert_eq!(entries.iter().filter(|v| *v == "started").count(), 1);
}

#[test]
fn media_waits_for_the_shorter_track_and_resumes_once() {
    let html = r#"<video></video><script>
    (()=>{
    const timers=[],video=document.querySelector('video'),src=new MediaSource();
    let now=1;
    globalThis.setTimeout=fn=>timers.push(fn);
    globalThis.__media=op=>op==='time'?now:1;
    src.onsourceopen=()=>{
      const audio=src.addSourceBuffer('audio/webm'),picture=src.addSourceBuffer('video/webm');
      const ranges=(...values)=>({length:values.length,start:i=>values[i][0],end:i=>values[i][1]});
      Object.defineProperty(audio,'buffered',{get:()=>ranges([0,5],[6,10])});
      let end=3;
      Object.defineProperty(picture,'buffered',{get:()=>ranges([1,end])});
      for(const event of ['playing','waiting','canplay'])
        video.addEventListener(event,()=>console.log(event,video.currentTime,video.readyState));
      video.play();
      const tick=()=>{for(const task of timers.splice(0))task()};
      tick();
      console.log(video.buffered.start(0),video.buffered.end(0));
      now=3;tick();tick();
      end=9;tick();tick();
      console.log(video.buffered.length,video.buffered.end(0),video.buffered.start(1),video.buffered.end(1))
    };
    video.src=URL.createObjectURL(src);
    timers.shift()();
    })();
    </script>"#;
    let record = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(
        &record[2].as_array().unwrap()[..7],
        &[
            "canplay 1 3",
            "playing 1 3",
            "1 3",
            "waiting 3 2",
            "canplay 3 3",
            "playing 3 3",
            "2 5 6 9"
        ]
    );
}

#[test]
fn media_key_targets_the_focused_container_of_a_single_unloaded_video() {
    let html = r#"<div tabindex="0"><video></video></div>
    <script>
    const host=document.querySelector('div');
    host.addEventListener('keydown',e=>console.log(e.target===host,e.which,e.code,e.bubbles));
    host.addEventListener('keyup',e=>console.log(e.keyCode,document.activeElement===host));
    const pending=[];
    globalThis.setTimeout=callback=>pending.push(callback);
    toggleMedia(0);
    console.log('after keydown');
    for(const release of pending)release();
    </script>"#;
    let page = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(page[2][0], "true 32 Space true");
    assert_eq!(page[2][1], "after keydown");
    assert_eq!(page[2][2], "32 true");
}

#[test]
fn media_key_reaches_site_before_source_attachment() {
    let html = r#"<script>
 navigator.mediaSession.setActionHandler('play',({action})=>console.log(action));
 toggleMedia(0);
 navigator.mediaSession.setActionHandler('play',null);
 for(const action of ['seekbackward','seekforward'])
  navigator.mediaSession.setActionHandler(action,details=>console.log(details.action,details.seekOffset));
 toggleMedia(5);toggleMedia(6);
 console.log('detached');
 </script>"#;
    let response = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(response[2][0], "play");
    assert_eq!(response[2][1], "seekbackward 5");
    assert_eq!(response[2][2], "seekforward 5");
    assert_eq!(response[2][3], "detached");
}

#[test]
fn page_language_matches_the_default_http_preference() {
    let html = r#"<script>
 console.log(navigator.language,navigator.languages.join(','),Object.isFrozen(navigator.languages));
 </script>"#;
    let record = run_document(json!({"url":"https://demo.invalid/","html":html}));
    assert_eq!(record[2][0], "ru-RU ru-RU,ru,en-US,en true");
}

#[test]
fn large_document_preserves_script_order_and_borrowed_text() {
    let html = format!(
        r#"<title>Large</title><p id="a" data-msg="&quot; &amp;">Привет &lt; &amp;</p>
        <script>const text = document.getElementById('a').textContent;</script>
        <!--{}-->
        <script>console.log(text + document.getElementById('a').dataset.msg);</script>"#,
        "x".repeat(132 * 1024)
    );
    let frame = run_document(json!({"url":"https://test.invalid/","html":html}));
    assert_eq!(frame[0], "Large");
    assert_eq!(frame[2][0], "Привет < &\" &");
}
