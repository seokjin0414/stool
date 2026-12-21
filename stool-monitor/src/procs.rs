//! CPU and memory per app, for the open menu and the terminal mode.

use std::{collections::HashMap, mem, process::Command, time::Instant};

struct Proc {
    app: String,
    cpu_secs: f64,
    mem: u64,
}

/// All processes at one moment.
pub struct Snapshot {
    at: Instant,
    procs: HashMap<i32, Proc>,
}

/// Takes a snapshot of all processes.
///
/// `ps` is setuid root, so it also lists processes of other users such as WindowServer.
pub fn snapshot() -> Option<Snapshot> {
    let out = Command::new("/bin/ps")
        .args(["-Axo", "pid=,time=,rss=,comm="])
        // launchd sets no locale, and ps escapes non-ASCII names without one.
        .env("LC_ALL", "en_US.UTF-8")
        .output()
        .ok()?;
    let at = Instant::now();
    let procs = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse_line)
        .collect();
    Some(Snapshot { at, procs })
}

fn parse_line(line: &str) -> Option<(i32, Proc)> {
    let (pid, rest) = line.trim_start().split_once(' ')?;
    let (time, rest) = rest.trim_start().split_once(' ')?;
    let (rss, comm) = rest.trim_start().split_once(' ')?;
    let pid = pid.parse().ok()?;
    let mem = footprint(pid).unwrap_or(rss.parse::<u64>().ok()? * 1024);
    Some((
        pid,
        Proc {
            app: app_name(comm.trim()),
            cpu_secs: parse_time(time)?,
            mem,
        },
    ))
}

/// Parses "58:52.20" or "1:02:03.45" into seconds.
fn parse_time(text: &str) -> Option<f64> {
    text.split(':').try_fold(0.0, |acc, part| {
        Some(acc * 60.0 + part.parse::<f64>().ok()?)
    })
}

/// Returns "Memory" as in Activity Monitor, or None for processes of other users.
fn footprint(pid: i32) -> Option<u64> {
    unsafe {
        let mut info = mem::zeroed::<libc::rusage_info_v4>();
        let rc = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&raw mut info).cast());
        (rc == 0).then_some(info.ri_phys_footprint)
    }
}

/// Names a process after its outermost app bundle, so helpers count toward their app.
fn app_name(path: &str) -> String {
    if let Some(app) = path.split('/').find_map(|part| part.strip_suffix(".app")) {
        return app.to_owned();
    }
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_start_matches('-');
    if name == "com.apple.Virtualization.VirtualMachine" {
        return "Virtual Machine".to_owned();
    }
    name.to_owned()
}

fn top(totals: HashMap<&str, f64>, n: usize) -> Vec<(String, f64)> {
    let mut list: Vec<_> = totals.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(n);
    list
}

/// Returns the `n` busiest apps in percent of the whole CPU (all cores = 100%).
pub fn top_cpu(prev: &Snapshot, now: &Snapshot, n: usize) -> Vec<(String, f64)> {
    let cores = std::thread::available_parallelism().map_or(1, |c| c.get()) as f64;
    let secs = now.at.duration_since(prev.at).as_secs_f64().max(0.001);
    let mut totals = HashMap::new();
    for (pid, p) in &now.procs {
        let before = prev
            .procs
            .get(pid)
            .filter(|q| q.app == p.app)
            .map_or(0.0, |q| q.cpu_secs);
        *totals.entry(p.app.as_str()).or_insert(0.0) +=
            (p.cpu_secs - before).max(0.0) / secs / cores * 100.0;
    }
    top(totals, n)
}

/// Returns the `n` apps that use the most memory, in bytes.
pub fn top_mem(now: &Snapshot, n: usize) -> Vec<(String, f64)> {
    let mut totals = HashMap::new();
    for p in now.procs.values() {
        *totals.entry(p.app.as_str()).or_insert(0.0) += p.mem as f64;
    }
    top(totals, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_are_grouped_under_the_outer_app() {
        let helper = "/Applications/Slack.app/Contents/Frameworks/Slack Helper (Renderer).app/Contents/MacOS/Slack Helper (Renderer)";
        assert_eq!(app_name(helper), "Slack");
        assert_eq!(app_name("/opt/homebrew/bin/btm"), "btm");
        assert_eq!(app_name("-zsh"), "zsh");
    }

    #[test]
    fn ps_time_is_parsed_as_seconds() {
        assert_eq!(parse_time("58:52.20"), Some(58.0 * 60.0 + 52.2));
        assert_eq!(parse_time("1:02:03.50"), Some(3723.5));
        assert_eq!(parse_time("x"), None);
    }

    #[test]
    fn ps_line_keeps_spaces_in_the_command() {
        let parsed = parse_line(
            " 999999   0:01.50  2048 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        )
        .map(|(pid, p)| (pid, p.app, p.cpu_secs, p.mem));
        assert_eq!(
            parsed,
            Some((999999, "Google Chrome".to_owned(), 1.5, 2048 * 1024))
        );
    }
}
