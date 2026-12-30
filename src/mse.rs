use std::ffi::c_char;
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

/// GStreamer's add/append path copies input before returning. Pointers stay
/// valid for the duration of this synchronous call on the document thread.
pub fn command(op: &str, id: u32, track: i32, mime: &str, data: &[u8], x: f64, y: f64) -> f64 {
    let (Ok(op), Ok(kind)) = (std::ffi::CString::new(op), std::ffi::CString::new(mime)) else {
        return -1.;
    };
    unsafe {
        glacier_media(
            op.as_ptr(),
            id,
            track,
            kind.as_ptr(),
            data.as_ptr(),
            data.len(),
            x,
            y,
        )
    }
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
