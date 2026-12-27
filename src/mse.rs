use boa_engine::{object::builtins::JsArrayBuffer, Context, JsResult, JsValue};
use std::ffi::{c_char, CString};
use std::io::Write;
unsafe extern "C" {
    fn glacier_media(
        op: *const c_char,
        id: u32,
        track: i32,
        mime: *const c_char,
        bytes: *const u8,
        len: usize,
        x: f64,
        y: f64,
    ) -> f64;
    pub fn media_present();
    fn media_active() -> i32;
    pub fn media_dispose();
}

// All GStreamer calls originate on the page thread. Never pass a JS pointer
// to an asynchronous decoder. The append operation copies into a GstBuffer.
pub fn command(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let num = |idx: usize| {
        args.get(idx)
            .and_then(|v| v.as_number())
            .unwrap_or_default()
    };
    let string = |idx: usize| {
        args.get(idx)
            .and_then(|v| v.as_string())
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default()
    };
    let Ok(op) = CString::new(string(0)) else {
        return Ok((-1).into());
    };
    let Ok(mime) = CString::new(string(3)) else {
        return Ok((-1).into());
    };
    let call = |data: &[u8]| unsafe {
        glacier_media(
            op.as_ptr(),
            num(1) as u32,
            num(2) as i32,
            mime.as_ptr(),
            data.as_ptr(),
            data.len(),
            num(5),
            num(6),
        )
    };
    if let Some(obj) = args.get(4).and_then(JsValue::as_object) {
        if let Ok(buf) = JsArrayBuffer::from_object(obj) {
            if let Some(raw) = buf.data() {
                return Ok(call(&raw).into());
            }
        }
    }
    Ok(call(&[]).into())
}

// A frame is binary and length-delimited. Holding stdout for both writes
// keeps Network events from other threads out of the pixel payload.
#[no_mangle]
unsafe extern "C" fn glacier_frame(id: u32, w: i32, h: i32, bytes: *const u8, size: usize) {
    let mut output = std::io::stdout().lock();
    if writeln!(output, "@frame {id} {w} {h} {size}").is_ok() {
        let _ = output.write_all(std::slice::from_raw_parts(bytes, size));
        let _ = output.flush();
    }
}
pub struct Frame {
    pub id: u32,
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}
impl Frame {
    pub fn read(header: &str, pipe: &mut impl std::io::Read) -> Option<Self> {
        let mut parts = header.split_whitespace();
        let id = parts.next()?.parse().ok()?;
        let width: i32 = parts.next()?.parse().ok()?;
        let height: i32 = parts.next()?.parse().ok()?;
        let size = parts.next()?.parse::<usize>().ok()?;
        if !(1..=4).contains(&id)
            || !(1..=1920).contains(&width)
            || !(1..=1080).contains(&height)
            || size != (((width * 3 + 3) & !3) * height) as usize
        {
            return None;
        }
        let mut pixels = vec![0; size];
        pipe.read_exact(&mut pixels).ok()?;
        Some(Self {
            id,
            width,
            height,
            pixels,
        })
    }
}

pub fn active() -> bool {
    unsafe { media_active() != 0 }
}
