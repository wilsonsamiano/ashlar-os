//! What Task Manager knows: running processes from `/proc`, open windows from Wayfire,
//! CPU and memory totals, grouping for multi-process apps, and ending or force-quitting them.

use crate::json::object;
use crate::wayfire::Wayfire;
use std::collections::{HashMap, HashSet};
use std::ffi::c_int;
use std::fs;
use std::path::Path;

unsafe extern "C" {
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn getuid() -> u32;
}

const SIGTERM: c_int = 15;
const SIGKILL: c_int = 9;

/// Processes that must not be killed accidentally from the Task Manager UI.
const PROTECTED_COMMS: &[&str] = &[
    "systemd",
    "wayfire",
    "ashlar-lock-fir",
    "ashlar-lock-scr",
    "ashlar-tasks",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// Politely ask the app to close (`SIGTERM`).
    End,
    /// Immediately kill a stubborn/frozen app (`SIGKILL`).
    Force,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub name: String,
    pub command: String,
    pub state: char,
    pub rss_kb: u64,
    pub cpu_ticks: u64,
    pub threads: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowOwner {
    pub pid: u32,
    pub app_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemSummary {
    pub cpu_percent: f32,
    pub mem_used_kb: u64,
    pub mem_total_kb: u64,
    pub process_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskEntry {
    /// Key used to keep selection stable across refreshes.
    pub key: String,
    pub name: String,
    pub detail: String,
    pub pids: Vec<u32>,
    pub main_pid: u32,
    pub cpu_percent: f32,
    pub mem_kb: u64,
    pub is_app: bool,
    pub is_mine: bool,
    pub is_protected: bool,
    pub state_hint: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Cpu,
    Memory,
}

#[derive(Clone, Debug, Default)]
pub struct Monitor {
    prev_total_ticks: u64,
    prev_idle_ticks: u64,
    prev_proc_ticks: HashMap<u32, u64>,
    my_uid: u32,
    my_pid: u32,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub summary: SystemSummary,
    pub apps: Vec<TaskEntry>,
    pub all: Vec<TaskEntry>,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            prev_total_ticks: 0,
            prev_idle_ticks: 0,
            prev_proc_ticks: HashMap::new(),
            my_uid: unsafe { getuid() },
            my_pid: std::process::id(),
        }
    }

    pub fn sample(&mut self) -> Snapshot {
        let (total_ticks, idle_ticks) = read_cpu_totals();
        let (mem_total_kb, mem_used_kb) = read_mem_info();
        let procs = read_procs(Path::new("/proc"));
        let windows = read_wayfire_windows();

        let delta_total = total_ticks.saturating_sub(self.prev_total_ticks);
        let delta_idle = idle_ticks.saturating_sub(self.prev_idle_ticks);
        let cpu_percent = if self.prev_total_ticks > 0 && delta_total > 0 {
            let busy = delta_total.saturating_sub(delta_idle);
            ((busy as f32 / delta_total as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };

        let mut proc_cpu = HashMap::with_capacity(procs.len());
        let mut next_ticks = HashMap::with_capacity(procs.len());
        for proc_info in &procs {
            next_ticks.insert(proc_info.pid, proc_info.cpu_ticks);
            let pct = if self.prev_total_ticks > 0 && delta_total > 0 {
                if let Some(&prev) = self.prev_proc_ticks.get(&proc_info.pid) {
                    let used = proc_info.cpu_ticks.saturating_sub(prev);
                    ((used as f32 / delta_total as f32) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            proc_cpu.insert(proc_info.pid, pct);
        }

        self.prev_total_ticks = total_ticks;
        self.prev_idle_ticks = idle_ticks;
        self.prev_proc_ticks = next_ticks;

        let summary = SystemSummary {
            cpu_percent,
            mem_used_kb,
            mem_total_kb,
            process_count: procs.len(),
        };

        let apps = build_app_entries(&procs, &windows, &proc_cpu, self.my_uid, self.my_pid);
        let all = build_process_entries(&procs, &windows, &proc_cpu, self.my_uid, self.my_pid);

        Snapshot { summary, apps, all }
    }
}

pub fn sort_entries(entries: &mut [TaskEntry], sort_by: SortBy, ascending: bool) {
    entries.sort_by(|a, b| {
        let ord = match sort_by {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Cpu => a
                .cpu_percent
                .partial_cmp(&b.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.mem_kb.cmp(&b.mem_kb)),
            SortBy::Memory => a
                .mem_kb
                .cmp(&b.mem_kb)
                .then_with(|| a.cpu_percent.partial_cmp(&b.cpu_percent).unwrap_or(std::cmp::Ordering::Equal)),
        };
        let ord = if ascending { ord } else { ord.reverse() };
        ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.main_pid.cmp(&b.main_pid))
    });
}

/// Sends SIGTERM (`End`) or SIGKILL (`Force`) to every PID in `pids`.
/// Returns `(signaled_count, first_error_message)`.
pub fn stop_pids(pids: &[u32], signal: Signal) -> (usize, Option<String>) {
    let my_pid = std::process::id();
    let sig = match signal {
        Signal::End => SIGTERM,
        Signal::Force => SIGKILL,
    };
    let mut signaled = 0usize;
    let mut first_error = None;
    let mut seen = HashSet::new();

    for &pid in pids {
        if pid <= 1 || pid == my_pid || !seen.insert(pid) {
            continue;
        }
        let rc = unsafe { kill(pid as c_int, sig) };
        if rc == 0 {
            signaled += 1;
        } else {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                // Process already exited.
                Some(3) => {}
                Some(1) => {
                    if first_error.is_none() {
                        first_error = Some("Permission denied".to_string());
                    }
                }
                _ => {
                    if first_error.is_none() {
                        first_error = Some(err.to_string());
                    }
                }
            }
        }
    }

    (signaled, first_error)
}

pub fn format_memory(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1} GB", kb as f64 / (1024.0 * 1024.0))
    } else if kb >= 1024 {
        format!("{:.0} MB", kb as f64 / 1024.0)
    } else {
        format!("{kb} KB")
    }
}

pub fn format_cpu(percent: f32) -> String {
    if percent < 0.05 {
        "0%".to_string()
    } else if percent < 10.0 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

fn read_cpu_totals() -> (u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/stat") else {
        return (0, 0);
    };
    parse_cpu_totals(&text)
}

fn parse_cpu_totals(text: &str) -> (u64, u64) {
    let Some(first) = text.lines().next() else {
        return (0, 0);
    };
    let mut parts = first.split_whitespace();
    if parts.next() != Some("cpu") {
        return (0, 0);
    }
    let nums: Vec<u64> = parts.filter_map(|p| p.parse().ok()).collect();
    if nums.len() < 4 {
        return (0, 0);
    }
    let total: u64 = nums.iter().sum();
    let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
    (total, idle)
}

fn read_mem_info() -> (u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        return (0, 0);
    };
    parse_mem_info(&text)
}

fn parse_mem_info(text: &str) -> (u64, u64) {
    let mut total = 0u64;
    let mut available = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            available = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
    }
    (total, total.saturating_sub(available))
}

