// Take one sample of the live Linux process tree, including workers spawned by GTask threads.
use std::{cell::RefCell, collections::HashMap, fs, time::Instant};
#[derive(Default)]
struct Sample {
    ticks: HashMap<(u32, u64), u64>,
    pss: u64,
    rss: u64,
}
impl Sample {
    fn visit(&mut self, pid: u32) {
        let root = format!("/proc/{pid}");
        let Ok(stat) = fs::read_to_string(format!("{root}/stat")) else {
            return;
        };
        let Some((_, tail)) = stat.rsplit_once(") ") else {
            return;
        };
        let cols: Vec<_> = tail.split_whitespace().collect();
        let value = |i: usize| {
            cols.get(i)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or_default()
        };
        if self
            .ticks
            .insert((pid, value(19)), value(11) + value(12))
            .is_some()
        {
            return;
        }
        if let Ok(map) = fs::read_to_string(format!("{root}/smaps_rollup")) {
            for line in map.lines() {
                let Some((key, rest)) = line.split_once(':') else {
                    continue;
                };
                let counter = match key {
                    "Rss" => &mut self.rss,
                    "Pss" => &mut self.pss,
                    _ => continue,
                };
                if let Some(kib) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                {
                    *counter += kib;
                }
            }
        }
        if let Ok(tasks) = fs::read_dir(format!("{root}/task")) {
            for task in tasks.flatten() {
                if let Ok(children) = fs::read_to_string(task.path().join("children")) {
                    for child in children.split_whitespace().filter_map(|s| s.parse().ok()) {
                        self.visit(child)
                    }
                }
            }
        }
    }
}
thread_local! {static PREV:RefCell<Option<(Instant,Sample)>>=const{RefCell::new(None)};}
#[no_mangle]
unsafe extern "C" fn measure(ram: *mut f64, rss: *mut f64, cpu: *mut f64) {
    let now = Instant::now();
    let mut cur = Sample::default();
    cur.visit(std::process::id());
    *rss = cur.rss as f64 / 1024.;
    *ram = cur.pss as f64 / 1024.;
    *cpu = 0.;
    PREV.with_borrow_mut(|last| {
        if let Some((time, old)) = last.as_ref() {
            let delta: u64 = cur
                .ticks
                .iter()
                .map(|(key, v)| v.saturating_sub(*old.ticks.get(key).unwrap_or(&0)))
                .sum();
            *cpu = 100. * delta as f64
                / (libc::sysconf(libc::_SC_CLK_TCK) as f64
                    * now.duration_since(*time).as_secs_f64().max(0.01));
        }
        *last = Some((now, cur))
    });
}
