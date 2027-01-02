//! Native document integration. Use the same line protocol as the GUI.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn worker(commands: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .env_remove("FROST_GLACIER_JS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut sender = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut frames = vec![];
    for command in commands {
        writeln!(sender, "{command}").unwrap();
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        frames.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    drop(sender);
    assert!(child.wait().unwrap().success());
    frames
}

fn document(html: &str) -> Value {
    json!({"html":html,"url":"https://demo.invalid/page","javascript":true})
}

#[test]
fn explicit_opt_in_and_static_recovery() {
    let mut cmd = document("<title>HTML</title><p>visible</p><script>document.title='JS'</script>");
    cmd["javascript"] = json!(false);
    let mut enabled = cmd.clone();
    enabled["javascript"] = json!(true);
    let mut recovery = enabled.clone();
    recovery["static"] = json!(true);
    let output = worker(&[cmd, enabled, recovery]);
    assert_eq!(output[0][0], "HTML");
    assert_eq!(output[1][0], "JS");
    assert_eq!(output[2][0], "HTML");
}

#[test]
fn parallel_parse_preserves_globals_closures_and_order() {
    let mut scripts =
        String::from("<title>X</title><div></div><script>let n=0; const add=x=>{n=n+x;};</script>");
    for i in 0..28 {
        scripts.push_str(&format!("<script>add({i});</script>"));
    }
    scripts.push_str(
        "<script>document.title=String(n);document.querySelector('div').textContent=n</script>",
    );
    let frames = worker(&[document(&scripts)]);
    assert_eq!(frames[0][0], "378", "{}", frames[0][2]);
    assert!(frames[0][1]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[3] == "378"));
}

#[test]
fn node_identity_attributes_dom_events_and_callbacks() {
    let html = r#"<title>before</title><style>.ok{color:green}</style>
    <p id='out'></p><button id='b'>run</button>
    <script>
    let button=document.querySelector('button#b');
    const output=document.getElementById('out');
    document.addEventListener('DOMContentLoaded',()=>{document.title=document.readyState});
    </script><script>
    button.addEventListener('click',e=>{
        if(e.target===button){
            output.classList.add('ok');output.dataset.longKey='yes';
            output.replaceChildren('clicked');
            console.log(e.type);
        }
    })
    </script>"#;
    let cmd = document(html);
    let first = worker(std::slice::from_ref(&cmd));
    let button = first[0][1]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[1] == "button")
        .unwrap();
    let id = button[2]["data-frost"]
        .as_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let frames = worker(&[cmd, json!({"id":id,"fields":{}})]);
    assert_eq!(frames[0][0], "interactive", "{}", frames[0][2]);
    assert_eq!(frames[1][2], json!(["click"]));
    assert!(frames[1][1]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[3] == "clicked"));
    let p = frames[1][1]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[1] == "p")
        .unwrap();
    assert_eq!(p[2]["data-long-key"], "yes");
    assert!(p[2]["style"].as_str().unwrap().contains("color:green"));
}

#[test]
fn callback_chains_and_timers_run_between_tasks() {
    let frames = worker(&[
        document(
            r#"<script>
    console.log("script");
    Promise.resolve(4).then(x=>x+5).then(v=>console.log(v));
    setTimeout(()=>{document.title='timer';},0);
    </script><script>console.log(document.readyState)</script>"#,
        ),
        json!({"id":0}),
    ]);
    assert_eq!(frames[0][2][0], "script");
    assert_eq!(frames[0][2][1], "9");
    assert_eq!(frames[0][2][2], "loading");
    assert_eq!(frames[1][0], "timer", "{}", frames[1]);
}

#[test]
fn modules_have_distinct_scopes_and_import_meta() {
    let frame = worker(&[document(
        r#"<script type="module">const v=4;document.title=import.meta.url;</script>
        <script type="module">const v=9;document.body.append(v)</script>"#,
    )]);
    assert_eq!(frame[0][0], "https://demo.invalid/page", "{}", frame[0][2]);
    assert!(frame[0][1].as_array().unwrap().iter().any(|r| r[3] == "9"));
}

#[test]
fn foreign_fetch_uses_the_existing_policy() {
    let output=worker(&[document("<script>fetch('http://other.invalid/private').then(()=>{document.title='unexpected'}).catch(()=>{document.title='rejected'})</script>")]);
    assert_eq!(output[0][0], "rejected", "{}", output[0][2]);
}

