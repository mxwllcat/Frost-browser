// Merge only changed cookies under a per-origin lock, so a stale tab cannot
// resurrect a session deleted by another tab. Never expose HttpOnly to page scripts.
use curl::easy::Easy;
use std::{
    collections::BTreeMap,
    ffi::{c_char, CStr},
    fs::{self, DirBuilder, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};
use url::Url;
type Jar = BTreeMap<String, String>;
fn parse(lines: impl Iterator<Item = String>) -> Jar {
    lines
        .filter_map(|line| {
            let fields: Vec<_> = line.trim_start_matches("#HttpOnly_").split('\t').collect();
            if fields.len() != 7 {
                return None;
            }
            let expires = fields[4].parse::<u64>().ok()?;
            if expires != 0 && expires <= now() {
                return None;
            }
            Some((format!("{}\t{}\t{}", fields[0], fields[2], fields[5]), line))
        })
        .collect()
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn path(url: &Url) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("FROST_PROFILE")?);
    if !dir.is_absolute() || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .ok()?;
    let name = url.origin().ascii_serialization().replace('/', "_");
    Some(dir.join(format!("{name}.jar")))
}
fn session_path(p: &std::path::Path) -> Option<PathBuf> {
    let d = PathBuf::from(std::env::var_os("FROST_SESSION")?);
    Some(d.join(p.file_name()?))
}
fn read(url: &Url) -> Jar {
    let Some(p) = path(url) else {
        return Jar::new();
    };
    let mut disk = Jar::new();
    for file in [Some(p.clone()), session_path(&p)].into_iter().flatten() {
        if let Ok(s) = fs::read_to_string(file) {
            disk.extend(parse(s.lines().map(String::from)))
        }
    }
    disk
}
pub fn load(url: &Url, h: &mut Easy) {
    if path(url).is_none() {
        return;
    }
    let _ = h.cookie_list("ALL");
    for line in read(url).values() {
        let _ = h.cookie_list(line);
    }
}
pub fn current(h: &mut Easy) -> Jar {
    let Ok(list) = h.cookies() else {
        return Jar::new();
    };
    parse(
        list.iter()
            .filter_map(|s| String::from_utf8(s.to_vec()).ok()),
    )
}
pub fn save(url: &Url, old: &Jar, new: Jar) {
    if old == &new {
        return;
    }
    let Some(p) = path(url) else { return };
    let opts = || {
        let mut o = OpenOptions::new();
        o.create(true).write(true).mode(0o600);
        o
    };
    let Ok(lock) = opts().open(p.with_extension("lock")) else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let mut disk = read(url);
    for (k, v) in old {
        if !new.contains_key(k) && disk.get(k) == Some(v) {
            disk.remove(k);
        }
    }
    for (k, v) in new {
        if old.get(&k) != Some(&v) {
            disk.insert(k, v);
        }
    }
    let (session, persistent): (Vec<_>, Vec<_>) = disk
        .into_values()
        .partition(|s| s.split('\t').nth(4) == Some("0"));
    if let Some(file) = session_path(&p) {
        write(file, session);
    }
    write(p, persistent);
}
fn write(p: PathBuf, lines: Vec<String>) {
    let tmp = p.with_extension("tmp");
    use std::io::Write;
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .mode(0o600)
        .write(true)
        .truncate(true)
        .open(&tmp)
    {
        if f.write_all(lines.join("\n").as_bytes()).is_ok() {
            let _ = fs::rename(tmp, p);
        }
    }
}
// The top-level GTK fetch uses the same profile via a borrowed list.
#[no_mangle]
unsafe extern "C" fn profile_read(raw: *const c_char, h: *mut libc::c_void) -> *mut Jar {
    unsafe extern "C" {
        fn import_cookie(h: *mut libc::c_void, line: *const c_char);
    }
    let Ok(url) = Url::parse(&CStr::from_ptr(raw).to_string_lossy()) else {
        return std::ptr::null_mut();
    };
    let jar = read(&url);
    for v in jar.values() {
        if let Ok(line) = std::ffi::CString::new(v.as_str()) {
            import_cookie(h, line.as_ptr());
        }
    }
    Box::into_raw(Box::new(jar))
}
#[no_mangle]
unsafe extern "C" fn profile_write(raw: *const c_char, old: *mut Jar, lines: *const c_char) {
    if old.is_null() {
        return;
    }
    let old = Box::from_raw(old);
    if let Ok(url) = Url::parse(&CStr::from_ptr(raw).to_string_lossy()) {
        save(
            &url,
            &old,
            parse(
                CStr::from_ptr(lines)
                    .to_string_lossy()
                    .lines()
                    .map(String::from),
            ),
        );
    }
}
pub fn document(url: &Url, h: &mut Easy, value: Option<String>) -> String {
    load(url, h);
    let old = current(h);
    let host = url.host_str().unwrap_or("");
    let mut visible = vec![];
    let mut hidden = vec![];
    for line in old.values() {
        let f: Vec<_> = line.trim_start_matches("#HttpOnly_").split('\t').collect();
        if line.starts_with("#HttpOnly_") {
            hidden.push(f[5]);
            continue;
        }
        if f[3] == "TRUE" && url.scheme() != "https" {
            continue;
        }
        if f[0] != host
            && !(f[1] == "TRUE" && (host.ends_with(f[0]) || host == f[0].trim_start_matches('.')))
        {
            continue;
        }
        if url.path() == f[2]
            || url
                .path()
                .strip_prefix(f[2])
                .is_some_and(|s| f[2].ends_with('/') || s.starts_with('/'))
        {
            visible.push(format!("{}={}", f[5], f[6]));
        }
    }
    let Some(value) = value else {
        return visible.join("; ");
    };
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return String::new();
    }
    let mut parts = value.split(';').map(str::trim);
    let Some((key, val)) = parts.next().and_then(|s| s.split_once('=')) else {
        return String::new();
    };
    if key.is_empty()
        || hidden.contains(&key)
        || key.starts_with("__")
        || key.contains(char::is_whitespace)
    {
        return String::new();
    }
    let mut path = url.path().rsplit_once('/').map_or("/", |v| v.0);
    let mut expires = 0;
    let mut secure = false;
    for attr in parts {
        let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
        match k.to_ascii_lowercase().as_str() {
            "secure" if url.scheme() == "https" => secure = true,
            "secure" | "httponly" | "domain" => return String::new(),
            "path" if v.starts_with('/') => path = v,
            "max-age" => {
                if let Ok(age) = v.parse::<i64>() {
                    expires = now().saturating_add_signed(age).max(1)
                }
            }
            "expires" if expires == 0 => {
                if let Ok(s) = std::ffi::CString::new(v) {
                    unsafe extern "C" {
                        fn curl_getdate(
                            s: *const c_char,
                            unused: *const libc::time_t,
                        ) -> libc::time_t;
                    }
                    let t = unsafe { curl_getdate(s.as_ptr(), std::ptr::null()) };
                    if t >= 0 {
                        expires = t.max(1) as u64
                    }
                }
            }
            _ => {}
        }
    }
    let path = if path.is_empty() { "/" } else { path };
    let flag = if secure { "TRUE" } else { "FALSE" };
    let _ = h.cookie_list(&format!(
        "{host}\tFALSE\t{path}\t{flag}\t{expires}\t{key}\t{val}"
    ));
    save(url, &old, current(h));
    String::new()
}