fn read_procs(root: &Path) -> Vec<ProcInfo> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut procs = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Ok(pid) = name_str.parse::<u32>() else {
            continue;
        };
        if let Some(info) = read_one_proc(&entry.path(), pid) {
            procs.push(info);
        }
    }
    procs
}

fn read_one_proc(dir: &Path, pid: u32) -> Option<ProcInfo> {
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    let (comm, state, ppid, cpu_ticks) = parse_proc_stat(&stat)?;
    let status = fs::read_to_string(dir.join("status")).unwrap_or_default();
    let (uid, rss_kb, threads) = parse_proc_status(&status);
    let command = fs::read(dir.join("cmdline"))
        .ok()
        .map(|bytes| {
            bytes
                .split(|&b| b == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();

    Some(ProcInfo {
        pid,
        ppid,
        uid,
        name: comm,
        command,
        state,
        rss_kb,
        cpu_ticks,
        threads,
    })
}

/// Parses `/proc/<pid>/stat`, handling comm names that contain spaces or parentheses.
fn parse_proc_stat(stat: &str) -> Option<(String, char, u32, u64)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = stat[open + 1..close].to_string();
    let rest = stat.get(close + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] = state (field 3)
    // fields[1] = ppid (field 4)
    // fields[11] = utime (field 14)
    // fields[12] = stime (field 15)
    let state = fields.first()?.chars().next().unwrap_or('?');
    let ppid = fields.get(1)?.parse::<u32>().ok()?;
    let utime = fields.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let stime = fields.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    Some((comm, state, ppid, utime.saturating_add(stime)))
}

fn parse_proc_status(status: &str) -> (u32, u64, u32) {
    let mut uid = 0u32;
    let mut rss_kb = 0u64;
    let mut threads = 1u32;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            uid = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(1);
        }
    }
    (uid, rss_kb, threads)
}

