use std::process::Command;
fn main() {
    println!("cargo:rerun-if-changed=ui.c");
    println!("cargo:rerun-if-changed=socket.h");
    println!("cargo:rerun-if-changed=panels.h");
    println!("cargo:rerun-if-changed=blocks.h");
    println!("cargo:rerun-if-changed=scene.h");
    println!("cargo:rerun-if-changed=chrome.css");
    println!("cargo:rerun-if-changed=media.h");
    let out = std::env::var("OUT_DIR").unwrap();
    let web = std::env::var_os("CARGO_FEATURE_WEBKIT").is_some();
    let flags = Command::new("pkg-config")
        .args([
            "--cflags",
            "--libs",
            if web { "webkit2gtk-4.1" } else { "gtk+-3.0" },
            "libcurl",
            "gstreamer-app-1.0",
        ])
        .output()
        .unwrap();
    assert!(flags.status.success());
    let flags = String::from_utf8(flags.stdout).unwrap();
    let mut cc = Command::new("cc");
    if web {
        cc.arg("-DWITH_WEBKIT");
    }
    cc.args(["-O2", "-Wall", "-c", "ui.c", "-o", &format!("{out}/ui.o")]);
    println!("cargo:rustc-link-arg={out}/ui.o");
    for f in flags.split_whitespace() {
        if f.starts_with("-l") || f.starts_with("-L") {
            println!("cargo:rustc-link-arg={f}");
        } else {
            cc.arg(f);
        }
    }
    assert!(cc.status().unwrap().success());
}