#[test]
fn native_layout_and_css_react_to_mutation() {
    let output = worker(&[document(
        r#"<style>.wide{width:128px;color:red}</style><div></div>
        <script>
        const box=document.querySelector('div');
        box.className='wide';
        console.log(getComputedStyle(box).color);
        console.log(box.getBoundingClientRect().width);
        box.style.width='231px';
        console.log(box.getBoundingClientRect().width);
        </script>"#,
    )]);
    assert_eq!(
        &output[0][2].as_array().unwrap()[..3],
        &json!(["red", "128", "231"]).as_array().unwrap()[..]
    );
}

#[test]
fn same_origin_fetch_text_promise_and_module_dependencies() {
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let task = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut paths = Vec::new();
        while paths.len() < 3 && Instant::now() < deadline {
            let (mut client, _) = match server.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            client.set_nonblocking(false).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&client);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let url = line.split_whitespace().nth(1).unwrap().to_string();
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line.trim().is_empty() {
                    break;
                }
            }
            let response = match url.as_str() {
                "/js/main.js" => {
                    "import {counter,add} from './math.js'; add(2); console.log(counter);"
                }
                "/js/math.js" => "export let counter=3;export function add(n){counter+=n};",
                "/data" => r#"{"info":{"title":"from network"}}"#,
                _ => panic!("unexpected request {url}"),
            };
            paths.push(url);
            write!(client,"HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",response.len()).unwrap();
        }
        paths
    });
    let mut cmd = document(
        r#"<script type="module" src="/js/main.js"></script>
    <script>fetch('/data').then(r=>r.json()).then(data=>{document.title=data.info.title;});</script>"#,
    );
    cmd["url"] = json!(base);
    let frames = poll_page(&cmd, |frame| frame[0] == "from network");
    let response = frames.last().unwrap();
    let paths = task.join().unwrap();
    assert_eq!(paths.len(), 3, "{response:?}");
    assert_eq!(response[0], "from network", "{response:?}");
    assert_eq!(frames[0][2][0], "5", "{response:?}");
}

#[test]
fn event_identifiers_and_web_api_policy_cannot_be_forged() {
    let result = worker(&[document(
        r#"<button>start</button>
       <script>let n=document.querySelector('button');n.addEventListener('click',()=>{document.title='called'});
        n.dispatchEvent(new Event('click'));console.log(typeof WebSocket,typeof EventSource);</script>
       <script>document.body.appendChild({nodeType:1})</script>
       <script>document.location.href='https://other.invalid/'</script>"#,
    )]);
    assert_eq!(result[0][0], "called", "{result:?}");
    assert_eq!(result[0].as_array().unwrap().len(), 4);
    assert!(result[0][2].to_string().contains("expected node"));
    assert!(result[0][2].to_string().contains("navigation denied"));
}

#[test]
fn window_properties_are_shared_across_scripts() {
    let output = worker(&[document(
        r#"<script>globalThis.state={n:1}</script>
        <script>state.n+=1; document.title=String(window.state.n)</script>"#,
    )]);
    assert_eq!(output[0][0], "2", "{}", output[0][2]);
}