fn read_wayfire_windows() -> Vec<WindowOwner> {
    let mut wf = Wayfire::default();
    let Some(views) = wf.call("window-rules/list-views", object([])) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for view in views.list() {
        if view.text("role") != "toplevel" || !view.flag("mapped", true) {
            continue;
        }
        let pid = view.number("pid").unwrap_or(0.0) as u32;
        if pid == 0 {
            continue;
        }
        out.push(WindowOwner {
            pid,
            app_id: view.text("app-id").to_string(),
            title: view.text("title").to_string(),
        });
    }
    out
}

fn is_protected(proc_info: &ProcInfo, my_pid: u32) -> bool {
    if proc_info.pid <= 1 || proc_info.pid == my_pid {
        return true;
    }
    PROTECTED_COMMS.contains(&proc_info.name.as_str())
}

fn state_hint(state: char) -> &'static str {
    match state {
        'Z' => "Zombie",
        'T' | 't' => "Stopped",
        'D' => "Unresponsive (disk)",
        _ => "",
    }
}

fn friendly_name(app_id: &str, title: &str, comm: &str) -> String {
    let id_lower = app_id.to_lowercase();
    let mapped = match id_lower.as_str() {
        "brave-browser" | "brave" => Some("Brave"),
        "firefox" | "org.mozilla.firefox" => Some("Firefox"),
        "chromium" => Some("Chromium"),
        "google-chrome" => Some("Chrome"),
        "foot" => Some("Terminal"),
        "com.ashlar.terminal" | "ashlar-terminal" => Some("Terminal"),
        "com.ashlar.files" | "ashlar-files" => Some("Files"),
        "com.ashlar.pictures" | "ashlar-pictures" => Some("Pictures"),
        "com.ashlar.player" | "ashlar-player" => Some("Player"),
        "com.ashlar.settings" | "ashlar-settings" => Some("Settings"),
        "com.ashlar.store" | "ashlar-store" => Some("App Store"),
        "com.ashlar.link" | "ashlar-link" => Some("Ashlar Link"),
        "com.ashlar.tasks" | "ashlar-tasks" => Some("Task Manager"),
        "org.xfce.thunar" | "thunar" => Some("Thunar"),
        _ => None,
    };
    if let Some(name) = mapped {
        return name.to_string();
    }
    if !app_id.is_empty() {
        let short = app_id.rsplit('.').next().unwrap_or(app_id);
        let short = short.strip_prefix("ashlar-").unwrap_or(short);
        if !short.is_empty() {
            return capitalize(short);
        }
    }
    if !title.is_empty() {
        return title.chars().take(40).collect();
    }
    comm.to_string()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn collect_descendants(root_pid: u32, children_map: &HashMap<u32, Vec<u32>>, by_pid: &HashMap<u32, &ProcInfo>, my_uid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![root_pid];
    let mut visited = HashSet::new();
    while let Some(pid) = stack.pop() {
        if !visited.insert(pid) {
            continue;
        }
        let Some(info) = by_pid.get(&pid) else {
            continue;
        };
        if info.uid != my_uid && my_uid != 0 {
            continue;
        }
        out.push(pid);
        if let Some(kids) = children_map.get(&pid) {
            for &kid in kids {
                stack.push(kid);
            }
        }
    }
    out
}

fn build_app_entries(
    procs: &[ProcInfo],
    windows: &[WindowOwner],
    proc_cpu: &HashMap<u32, f32>,
    my_uid: u32,
    my_pid: u32,
) -> Vec<TaskEntry> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        children_map.entry(p.ppid).or_default().push(p.pid);
    }

    let mut entries = Vec::new();
    let mut seen_pids = HashSet::new();

    // Group open windows by root app PID (if multiple windows share the same PID, show one entry).
    let mut window_groups: HashMap<u32, Vec<&WindowOwner>> = HashMap::new();
    for win in windows {
        window_groups.entry(win.pid).or_default().push(win);
    }

    for (&pid, wins) in &window_groups {
        let Some(info) = by_pid.get(&pid) else {
            continue;
        };
        if info.pid == my_pid {
            continue;
        }
        let group_pids = collect_descendants(pid, &children_map, &by_pid, my_uid);
        let mut cpu = 0.0f32;
        let mut mem = 0u64;
        let mut hint = state_hint(info.state);
        for &gpid in &group_pids {
            seen_pids.insert(gpid);
            if let Some(&c) = proc_cpu.get(&gpid) {
                cpu += c;
            }
            if let Some(p) = by_pid.get(&gpid) {
                mem = mem.saturating_add(p.rss_kb);
                if hint.is_empty() {
                    hint = state_hint(p.state);
                }
            }
        }
        let first = wins[0];
        let name = friendly_name(&first.app_id, &first.title, &info.name);
        let detail = if group_pids.len() > 1 {
            format!("PID {} · {} processes", pid, group_pids.len())
        } else if !first.title.is_empty() && first.title != name {
            format!("PID {} · {}", pid, first.title.chars().take(48).collect::<String>())
        } else {
            format!("PID {pid}")
        };
        entries.push(TaskEntry {
            key: format!("app:{pid}"),
            name,
            detail,
            pids: group_pids,
            main_pid: pid,
            cpu_percent: cpu.clamp(0.0, 100.0),
            mem_kb: mem,
            is_app: true,
            is_mine: info.uid == my_uid,
            is_protected: is_protected(info, my_pid),
            state_hint: hint,
        });
    }

    // If Wayfire IPC didn't return windows (or for hung apps without a mapped window),
    // include notable user processes that use meaningful memory (> 20 MB) or are stopped/zombie.
    for info in procs {
        if info.uid != my_uid || info.pid == my_pid || seen_pids.contains(&info.pid) {
            continue;
        }
        if is_protected(info, my_pid) || info.name.starts_with("ashlar-") {
            continue;
        }
        let notable = if windows.is_empty() {
            info.rss_kb >= 20 * 1024
        } else {
            matches!(info.state, 'Z' | 'T' | 't' | 'D')
        };
        if !notable {
            continue;
        }
        let hint = state_hint(info.state);
        let detail = if hint.is_empty() {
            format!("PID {}", info.pid)
        } else {
            format!("PID {} · {hint}", info.pid)
        };
        entries.push(TaskEntry {
            key: format!("proc:{}", info.pid),
            name: info.name.clone(),
            detail,
            pids: vec![info.pid],
            main_pid: info.pid,
            cpu_percent: proc_cpu.get(&info.pid).copied().unwrap_or(0.0),
            mem_kb: info.rss_kb,
            is_app: false,
            is_mine: true,
            is_protected: false,
            state_hint: hint,
        });
    }

    entries
}

