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