#[test]
fn classic_and_module_downloads_overlap_and_respect_execution_order() {
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    // Withhold both responses until both requests arrive. A sequential
    // loader would time out regardless of eventual execution order.
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(5);
        let mut clients = vec![];
        while clients.len() < 2 {
            match listener.accept() {
                Ok((client, _)) => {
                    client.set_nonblocking(false).unwrap();
                    client
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut reader = BufReader::new(&client);
                    let mut first = String::new();
                    reader.read_line(&mut first).unwrap();
                    let mut line = String::new();
                    loop {
                        line.clear();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        if line.trim().is_empty() {
                            break;
                        }
                    }
                    let body = match first.split_whitespace().nth(1).unwrap() {
                        "/a.js" => "document.title='classic'",
                        "/b.js" => "document.title+=' module'",
                        other => panic!("unexpected request {other}"),
                    };
                    clients.push((client, body));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < until,
                        "classic and module requests were serialized"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        }
        for (mut client, body) in clients {
            write!(client,"HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let mut page =
        document("<script type='module' src='/b.js'></script><script src='/a.js'></script>");
    page["url"] = json!(base);
    let response = worker(&[page]);
    server.join().unwrap();
    assert_eq!(response[0][0], "classic module", "{}", response[0][2]);
}

// Async network replies arrive on later worker ticks. Drive the same
// protocol as the GUI while preserving the original first snapshot.
fn poll_page(page: &Value, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
    use std::time::{Duration, Instant};
    let mut child = Command::new(env!("CARGO_BIN_EXE_frost"))
        .arg("--worker")
        .env_remove("FROST_GLACIER_JS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let start = Instant::now();
    let mut frames = vec![];
    let mut command = page.clone();
    loop {
        writeln!(input, "{command}").unwrap();
        let mut line = String::new();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
        let frame: Value = serde_json::from_str(&line).unwrap();
        let delay = frame[3].as_u64().unwrap();
        let ready = done(&frame);
        frames.push(frame);
        if ready || delay == 0 || start.elapsed() > Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay.min(20)));
        command = json!({"id":0});
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    frames
}

#[test]
fn await_and_microtasks_keep_exception_identity_and_execution_order() {
    let frames = worker(&[document(
        r#"<script>
    let trace='';
    async function read(p){trace+='a';const result=await p;trace+=result;return 3}
    let release;
    const pending=new Promise(resolve=>{release=resolve});
    const result=read(pending);
    trace+='b';
    release('c');
    queueMicrotask(()=>{trace+='d'});
    Promise.all([result,Promise.resolve(2)]).then(values=>console.log(trace,values.join('/')));
    </script><script>
    const err={message:'reason'};
    (async()=>{try{await Promise.reject(err)}catch(e){console.log(e===err)}finally{console.log('end')}})();
    </script>"#,
    )]);
    assert_eq!(
        &frames[0][2].as_array().unwrap()[..3],
        &[json!("abcd 3/2"), json!("true"), json!("end")]
    );
}

#[test]
fn pending_fetch_does_not_block_a_timer_or_another_request() {
    use std::{net::TcpListener, time::Duration};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut page = document(
        r#"<script>
        let trace='';
        setTimeout(()=>{trace+='timer';document.title=trace},0);
        async function get(url){
          const res=await fetch(url);
          return await res.text();
        }
        Promise.all([get('/slow'),get('/fast')]).then(parts=>{document.title=trace+parts.join('')});
    </script>"#,
    );
    page["url"] = json!(format!("http://{}/", server.local_addr().unwrap()));
    server.set_nonblocking(true).unwrap();
    let (release, gate) = std::sync::mpsc::channel();
    let responder = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut clients = vec![];
        while clients.len() < 2 {
            match server.accept() {
                Ok((client, _)) => {
                    client.set_nonblocking(false).unwrap();
                    client
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut lines = BufReader::new(&client).lines();
                    let path = lines
                        .next()
                        .unwrap()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .to_string();
                    while let Some(Ok(line)) = lines.next() {
                        if line.is_empty() {
                            break;
                        }
                    }
                    clients.push((client, path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        start.elapsed() < Duration::from_secs(4),
                        "GET requests serialized"
                    );
                    std::thread::sleep(Duration::from_millis(3));
                }
                Err(e) => panic!("{e}"),
            }
        }
        gate.recv_timeout(Duration::from_secs(3))
            .expect("timer blocked by network");
        clients.sort_by_key(|(_, path)| path.clone());
        for (mut client, path) in clients {
            write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{path}",
                path.len()
            )
            .unwrap();
        }
    });
    let mut signalled = false;
    let frames = poll_page(&page, |frame| {
        if !signalled && frame[0] == "timer" {
            release.send(()).unwrap();
            signalled = true
        }
        frame[0] == "timer/slow/fast"
    });
    responder.join().unwrap();
    assert!(frames[0][3].as_u64().unwrap() > 0);
    assert_eq!(frames.last().unwrap()[0], "timer/slow/fast", "{frames:?}");
}

#[test]
fn module_await_consumes_once_and_cancels_an_active_transfer() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut page = document(
        r#"<script type="module">
    const res=await fetch('data:text/plain,ok');
    console.log(res.bodyUsed, await res.text(),res.bodyUsed);
    try{await res.text()}catch(e){console.log(e.name)}
    const controller=new AbortController();
    const pending=fetch('/hang',{signal:controller.signal});
    controller.abort();
    try{await pending}catch(e){console.log(e.name)}
    </script>"#,
    );
    page["url"] = json!(format!("http://{}/", listener.local_addr().unwrap()));
    let frames = poll_page(&page, |frame| {
        frame[2].as_array().unwrap().contains(&json!("AbortError"))
    });
    assert_eq!(
        &frames[0][2].as_array().unwrap()[..3],
        &[
            json!("false ok true"),
            json!("TypeError"),
            json!("AbortError")
        ]
    );
}

#[test]
fn utf8_transforms_keep_chunk_boundaries() {
    let frames = worker(&[document(
        r#"<script type="module">
    const s=new ReadableStream({start(c){c.enqueue('в');c.enqueue('🙂');c.close()}});
    const reader=s.pipeThrough(new TextEncoderStream()).pipeThrough(new TextDecoderStream()).getReader();
    console.log((await reader.read()).value,(await reader.read()).value,(await reader.read()).done);
    </script>"#,
    )]);
    assert_eq!(frames[0][2][0], "в 🙂 true");
}

#[test]
fn xhr_async_order_and_reopen() {
    let frames = poll_page(
        &document(
            r#"<script>
    let order='';
    const x=new XMLHttpRequest();
    x.onreadystatechange=()=>{order+=x.readyState};
    x.onload=()=>{document.title=order+' '+x.status+' '+x.responseText+' '+x.getResponseHeader('Content-Type')};
    x.open('GET','data:text/plain,old');
    x.send();
    x.abort();
    order='';
    x.open('GET','data:text/plain,ok');
    x.send();
    order+='s';
    </script>"#,
        ),
        |frame| frame[0].as_str().unwrap_or("").contains("ok"),
    );
    assert_eq!(
        frames.last().unwrap()[0],
        "1s234 200 ok text/plain",
        "{frames:?}"
    );
}

#[test]
fn dynamic_import_is_lazy_deduplicated_and_keeps_live_exports() {
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut page = document(
        r#"<script type="module">
    if (false) import('./ignored.js');
    const a=import('./lib/load.js');
    const b=import('./lib/load.js');
    const deps=await Promise.all([a,b]);
    const ns=deps[0];
    ns.increment();
    document.title=[ns===deps[1],ns.default(),ns.n].join('/');
    </script>"#,
    );
    page["url"] = json!(format!("http://{}/page", listener.local_addr().unwrap()));
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let start = Instant::now();
        for (path,source)in [
            ("/lib/load.js","import * as counter from './counter.js'; export {increment,n} from './counter.js'; export default ()=>counter.n*2;"),
            ("/lib/counter.js","export let n=await Promise.resolve(3);export function increment(){n++}"),
        ]{
            let mut socket=loop{
                if let Ok((conn,_))=listener.accept(){break conn}
                assert!(start.elapsed()<Duration::from_secs(5),"missing {path}");
                std::thread::sleep(Duration::from_millis(5))
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut lines=BufReader::new(&socket).lines();
            let request=lines.next().unwrap().unwrap();
            assert!(request.starts_with(&format!("GET {path} ")), "{request}");
            while let Some(Ok(line))=lines.next(){if line.is_empty(){break}}
            write!(socket,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/javascript; charset=utf-8\r\nContent-Length: {}\r\n\r\n{source}",source.len()).unwrap();
        }
    });
    let frames = poll_page(&page, |page| page[0] == "true/8/4");
    server.join().unwrap();
    assert_eq!(frames.last().unwrap()[0], "true/8/4", "{frames:?}");
}

#[test]
fn global_variables_and_window_share_classic_bindings() {
    let frames = worker(&[document(
        r#"<script>
    var count=1;let local=123; function bump(){count++}
    window.count=4; window.bump();
    document.title=[window.Math===Math,self.Object===Object,window.local,count].join('/');
    </script>"#,
    )]);
    assert_eq!(frames[0][0], "true/true//5", "{frames:?}");
}

#[test]
fn open_transform_delivers_pending_reads_and_eof() {
    let frames = worker(&[document(
        r#"<script>
    let send;
    const source=new ReadableStream({start(c){send=c}});
    const reader=source.pipeThrough(new TextDecoderStream()).getReader();
    const a=reader.read(),b=reader.read();
    send.enqueue(new Uint8Array([208]));
    send.enqueue(new Uint8Array([175]));send.close();
    Promise.all([a,b]).then(v=>document.title=v[0].value+'/'+v[1].done)
    </script>"#,
    )]);
    assert_eq!(frames[0][0], "Я/true", "{frames:?}");
}

#[test]
fn web_storage_keys_are_scoped_and_mutable() {
    let result = worker(&[document(
        r#"<script>
    localStorage.setItem('test',10);
    sessionStorage.setItem('test',20);
    const name=localStorage.key(0);
    const local=window.localStorage.getItem(name);
    localStorage.removeItem(name);
    document.title=[local,sessionStorage.test,localStorage.length,localStorage.getItem(name)===null].join(',');
    sessionStorage.clear();
    </script>"#,
    )]);
    assert_eq!(result[0][0], "10,20,0,true", "{result:?}")
}

#[test]
#[cfg(target_os = "linux")]
fn deep_calls_stop_before_native_stack_exhaustion() {
    let result = worker(&[document(
        r#"<script>
    function depth(n){return n===0 ? 1:1+depth(n-1)}
    document.title=String(depth(90));
    </script><script>depth(1e6)</script>
    <script>document.title+=':alive'</script>"#,
    )]);
    assert_eq!(result[0][0], "91:alive", "{result:?}");
    assert!(result[0][2].to_string().contains("EngineError VM stack"));
}

#[test]
fn buffer_views_share_writes_and_slice_copies() {
    let result = worker(&[document(
        r#"<script>
    const raw=new ArrayBuffer(4),a=new Uint8Array(raw,1,2);
    a[0]=42;const copy=raw.slice(1,2);a[0]=3;
    document.title=[new Uint8Array(raw)[1],new Uint8Array(copy)[0],ArrayBuffer.isView(a),raw instanceof ArrayBuffer].join('/');
    </script>"#,
    )]);
    assert_eq!(result[0][0], "3/42/true/true", "{result:?}")
}

#[test]
fn typed_array_ranges_use_element_offsets() {
    let result = worker(&[document(
        r#"<script>
    const raw=new ArrayBuffer(16),ints=new Uint32Array(raw,4,3);
    const signed=new Int32Array(raw);
    ints[0]=-1;ints[2]=9;
    const sub=ints.subarray(2);sub[0]=7;
    const copy=new Uint16Array(ints);
    document.title=[ints.length,ints[0],signed[1],sub.byteOffset,ints[2],copy[0],ArrayBuffer.isView(ints)].join('/');
    </script>"#,
    )]);
    assert_eq!(
        result[0][0], "3/4294967295/-1/12/7/65535/true",
        "{result:?}"
    )
}

#[test]
fn data_views_accept_unaligned_offsets_and_explicit_byte_order() {
    let result = worker(&[document(
        r#"<script>
    let raw=new ArrayBuffer(14), v=new DataView(raw,1,12);
    v.setUint32(1,0xdeadbeef);
    v.setFloat32(5,-3.25,true);
    document.title=[v.getUint16(1),v.getUint16(1,true),v.getFloat32(5,true),v.byteOffset,v.byteLength,ArrayBuffer.isView(v)].join('/');
    </script>"#,
    )]);
    assert_eq!(result[0][0], "57005/44510/-3.25/1/12/true", "{result:?}")
}

#[test]
fn typed_array_set_handles_overlapping_views() {
    let result = worker(&[document(
        r#"<script>
    let a=new Uint16Array([257,258,259,260]);a.set(a.subarray(0,3),1);
    a.fill(511,-1);
    document.title=Array.from(a).join('/');
    </script>"#,
    )]);
    assert_eq!(result[0][0], "257/257/258/511", "{result:?}")
}

#[test]
fn traversal_skips_containers_and_prunes_rejected_subtrees() {
    let result = worker(&[document(
        r#"<main><strong>hidden</strong><span>shown</span></main>
    <script>
    const visitor={acceptNode(n){return n.nodeType===3?1:n.tag==='strong'?2:3}};
    const w=document.createTreeWalker(document.querySelector('main'),NodeFilter.SHOW_ELEMENT|NodeFilter.SHOW_TEXT,visitor);
    let active=w.nextNode();
    document.title=[active.textContent,w.currentNode===active,w.nextNode()===null].join(',');
    </script>"#,
    )]);
    assert_eq!(result[0][0], "shown,true,true", "{result:?}")
}

#[test]
fn url_parse_returns_a_live_url_or_null() {
    let page = worker(&[document(
        r#"<script>
      let url=URL.parse("../file?q=1","https://example.test/a/b");
      console.log(url.href,url.searchParams.get("q"),URL.parse("/file")===null,URL.parse("a","bad")===null);
    </script>"#,
    )]);
    assert_eq!(page[0][2][0], "https://example.test/file?q=1 1 true true");
}