fn build_process_entries(
    procs: &[ProcInfo],
    windows: &[WindowOwner],
    proc_cpu: &HashMap<u32, f32>,
    my_uid: u32,
    my_pid: u32,
) -> Vec<TaskEntry> {
    let window_by_pid: HashMap<u32, &WindowOwner> = windows.iter().map(|w| (w.pid, w)).collect();
    procs
        .iter()
        .filter(|p| p.uid == my_uid || my_uid == 0)
        .map(|p| {
            let win = window_by_pid.get(&p.pid).copied();
            let name = match win {
                Some(w) => friendly_name(&w.app_id, &w.title, &p.name),
                None => p.name.clone(),
            };
            let hint = state_hint(p.state);
            let mut detail = format!("PID {}", p.pid);
            if p.threads > 1 {
                detail.push_str(&format!(" · {} threads", p.threads));
            }
            if !hint.is_empty() {
                detail.push_str(&format!(" · {hint}"));
            } else if is_protected(p, my_pid) {
                detail.push_str(" · System");
            }
            TaskEntry {
                key: format!("proc:{}", p.pid),
                name,
                detail,
                pids: vec![p.pid],
                main_pid: p.pid,
                cpu_percent: proc_cpu.get(&p.pid).copied().unwrap_or(0.0),
                mem_kb: p.rss_kb,
                is_app: win.is_some(),
                is_mine: p.uid == my_uid,
                is_protected: is_protected(p, my_pid),
                state_hint: hint,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_with_spaces_and_parens() {
        let line = "1234 (Web Content (1)) S 42 1234 1234 0 -1 4194304 10 0 0 0 150 25 0 0 20 0 8 0 100 0 0";
        let (comm, state, ppid, ticks) = parse_proc_stat(line).expect("parse stat");
        assert_eq!(comm, "Web Content (1)");
        assert_eq!(state, 'S');
        assert_eq!(ppid, 42);
        assert_eq!(ticks, 175);
    }

    #[test]
    fn parses_cpu_and_mem_totals() {
        let cpu = "cpu  100 20 30 800 50 0 0 0 0 0\ncpu0 50 10 15 400 25 0 0 0 0 0\n";
        assert_eq!(parse_cpu_totals(cpu), (1000, 850));

        let mem = "MemTotal:       8000000 kB\nMemFree:        1000000 kB\nMemAvailable:   3000000 kB\n";
        assert_eq!(parse_mem_info(mem), (8000000, 5000000));
    }

    #[test]
    fn formats_memory_and_cpu() {
        assert_eq!(format_memory(512), "512 KB");
        assert_eq!(format_memory(128 * 1024), "128 MB");
        assert_eq!(format_memory(2 * 1024 * 1024 + 512 * 1024), "2.5 GB");
        assert_eq!(format_cpu(0.01), "0%");
        assert_eq!(format_cpu(3.4), "3.4%");
        assert_eq!(format_cpu(42.6), "43%");
    }

    #[test]
    fn groups_window_descendants_for_app_entries() {
        let procs = vec![
            ProcInfo {
                pid: 100,
                ppid: 1,
                uid: 1000,
                name: "brave".into(),
                command: "brave".into(),
                state: 'S',
                rss_kb: 200_000,
                cpu_ticks: 10,
                threads: 4,
            },
            ProcInfo {
                pid: 101,
                ppid: 100,
                uid: 1000,
                name: "brave".into(),
                command: "brave --type=renderer".into(),
                state: 'S',
                rss_kb: 300_000,
                cpu_ticks: 20,
                threads: 6,
            },
            ProcInfo {
                pid: 200,
                ppid: 1,
                uid: 1000,
                name: "stuck".into(),
                command: "stuck".into(),
                state: 'T',
                rss_kb: 10_000,
                cpu_ticks: 0,
                threads: 1,
            },
        ];
        let windows = vec![WindowOwner {
            pid: 100,
            app_id: "brave-browser".into(),
            title: "Example".into(),
        }];
        let cpu = HashMap::from([(100, 1.5), (101, 4.0), (200, 0.0)]);
        let apps = build_app_entries(&procs, &windows, &cpu, 1000, 999);
        assert_eq!(apps.len(), 2);
        let brave = apps.iter().find(|e| e.main_pid == 100).unwrap();
        assert_eq!(brave.name, "Brave");
        assert_eq!(brave.mem_kb, 500_000);
        assert_eq!(brave.pids.len(), 2);
        assert!((brave.cpu_percent - 5.5).abs() < 0.01);
        let stuck = apps.iter().find(|e| e.main_pid == 200).unwrap();
        assert_eq!(stuck.state_hint, "Stopped");
    }

    #[test]
    fn refuses_to_signal_pid_1_or_self() {
        let (count, err) = stop_pids(&[0, 1, std::process::id()], Signal::End);
        assert_eq!(count, 0);
        assert!(err.is_none());
    }
}
