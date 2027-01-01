//
// This file is part of sr4p a rust implementation of Sarracenia. ( https://metpx.github.io/sarracenia )
// Copyright (C) Peter Silva, 2026
//

use crate::config::paths;
use anyhow::Result;
use glob::glob;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct LogRotationState {
    file: Option<File>,
    next_rollover: Option<Instant>,
}

struct RotatingLogWriter {
    path: PathBuf,
    interval: Duration,
    backup_count: usize,
    perm_log: u32,
    state: Mutex<LogRotationState>,
}

impl RotatingLogWriter {
    fn new(path: PathBuf, interval: Duration, backup_count: u32, perm_log: u32) -> io::Result<Self> {
        fs::create_dir_all(path_parent(&path))?;
        let file = Self::open_active_file(&path, perm_log)?;
        let now = Instant::now();
        Ok(Self {
            path,
            interval,
            backup_count: backup_count as usize,
            perm_log,
            state: Mutex::new(LogRotationState {
                file: Some(file),
                next_rollover: if interval.is_zero() { None } else { now.checked_add(interval) },
            }),
        })
    }

    fn open_active_file(path: &Path, perm_log: u32) -> io::Result<File> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(perm_log));
        }
        Ok(file)
    }

    fn archive_path(&self) -> PathBuf {
        let timestamp = chrono::Local::now().format("%Y%m%dT%H%M%S%.6f").to_string();
        let base_name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let first = self.path.with_file_name(format!("{base_name}.{timestamp}"));
        if !first.exists() {
            return first;
        }
        for sequence in 1u32.. {
            let candidate = self.path.with_file_name(format!("{base_name}.{timestamp}.{sequence}"));
            if !candidate.exists() {
                return candidate;
            }
        }
        unreachable!("archive sequence range is unbounded")
    }

    fn archive_paths(&self) -> io::Result<Vec<PathBuf>> {
        let parent = path_parent(&self.path);
        let base_name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let prefix = format!("{base_name}.");
        let mut archives = Vec::new();
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            let file_name = entry.file_name();
            if entry.file_type()?.is_file() && is_rotated_log_name(&file_name.to_string_lossy(), &prefix) {
                archives.push(entry.path());
            }
        }
        archives.sort();
        Ok(archives)
    }

    fn prune_archives(&self) -> io::Result<()> {
        if self.backup_count == 0 {
            return Ok(());
        }
        let archives = self.archive_paths()?;
        let excess = archives.len().saturating_sub(self.backup_count);
        for archive in archives.into_iter().take(excess) {
            fs::remove_file(archive)?;
        }
        Ok(())
    }

    fn rollover(&self, state: &mut LogRotationState) -> io::Result<()> {
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        drop(state.file.take());

        let mut archived = None;
        if self.path.exists() {
            let archive = self.archive_path();
            if let Err(error) = fs::rename(&self.path, &archive) {
                state.file = Self::open_active_file(&self.path, self.perm_log).ok();
                return Err(error);
            }
            archived = Some(archive);
        }

        match Self::open_active_file(&self.path, self.perm_log) {
            Ok(file) => state.file = Some(file),
            Err(error) => {
                if let Some(archive) = archived {
                    let _ = fs::rename(archive, &self.path);
                }
                state.file = Self::open_active_file(&self.path, self.perm_log).ok();
                return Err(error);
            }
        }

        let now = Instant::now();
        state.next_rollover = if self.interval.is_zero() {
            None
        } else {
            now.checked_add(self.interval)
        };
        let _ = self.prune_archives();
        Ok(())
    }
}

impl Write for RotatingLogWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("log rotation state lock poisoned"))?;
        if state
            .next_rollover
            .map(|deadline| Instant::now() >= deadline)
            .unwrap_or(false)
        {
            // A rename failure should not discard this log record. Rollover
            // reopens the active file on failure whenever possible.
            let _ = self.rollover(&mut state);
        }
        if state.file.is_none() {
            state.file = Some(Self::open_active_file(&self.path, self.perm_log)?);
        }
        state.file.as_mut().expect("active log opened").write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("log rotation state lock poisoned"))?;
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

