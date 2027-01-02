//! Date values use a UTC clock. Timestamps are integral milliseconds.
use crate::{Result, Value::*};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |e| -(e.duration().as_millis() as f64),
        |d| d.as_millis() as f64,
    )
}
pub fn clip(value: f64) -> f64 {
    if value.abs() > 8.64e15 || !value.is_finite() {
        f64::NAN
    } else {
        value.trunc() + 0.
    }
}

fn year_start(year: i64) -> i64 {
    let y = year - 1;
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400)
}

pub fn format(ms: f64, iso: bool) -> Result<crate::Value> {
    if !ms.is_finite() {
        if iso {
            return Err("RangeError: invalid time".into());
        }
        return Ok(Text("Invalid Date".into()));
    }
    let ms = ms as i64;
    let days = ms.div_euclid(86_400_000);
    let absolute = days + year_start(1970);
    let mut year = absolute * 400 / 146097 + 1;
    while year_start(year) > absolute {
        year -= 1
    }
    while year_start(year + 1) <= absolute {
        year += 1
    }
    let leap = year_start(year + 1) - year_start(year) == 366;
    let mut day = absolute - year_start(year);
    let mut month = 1;
    for len in [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ] {
        if day < len {
            break;
        }
        day -= len;
        month += 1
    }
    day += 1;
    let t = ms.rem_euclid(86_400_000);
    let time = format!(
        "{:02}:{:02}:{:02}",
        t / 3600000,
        t / 60000 % 60,
        t / 1000 % 60
    );
    if iso {
        let y = if (0..10000).contains(&year) {
            format!("{year:04}")
        } else {
            format!("{year:+07}")
        };
        return Ok(Text(format!(
            "{y}-{month:02}-{day:02}T{time}.{:03}Z",
            t % 1000
        )));
    }
    const MONTH: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const WEEK: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let week = WEEK[(days + 4).rem_euclid(7) as usize];
    let month = MONTH[month - 1];
    let year = if year < 0 {
        format!("-{:04}", -year)
    } else {
        format!("{year:04}")
    };
    Ok(Text(format!(
        "{week} {month} {day:02} {year} {time} GMT+0000 (Coordinated Universal Time)"
    )))
}

// The realm uses UTC for both zoneless date-times and calendar dates.
fn timestamp(year: i64, month: i64, day: i64, time: i64) -> f64 {
    let leap = year_start(year + 1) - year_start(year) == 366;
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][(month - 1) as usize];
    let days =
        year_start(year) - year_start(1970) + before + i64::from(leap && month > 2) + day - 1;
    clip(days as f64 * 86400000. + time as f64)
}

fn digits(s: &mut &str, count: usize) -> Option<i64> {
    let part = s.get(..count)?;
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    *s = &s[count..];
    part.parse().ok()
}

fn clock_pair(s: &mut &str) -> Option<(i64, i64)> {
    let h = digits(s, 2)?;
    *s = s.strip_prefix(':')?;
    let m = digits(s, 2)?;
    (m < 60).then_some((h, m))
}

fn iso(mut s: &str) -> Option<f64> {
    let year = if s.starts_with(['-', '+']) {
        let negative = s.starts_with('-');
        s = &s[1..];
        let y = digits(&mut s, 6)?;
        if negative && y == 0 {
            return None;
        }
        if negative {
            -y
        } else {
            y
        }
    } else {
        digits(&mut s, 4)?
    };
    let mut month = 1;
    let mut day = 1;
    if let Some(after) = s.strip_prefix('-') {
        s = after;
        month = digits(&mut s, 2)?;
        if let Some(after) = s.strip_prefix('-') {
            s = after;
            day = digits(&mut s, 2)?;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut time = 0;
    if let Some(after) = s.strip_prefix('T') {
        s = after;
        let (h, m) = clock_pair(&mut s)?;
        let mut sec = 0;
        let mut ms = 0;
        if let Some(after) = s.strip_prefix(':') {
            s = after;
            sec = digits(&mut s, 2)?;
            if let Some(after) = s.strip_prefix('.') {
                let n = after.bytes().take_while(u8::is_ascii_digit).count();
                if n == 0 {
                    return None;
                }
                s = after;
                let width = n.min(3);
                ms = digits(&mut s, width)? * 10i64.pow(3 - width as u32);
                s = &after[n..];
            }
        }
        if h > 24 || sec > 59 || h == 24 && (m + sec + ms != 0) {
            return None;
        }
        time = ((h * 60 + m) * 60 + sec) * 1000 + ms;
        if s.starts_with(['+', '-']) {
            let sign = if s.starts_with('-') { -1 } else { 1 };
            s = &s[1..];
            let (zh, zm) = clock_pair(&mut s)?;
            if zh > 23 {
                return None;
            }
            time -= sign * (zh * 60 + zm) * 60000;
        } else if s == "Z" {
            s = ""
        }
    }
    s.is_empty().then(|| timestamp(year, month, day, time))
}

pub fn parse(input: &str) -> f64 {
    iso(input.trim()).unwrap_or(f64::NAN)
}
