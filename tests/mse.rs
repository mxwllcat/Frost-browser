//! Run with cargo test --release --test mse -- --ignored.
//! Requires ffmpeg (libvpx and libopus), GStreamer MSE, and loopback networking.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
#[ignore = "uses ffmpeg, GStreamer and a local HTTP socket"]
fn separate_webm_buffers_decode_and_close() {
    let html = r#"<video muted controls></video><script>
    const el=document.querySelector('video'),ms=new MediaSource();
    el.muted=true;
    ms.onsourceopen=async()=>{
      try{
        const a=ms.addSourceBuffer('audio/webm; codecs="opus"');
        const v=ms.addSourceBuffer('video/webm; codecs="vp8"');
        async function append(sb,url){
          const res=await fetch(url);
          const reader=res.body.getReader();
          const {value}=await reader.read();
          if(!res.bodyUsed || !(await reader.read()).done)throw Error('stream state');
          await new Promise((ok,fail)=>{sb.onupdateend=ok;sb.onerror=fail;sb.appendBuffer(value)})
        }
        await Promise.all([append(a,'audio'),append(v,'video')]);
        ms.endOfStream();await el.play();
        if(el.videoWidth!==160||el.videoHeight!==90)throw Error('wrong video dimensions');
        console.log("playing")
      }catch(e){console.error(String(e))}
    };
    el.setAttribute('src',URL.createObjectURL(ms));
    </script>"#;
    playback(html);
}

#[test]
#[ignore = "uses ffmpeg, GStreamer and loopback HTTP"]
fn native_media_source_audio_and_video() {
    playback(
        r#"<video muted controls></video>
    <script>
    const el=document.querySelector('video');
    const media=new MediaSource();
    media.addEventListener("sourceopen",()=>{
        const a=media.addSourceBuffer('audio/webm; codecs="opus"');
        const v=media.addSourceBuffer('video/webm; codecs="vp8"');
        let appended=0;
        function ready(){
            appended++;
            if(appended===2){
                media.endOfStream();
                el.play().then(()=>{
                    if(el.videoWidth===160 && el.videoHeight===90) console.log('playing');
                });
            }
        }
        function append(buffer,url){
            buffer.addEventListener("updateend",ready);
            fetch(url).then(r=>r.arrayBuffer()).then(b=>buffer.appendBuffer(b));
        }
        append(a,'audio');
        append(v,'video');
    });
    el.src=URL.createObjectURL(media);
    </script>"#,
    );
}

fn playback(html: &str) {
    fn fixture(source: &str, encoder: &str) -> Vec<u8> {
        let result = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                source,
                "-t",
                "2",
                "-c",
                encoder,
                "-live",
                "1",
                "-f",
                "webm",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }
    let frames = fixture("testsrc2=size=160x90:rate=24", "libvpx");
    let audio = fixture("anullsrc=r=48000:cl=mono", "libopus");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    // A runtime error can prevent either request. A missing request must
    // fail the media test instead of leaving the test runner in accept().
    server.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut client = loop {
                match server.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("missing MSE fixture request: {e}"),
                }
            };
            client.set_nonblocking(false).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&client);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let data = if line.starts_with("GET /audio ") {
                &audio
            } else {
                &frames
            };
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line.trim().is_empty() {
                    break;
                }
            }
            write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                data.len()
            )
            .unwrap();
            client.write_all(data).unwrap();
        }
    });
    let mut worker = Command::new("timeout")
        .args(["12s", env!("CARGO_BIN_EXE_frost"), "--worker"])
        .env("FROST_GLACIER_JS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    let mut reader = BufReader::new(worker.stdout.take().unwrap());
    let mut request = json!({"html":html,"url":url});
    let start = Instant::now();
    let mut decoded = 0;
    let mut playing = false;
    while start.elapsed() < Duration::from_secs(8) && (decoded < 4 || !playing) {
        writeln!(input, "{request}").unwrap();
        let mut line = String::new();
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            let Some(frame) = line.strip_prefix("@frame ") else {
                break;
            };
            let parts: Vec<usize> = frame
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            assert_eq!(parts, [1, 160, 90, 160 * 3 * 90]);
            let mut pixels = vec![0; parts[3]];
            reader.read_exact(&mut pixels).unwrap();
            assert!(pixels.windows(2).any(|p| p[0] != p[1]));
            decoded += 1;
        }
        let response: Value = serde_json::from_str(&line).unwrap();
        playing |= response[2]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry == "playing");
        std::thread::sleep(Duration::from_millis(28));
        request = json!({"id":0});
    }
    drop(input);
    assert!(worker.wait().unwrap().success());
    server.join().unwrap();
    assert!(
        playing && decoded >= 4,
        "playing={playing}, decoded={decoded}"
    );
}