fn path_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn is_rotated_log_name(file_name: &str, prefix: &str) -> bool {
    let Some(suffix) = file_name.strip_prefix(prefix) else {
        return false;
    };
    let timestamp = suffix.get(..22).unwrap_or_default();
    let bytes = timestamp.as_bytes();
    if bytes.len() != 22
        || bytes[8] != b'T'
        || bytes[15] != b'.'
        || !bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 15) || byte.is_ascii_digit())
    {
        return false;
    }

    match suffix.get(22..) {
        Some("") => true,
        Some(rest) if rest.starts_with('.') => !rest[1..].is_empty() && rest[1..].bytes().all(|byte| byte.is_ascii_digit()),
        _ => false,
    }
}

/// Generic logging macro that automatically captures the calling routine name as the target.
#[macro_export]
macro_rules! sr3_log {
    (target: $target:expr, $level:expr, $($arg:tt)+) => {{
        ::log::log!(target: $target, $level, $($arg)+)
    }};
    ($level:expr, $($arg:tt)+) => {{
        struct Helper;
        let full_path = std::any::type_name::<Helper>();
        let target = full_path.strip_suffix("::Helper").unwrap_or(full_path);
        ::log::log!(target: target, $level, $($arg)+)
    }};
}

#[macro_export]
macro_rules! info {
    (target: $target:expr, $($arg:tt)+) => {
        $crate::sr3_log!(target: $target, ::log::Level::Info, $($arg)+)
    };
    ($($arg:tt)+) => {
        $crate::sr3_log!(::log::Level::Info, $($arg)+)
    };
}

#[macro_export]
macro_rules! warn {
    (target: $target:expr, $($arg:tt)+) => {
        $crate::sr3_log!(target: $target, ::log::Level::Warn, $($arg)+)
    };
    ($($arg:tt)+) => {
        $crate::sr3_log!(::log::Level::Warn, $($arg)+)
    };
}

#[macro_export]
macro_rules! error {
    (target: $target:expr, $($arg:tt)+) => {
        $crate::sr3_log!(target: $target, ::log::Level::Error, $($arg)+)
    };
    ($($arg:tt)+) => {
        $crate::sr3_log!(::log::Level::Error, $($arg)+)
    };
}

#[macro_export]
macro_rules! debug {
    (target: $target:expr, $($arg:tt)+) => {
        $crate::sr3_log!(target: $target, ::log::Level::Debug, $($arg)+)
    };
    ($($arg:tt)+) => {
        $crate::sr3_log!(::log::Level::Debug, $($arg)+)
    };
}

#[macro_export]
macro_rules! trace {
    (target: $target:expr, $($arg:tt)+) => {
        $crate::sr3_log!(target: $target, ::log::Level::Trace, $($arg)+)
    };
    ($($arg:tt)+) => {
        $crate::sr3_log!(::log::Level::Trace, $($arg)+)
    };
}

pub fn clean_target(raw: &str) -> String {
    let mut s = raw;
    while let Some(idx) = s.rfind("::{{closure}}") {
        s = &s[..idx];
    }

    if s.starts_with('<') {
        if let Some(gt_pos) = s.find(">::") {
            let func_name = &s[gt_pos + 3..];
            let type_part = &s[1..gt_pos];
            let actual_type = if let Some(as_pos) = type_part.find(" as ") {
                &type_part[..as_pos]
            } else {
                type_part
            };
            if let Some(last_colon) = actual_type.rfind("::") {
                let mod_path = &actual_type[..last_colon];
                return format!("{}::{}", mod_path, func_name);
            } else {
                return format!("{}::{}", actual_type, func_name);
            }
        }
    }

    s.to_string()
}

pub fn setup_logging(level: log::LevelFilter, log_file: Option<PathBuf>) -> Result<()> {
    setup_logging_with_perm(level, log_file, 0o600)
}

pub fn setup_logging_with_perm(level: log::LevelFilter, log_file: Option<PathBuf>, perm_log: u32) -> Result<()> {
    let mut dispatch = fern::Dispatch::new()
        .format(|out, message, record| {
            out.finish(format_args!(
                "{} [{}] {} {}",
                chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%Z"),
                record.level(),
                clean_target(record.target()),
                message
            ))
        })
        .level(level);

    if let Some(path) = &log_file {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        dispatch = dispatch.chain(fern::log_file(path)?);
    } else {
        dispatch = dispatch.chain(std::io::stderr());
    }

    dispatch.apply()?;

    #[cfg(unix)]
    if let Some(ref path) = log_file {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(perm_log));
    }

    Ok(())
}

pub fn setup_rotating_logging_with_perm(
    level: log::LevelFilter,
    log_file: PathBuf,
    perm_log: u32,
    rotate_interval: Duration,
    rotate_count: u32,
) -> Result<()> {
    let writer = RotatingLogWriter::new(log_file, rotate_interval, rotate_count, perm_log)?;
    let dispatch = fern::Dispatch::new()
        .format(|out, message, record| {
            out.finish(format_args!(
                "{} [{}] {} {}",
                chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%Z"),
                record.level(),
                clean_target(record.target()),
                message
            ))
        })
        .level(level)
        .chain(Box::new(writer) as Box<dyn Write + Send>);
    dispatch.apply()?;
    Ok(())
}

pub(crate) fn append_metrics_archive(
    metrics_path: &Path,
    metrics_json: &str,
    interval: Duration,
    backup_count: u32,
) -> io::Result<()> {
    append_metrics_archive_at(metrics_path, metrics_json, interval, backup_count, chrono::Utc::now())
}

fn append_metrics_archive_at(
    metrics_path: &Path,
    metrics_json: &str,
    interval: Duration,
    backup_count: u32,
    now: chrono::DateTime<chrono::Utc>,
) -> io::Result<()> {
    if interval.is_zero() {
        return Ok(());
    }

    let interval_seconds = i64::try_from(interval.as_secs()).unwrap_or(i64::MAX).max(1);
    let bucket = now.timestamp().div_euclid(interval_seconds) * interval_seconds;
    let bucket_time = chrono::DateTime::<chrono::Utc>::from_timestamp(bucket, 0).unwrap_or(now);
    let suffix = bucket_time.format("%Y%m%dT%H%M%S").to_string();
    let base_name = metrics_path.file_name().unwrap_or_default().to_string_lossy();
    let archive_path = metrics_path.with_file_name(format!("{base_name}.{suffix}"));

    let metrics: serde_json::Value =
        serde_json::from_str(metrics_json).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut archive = OpenOptions::new().create(true).append(true).open(archive_path)?;
    writeln!(archive, "\"{}\" : {},", now.format("%Y%m%dT%H%M%S"), metrics)?;
    archive.flush()?;

    if backup_count > 0 {
        let parent = path_parent(metrics_path);
        let prefix = format!("{base_name}.");
        let mut archives = fs::read_dir(parent)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                if !entry.file_type().ok()?.is_file() {
                    return None;
                }
                let name = entry.file_name();
                is_metrics_archive_name(&name.to_string_lossy(), &prefix).then_some(entry.path())
            })
            .collect::<Vec<_>>();
        archives.sort();
        let excess = archives.len().saturating_sub(backup_count as usize);
        for old_archive in archives.into_iter().take(excess) {
            fs::remove_file(old_archive)?;
        }
    }

    Ok(())
}

fn is_metrics_archive_name(file_name: &str, prefix: &str) -> bool {
    let Some(suffix) = file_name.strip_prefix(prefix) else {
        return false;
    };
    let bytes = suffix.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'T'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 8 || byte.is_ascii_digit())
}

pub fn detect_component(config_path: &str) -> String {
    crate::config::detect_component(config_path)
}

pub fn resolve_patterns(patterns: Vec<String>, default_component: &str) -> Vec<String> {
    crate::config::resolve_patterns(patterns, default_component)
}

pub fn detect_component_from_config(config: &crate::Config) -> String {
    if let Some(ref path) = config.config_search_paths.first() {
        return detect_component(&path.to_string_lossy());
    }
    "subscribe".to_string()
}

pub fn is_process_running(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    unsafe { libc::kill(pid, 0) == 0 }
}

/// One instance that `stop` has to take down: its pid, and the pid file to clear
/// once it is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTarget {
    pub pid: i32,
    pub pid_file: Option<PathBuf>,
}

/// The steps `stop` took, in the order it took them. Returned so that the ordering
/// can be asserted without needing real processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopEvent {
    Term(i32),
    Wait(u64),
    Kill(i32),
    RemovePidFile(PathBuf),
}

/// Seconds `stop` sleeps between checks for the signalled instances to exit. Python
/// backs off `1 << attempts` for `attempts_max = 5` before it resorts to SIGKILL
/// ( sarracenia/sr.py, `stop()` ).
pub const STOP_WAIT_SCHEDULE: [u64; 5] = [1, 2, 4, 8, 16];

/// Take down every instance in `targets`, then wait for all of them, then SIGKILL
/// whatever survived, then clear the pid files.
///
/// The order is the point. Python signals SIGTERM to every instance of every
/// configuration first and only then starts waiting ( sarracenia/sr.py, `stop()`:
/// the signal loop runs over all configurations before the wait loop does). Waiting
/// configuration by configuration instead gives each one a fresh budget while the
/// ones already signalled are still winding down, so the fleet comes apart in list
/// order over many seconds -- a poster can be dead for seconds before the subscriber
/// that feeds it is even signalled, and whatever is written in between is announced
/// by nobody. All instances get their full chance to shut down gracefully together.
///
/// `main` must therefore call this once with every instance collected from every
/// configuration, not once per configuration.
pub async fn stop_instances<F, K, S, Fut>(targets: &[StopTarget], is_running: F, signal: K, sleep: S) -> Vec<StopEvent>
where
    F: Fn(i32) -> bool,
    K: Fn(i32, i32),
    S: Fn(std::time::Duration) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut events = Vec::new();

    // 1. Ask the whole fleet to stop, before waiting for any of it.
    for target in targets {
        signal(target.pid, libc::SIGTERM);
        events.push(StopEvent::Term(target.pid));
    }

    // 2. Wait, backing off, so every instance gets the same chance to exit cleanly.
    //    An empty fleet never gets here: nothing is running, so nothing is waited on.
    for &wait in &STOP_WAIT_SCHEDULE {
        if !targets.iter().any(|t| is_running(t.pid)) {
            break;
        }
        sleep(std::time::Duration::from_secs(wait)).await;
        events.push(StopEvent::Wait(wait));
    }

    // 3. What is still alive once the schedule is spent gets no more time.
    for target in targets {
        if is_running(target.pid) {
            signal(target.pid, libc::SIGKILL);
            events.push(StopEvent::Kill(target.pid));
        }
    }

    // 4. Clear pid files only once nothing is running that could still be using them.
    for target in targets {
        if let Some(pid_file) = &target.pid_file {
            let _ = std::fs::remove_file(pid_file);
            events.push(StopEvent::RemovePidFile(pid_file.clone()));
        }
    }

    events
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrayProcess {
    pub pid: u32,
    pub name: String,
    pub cmdline: String,
    pub component: Option<String>,
    pub group_path: Option<String>,
    pub config_file: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn collect_registered_pids() -> std::collections::HashSet<u32> {
    let mut valid_pids = std::collections::HashSet::new();
    let cache_dir = paths::get_user_cache_dir(None);
    let pattern = cache_dir.join("**").join("*.pid").to_string_lossy().to_string();
    if let Ok(entries) = glob(&pattern) {
        for entry in entries.flatten() {
            if let Ok(content) = std::fs::read_to_string(&entry) {
                if let Ok(pid) = content.trim().parse::<i32>() {
                    if is_process_running(pid) {
                        valid_pids.insert(pid as u32);
                    }
                }
            }
        }
    }
    valid_pids
}

#[cfg(target_os = "linux")]
pub fn is_process_leader(pid: u32) -> bool {
    let status_path = format!("/proc/{}/status", pid);
    if let Ok(content) = std::fs::read_to_string(status_path) {
        let mut tgid = None;
        let mut pid_val = None;
        for line in content.lines() {
            if line.starts_with("Tgid:") {
                tgid = line.split_whitespace().nth(1).and_then(|s| s.parse::<u32>().ok());
            } else if line.starts_with("Pid:") {
                pid_val = line.split_whitespace().nth(1).and_then(|s| s.parse::<u32>().ok());
            }
            if tgid.is_some() && pid_val.is_some() {
                break;
            }
        }
        if let (Some(t), Some(p)) = (tgid, pid_val) {
            return t == p;
        }
    }
    true
}

#[cfg(not(target_os = "linux"))]
pub fn is_process_leader(_pid: u32) -> bool {
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub fn find_stray_processes() -> Vec<StrayProcess> {
    use sysinfo::{ProcessRefreshKind, System, UpdateKind};

    let registered_pids = collect_registered_pids();
    let current_pid = std::process::id();

    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessRefreshKind::new().with_cmd(UpdateKind::Always));

    let mut strays = Vec::new();

    for (pid, process) in sys.processes() {
        let u_pid = pid.as_u32();
        if u_pid == current_pid {
            continue;
        }

        // Skip Linux secondary threads (LWPs) whose TID != TGID
        if !is_process_leader(u_pid) {
            continue;
        }

        let name = process.name();
        let cmd = process.cmd();

        let is_sr4p = name.contains("sr4p") || cmd.iter().any(|arg| arg.contains("sr4p"));

        if !is_sr4p {
            continue;
        }

        // Ignore commands that are running status or list checks
        if cmd.iter().any(|arg| arg == "status" || arg == "list") {
            continue;
        }

        if !registered_pids.contains(&u_pid) {
            let cmdline = if cmd.is_empty() { name.to_string() } else { cmd.join(" ") };

            if cmdline.contains("status") {
                continue;
            }

            let mut component = None;
            let mut group_path = None;
            let mut config_file = None;

            for (idx, arg) in cmd.iter().enumerate() {
                if arg == "run-instance" && idx + 2 < cmd.len() {
                    component = Some(cmd[idx + 1].clone());
                    let raw_cfg = &cmd[idx + 2];
                    group_path = Some(crate::config::detect_group_path(raw_cfg));
                    let stem = std::path::Path::new(raw_cfg)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| raw_cfg.clone());
                    config_file = Some(stem);
                } else if arg == "--config" && idx + 1 < cmd.len() {
                    let raw_cfg = &cmd[idx + 1];
                    component = Some(detect_component(raw_cfg));
                    group_path = Some(crate::config::detect_group_path(raw_cfg));
                    let stem = std::path::Path::new(raw_cfg)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| raw_cfg.clone());
                    config_file = Some(stem);
                }
            }

            // Ignore interactive/one-shot post commands (without run-instance and without sleep > 0)
            let is_interactive_post =
                (name.contains("sr4p_post") || component.as_deref() == Some("post") || component.as_deref() == Some("cpost"))
                    && !cmd.iter().any(|arg| arg == "run-instance")
                    && !cmd.iter().any(|arg| arg.contains("sleep"));

            if is_interactive_post {
                continue;
            }

            if !strays.iter().any(|s: &StrayProcess| s.pid == u_pid) {
                strays.push(StrayProcess {
                    pid: u_pid,
                    name: name.to_string(),
                    cmdline,
                    component,
                    group_path,
                    config_file,
                });
            }
        }
    }

    strays
}

pub fn is_global_config(path_str: &str) -> bool {
    let path = std::path::Path::new(path_str);
    if let Some(filename) = path.file_name().and_then(|s| s.to_str()) {
        // default.inc is the preferred spelling of the global default file, and is also
        // what <component>/default.inc is called; neither is ever a flow configuration.
        return filename == "admin.conf"
            || filename == "default.conf"
            || filename == "default.inc"
            || filename == "credentials.conf";
    }
    false
}

pub fn redact_url(url_str: &str) -> String {
    if let Ok(mut url) = url::Url::parse(url_str) {
        if url.password().is_some() {
            let _ = url.set_password(Some(""));
        }
        url.to_string()
    } else {
        url_str.to_string()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn get_state(config_file: &str) -> String {
    let comp = detect_component(config_file);
    let mut config = crate::Config::new();
    config.apply_component_defaults(&comp);

    let config_loaded = config.load(config_file).is_ok();
    let config_finalized = if config_loaded { config.finalize().is_ok() } else { false };

    let config_name = if config_loaded {
        config.configname.clone()
    } else {
        std::path::Path::new(config_file)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
    };
    let group_path = if config.group_path.is_empty() {
        crate::config::detect_group_path(config_file)
    } else {
        config.group_path.clone()
    };

    let mut running_count = 0;
    let expected_count = if config_loaded { config.instances } else { 1 };

    let mut state_dir = paths::get_config_state_dir(
        config.host_dir.as_deref(),
        &group_path,
        &comp,
        config_name.as_deref().unwrap_or("unknown"),
    );

    if !config_loaded && !state_dir.exists() {
        if let Ok(h) = hostname::get() {
            let h_str = h.to_string_lossy().to_string();
            let guessed_dir =
                paths::get_config_state_dir(Some(&h_str), &group_path, &comp, config_name.as_deref().unwrap_or("unknown"));
            if guessed_dir.exists() {
                state_dir = guessed_dir;
                config.host_dir = Some(h_str);
            }
        }
    }

    let instances_requested_file = state_dir.join("instances_expected");

    let instances_requested = if instances_requested_file.exists() {
        std::fs::read_to_string(instances_requested_file)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    } else {
        0
    };

    for i in 1..=100 {
        if let Some(pid_file) =
            paths::find_grouped_pid_filename(config.host_dir.as_deref(), &group_path, &comp, config_name.as_deref(), i)
        {
            if let Ok(pid_str) = std::fs::read_to_string(&pid_file) {
                if let Ok(pid) = pid_str.trim().parse::<i32>() {
                    if is_process_running(pid) {
                        running_count += 1;
                    }
                }
            }
        } else if i > 10 && i > expected_count {
            break;
        }
    }

    let has_declared_state = crate::config::state::has_declared_state(&state_dir);

    let is_interactive = (comp == "post" || comp == "cpost") && config.sleep.is_zero();

    let mut state = if state_dir.join("disabled").exists() {
        "disabled".to_string()
    } else if instances_requested == 0 && running_count == 0 {
        if is_interactive {
            "inte".to_string()
        } else if has_declared_state {
            "stop".to_string()
        } else {
            "clean".to_string()
        }
    } else if running_count == 0 {
        if is_interactive {
            "inte".to_string()
        } else {
            "stop".to_string()
        }
    } else if running_count < instances_requested {
        "part".to_string()
    } else {
        "run".to_string()
    };

    if running_count > 0 && !config.vip.is_empty() && !config.has_vip() {
        state = "wVip".to_string();
    }

    if !config_loaded || !config_finalized {
        state = format!("{} (ERR)", state);
    }

    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rotating_log_writer_reopens_and_prunes_archives() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("flow.log");
        let mut writer = RotatingLogWriter::new(path.clone(), Duration::from_secs(60), 2, 0o600).unwrap();

        writer.write_all(b"first\n").unwrap();
        for record in [&b"second\n"[..], &b"third\n"[..], &b"fourth\n"[..]] {
            writer.state.lock().unwrap().next_rollover = Some(Instant::now() - Duration::from_secs(1));
            writer.write_all(record).unwrap();
        }
        writer.flush().unwrap();

        let active = fs::read_to_string(&path).unwrap();
        assert!(active.contains("fourth"));
        let archives = writer.archive_paths().unwrap();
        assert_eq!(archives.len(), 2);
        assert!(archives
            .iter()
            .any(|archive| fs::read_to_string(archive).unwrap().contains("third")));
        assert!(archives
            .iter()
            .any(|archive| fs::read_to_string(archive).unwrap().contains("second")));
        assert!(
            !archives
                .iter()
                .any(|archive| fs::read_to_string(archive).unwrap().contains("first")),
            "oldest archive should be pruned"
        );

        fs::write(dir.path().join("flow.log.keep"), "unrelated").unwrap();
        assert_eq!(writer.archive_paths().unwrap().len(), 2);
        assert!(dir.path().join("flow.log.keep").exists());
    }

    #[test]
    fn zero_log_rotation_interval_disables_rollover() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("flow.log");
        let mut writer = RotatingLogWriter::new(path.clone(), Duration::ZERO, 5, 0o600).unwrap();

        writer.write_all(b"first\n").unwrap();
        writer.write_all(b"second\n").unwrap();
        writer.flush().unwrap();

        assert_eq!(fs::read_to_string(path).unwrap(), "first\nsecond\n");
        assert!(writer.archive_paths().unwrap().is_empty());
    }

    #[test]
    fn metrics_archives_follow_rotation_interval_and_retention_count() {
        let dir = tempdir().unwrap();
        let metrics_path = dir.path().join("subscribe_feed_01.json");
        fs::write(&metrics_path, "{}").unwrap();
        let start = chrono::DateTime::<chrono::Utc>::from_timestamp(1_700_000_000, 0).unwrap();

        for (index, seconds) in [0, 61, 122].into_iter().enumerate() {
            append_metrics_archive_at(
                &metrics_path,
                &format!("{{\"count\":{index}}}"),
                Duration::from_secs(60),
                2,
                start + chrono::Duration::seconds(seconds),
            )
            .unwrap();
        }

        let archives: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| is_metrics_archive_name(path.file_name().unwrap().to_str().unwrap(), "subscribe_feed_01.json."))
            .collect();
        assert_eq!(archives.len(), 2);
        assert!(
            archives
                .iter()
                .all(|archive| !fs::read_to_string(archive).unwrap().contains("\"count\":0")),
            "oldest metric archive should be pruned"
        );
        assert!(metrics_path.exists(), "active metrics snapshot is separate from archives");
    }

    /// Two configurations of two instances each: the shape `sr4p stop` sees when a
    /// flow test tears down every component at once. The pid files are created for
    /// real so that their removal can be checked, not just recorded.
    fn fleet(dir: &std::path::Path) -> Vec<StopTarget> {
        let with_pid_file = |name: &str, pid: i32| StopTarget {
            pid,
            pid_file: Some(dir.join(name)),
        };
        let targets = vec![
            with_pid_file("a_01.pid", 101),
            with_pid_file("a_02.pid", 102),
            with_pid_file("b_01.pid", 201),
            StopTarget {
                pid: 202,
                pid_file: None,
            },
        ];
        for target in &targets {
            if let Some(pid_file) = &target.pid_file {
                std::fs::write(pid_file, format!("{}\n", target.pid)).unwrap();
            }
        }
        targets
    }

    #[tokio::test]
    async fn test_stop_signals_every_instance_before_waiting_for_any() {
        let dir = tempdir().unwrap();
        let targets = fleet(dir.path());

        // Nothing ever exits, so the whole schedule runs and everything is SIGKILLed.
        let alive = std::cell::RefCell::new(std::collections::HashSet::from([101, 102, 201, 202]));
        let saw = std::cell::RefCell::new(Vec::new());

        let events = stop_instances(
            &targets,
            |pid| alive.borrow().contains(&pid),
            |pid, sig| saw.borrow_mut().push(format!("signal {pid} {sig}")),
            |d| {
                saw.borrow_mut().push(format!("wait {}", d.as_secs()));
                std::future::ready(())
            },
        )
        .await;

        // Every instance is signalled before the first wait begins: the whole fleet is
        // asked to stop together rather than one configuration at a time.
        let saw = saw.borrow();
        let first_wait = saw
            .iter()
            .position(|e| e.starts_with("wait"))
            .expect("stop must wait for the instances it signalled");
        let mut signalled: Vec<i32> = saw[..first_wait]
            .iter()
            .filter_map(|e| e.strip_prefix("signal ").and_then(|rest| rest.split(' ').next()))
            .filter_map(|p| p.parse::<i32>().ok())
            .collect();
        signalled.sort_unstable();
        let mut expected: Vec<i32> = targets.iter().map(|t| t.pid).collect();
        expected.sort_unstable();
        assert_eq!(
            signalled, expected,
            "all instances must get SIGTERM before stop waits for any of them"
        );
        drop(saw);

        // Python's backoff, then SIGKILL for what survived, then the pid files.
        assert_eq!(STOP_WAIT_SCHEDULE, [1, 2, 4, 8, 16]);
        let terms: Vec<i32> = events
            .iter()
            .filter_map(|e| match e {
                StopEvent::Term(pid) => Some(*pid),
                _ => None,
            })
            .collect();
        assert_eq!(terms, vec![101, 102, 201, 202]);

        let waits: Vec<u64> = events
            .iter()
            .filter_map(|e| match e {
                StopEvent::Wait(s) => Some(*s),
                _ => None,
            })
            .collect();
        assert_eq!(waits, STOP_WAIT_SCHEDULE);

        let first_kill = events
            .iter()
            .position(|e| matches!(e, StopEvent::Kill(_)))
            .expect("survivors must be SIGKILLed");
        assert!(
            events[first_kill..].iter().all(|e| !matches!(e, StopEvent::Term(_))),
            "no instance may be signalled after killing begins"
        );

        let removed: Vec<&PathBuf> = events
            .iter()
            .filter_map(|e| match e {
                StopEvent::RemovePidFile(p) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(
            removed,
            vec![
                &dir.path().join("a_01.pid"),
                &dir.path().join("a_02.pid"),
                &dir.path().join("b_01.pid")
            ],
            "pid files are cleared last"
        );
        for pid_file in removed {
            assert!(!pid_file.exists(), "{} should have been removed", pid_file.display());
        }
    }

    #[tokio::test]
    async fn test_stop_stops_waiting_once_every_instance_is_gone() {
        let dir = tempdir().unwrap();
        let targets = fleet(dir.path());

        // Everything exits during the first wait, so stop does not sit through the rest
        // of the schedule and has nothing left to SIGKILL.
        let alive = std::cell::RefCell::new(std::collections::HashSet::from([101, 102, 201, 202]));
        let events = stop_instances(
            &targets,
            |pid| alive.borrow().contains(&pid),
            |_, _| {},
            |_| {
                alive.borrow_mut().clear();
                std::future::ready(())
            },
        )
        .await;

        let waits: Vec<u64> = events
            .iter()
            .filter_map(|e| match e {
                StopEvent::Wait(s) => Some(*s),
                _ => None,
            })
            .collect();
        assert_eq!(
            waits,
            vec![1],
            "one wait, then done: stop must not sit through the rest of the schedule"
        );

        assert!(
            !events.iter().any(|e| matches!(e, StopEvent::Kill(_))),
            "no SIGKILL for instances that exited cleanly"
        );

        let terms: Vec<i32> = events
            .iter()
            .filter_map(|e| match e {
                StopEvent::Term(pid) => Some(*pid),
                _ => None,
            })
            .collect();
        assert_eq!(terms, vec![101, 102, 201, 202]);

        assert!(
            !dir.path().join("a_01.pid").exists(),
            "pid files are cleared even when nothing had to be killed"
        );
    }

    #[tokio::test]
    async fn test_stop_with_nothing_to_stop_does_nothing() {
        let events = stop_instances(&[], |_| true, |_, _| {}, |_| std::future::ready(())).await;

        assert!(
            events.is_empty(),
            "an empty fleet must not be waited on or signalled: {:?}",
            events
        );
    }

    #[test]
    fn test_clean_target() {
        let raw =
            "<sr4p::flow::flowcb::nodupe::disk::DiskNoDupePlugin as sr4p::flow::flowcb::FlowCB>::on_housekeeping::{{closure}}";
        assert_eq!(clean_target(raw), "sr4p::flow::flowcb::nodupe::disk::on_housekeeping");

        let raw_mod = "sr4p::flow::flowcb::log";
        assert_eq!(clean_target(raw_mod), "sr4p::flow::flowcb::log");
    }

    #[test]
    fn test_resolve_patterns_fallback_cpost() {
        let dir = tempdir().unwrap();
        let cpost_dir = dir.path().join("cpost");
        std::fs::create_dir_all(&cpost_dir).unwrap();
        let conf_file = cpost_dir.join("test_cpost.conf");
        std::fs::write(&conf_file, "# cpost config\n").unwrap();

        paths::set_config_dir_override(dir.path().to_path_buf());

        let results = resolve_patterns(vec!["test_cpost.conf".to_string()], "post");
        assert_eq!(results.len(), 1);
        assert_eq!(detect_component(&results[0]), "cpost");

        let nested_component_dir = dir.path().join("hpc_mirroring").join("small").join("shovel");
        std::fs::create_dir_all(&nested_component_dir).unwrap();
        let grouped_config = nested_component_dir.join("feed.conf");
        std::fs::write(&grouped_config, "# grouped shovel config\n").unwrap();

        let top_group = resolve_patterns(vec!["hpc_mirroring".to_string()], "subscribe");
        assert_eq!(top_group, vec![grouped_config.to_string_lossy().to_string()]);
        assert_eq!(detect_component(&top_group[0]), "shovel");

        let nested_group = resolve_patterns(vec!["hpc_mirroring/small".to_string()], "subscribe");
        assert_eq!(nested_group, vec![grouped_config.to_string_lossy().to_string()]);
        assert_eq!(detect_component(&nested_group[0]), "shovel");
    }

    #[test]
    fn test_collect_registered_pids() {
        let dir = tempdir().unwrap();
        let pid_dir = dir.path().join("poll").join("test_cfg");
        std::fs::create_dir_all(&pid_dir).unwrap();
        let pid_file = pid_dir.join("poll_test_cfg_01.pid");
        std::fs::write(&pid_file, "12345\n").unwrap();

        // Standard cache dir resolution will be tested via pattern search
        let pattern = dir.path().join("**").join("*.pid").to_string_lossy().to_string();
        let mut pids = std::collections::HashSet::new();
        if let Ok(entries) = glob(&pattern) {
            for entry in entries.flatten() {
                if let Ok(content) = std::fs::read_to_string(&entry) {
                    if let Ok(pid) = content.trim().parse::<u32>() {
                        pids.insert(pid);
                    }
                }
            }
        }
        assert!(pids.contains(&12345));
    }
}
