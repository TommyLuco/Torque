//! The two embedded C daemons: extraction, start, discovery and stop.
//!
//! They stay C (D1) and are shipped inside the Rust binary (D4). Extraction
//! happens once per version into the user's state directory; a game launch only
//! checks that the file is there.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::namespace;
use crate::paths::{self, Result};

pub const PROXY_COMM: &str = "uinput-ff-proxy";
pub const SIDECAR_COMM: &str = "torque-auto";

static PROXY_BYTES: &[u8] = include_bytes!("../vendor/uinput-ff-proxy");
static SIDECAR_BYTES: &[u8] = include_bytes!("../vendor/torque-auto");

fn install_one(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = dir.join(name);
    // Compare the contents, not just the length: a rebuilt daemon can have
    // exactly the size of the one already extracted, and a length check then
    // kept the old binary running after an upgrade.
    if let Ok(existing) = fs::read(&path) {
        if existing == bytes {
            return Ok(path);
        }
    }
    paths::write_atomic(&path, bytes, 0o755)?;
    Ok(path)
}

/// Write both daemons into `…/torque/bin/<version>/` and return their paths.
pub fn extract() -> Result<(PathBuf, PathBuf)> {
    let dir = paths::daemons_dir()?;
    paths::ensure_dir(&dir)?;
    let proxy = install_one(&dir, PROXY_COMM, PROXY_BYTES)?;
    let sidecar = install_one(&dir, SIDECAR_COMM, SIDECAR_BYTES)?;
    Ok((proxy, sidecar))
}

// ------------------------------------------------------------ process table
fn our_uid() -> u32 {
    unsafe { libc::geteuid() }
}

pub fn comm_of(pid: i32) -> Option<String> {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|text| text.trim().to_string())
}

fn pid_is_ours(pid: i32) -> bool {
    fs::metadata(format!("/proc/{pid}"))
        .map(|meta| meta.uid() == our_uid())
        .unwrap_or(false)
}

pub fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // A zombie still answers kill(pid, 0) until its parent reaps it; for the
    // purposes of "has this game exited" it is gone.
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some((_, rest)) = stat.rsplit_once(')') {
            if rest.trim_start().starts_with('Z') {
                return false;
            }
        }
    }
    // kill(pid, 0) also checks that the PID exists and is signalable.
    unsafe { libc::kill(pid, 0) == 0 || *libc::__errno_location() == libc::EPERM }
}

/// PIDs with an exact `comm`, belonging to this user only (R9).
pub fn pids_named(name: &str) -> Vec<i32> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
            continue;
        };
        if comm_of(pid).as_deref() == Some(name) && pid_is_ours(pid) {
            found.push(pid);
        }
    }
    found.sort_unstable();
    found
}

pub fn pids_with_prefix(prefix: &str) -> Vec<i32> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
            continue;
        };
        if let Some(comm) = comm_of(pid) {
            if comm.starts_with(prefix) && pid_is_ours(pid) {
                found.push(pid);
            }
        }
    }
    found.sort_unstable();
    found
}

pub fn running(name: &str) -> bool {
    !pids_named(name).is_empty()
}

/// True when the process installed a SIGHUP handler.
///
/// A daemon built before live reload existed has no handler and SIGHUP would
/// terminate it, which would drop the virtual wheel mid-game. The kernel knows
/// which signals a process catches, so ask it instead of guessing.
pub fn catches_sighup(pid: i32) -> bool {
    let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return false;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("SigCgt:") {
            return u64::from_str_radix(rest.trim(), 16)
                .map(|mask| mask & 1 != 0)
                .unwrap_or(false);
        }
    }
    false
}

/// Tell both daemons to reload the tuning file. Returns how many were signalled.
pub fn signal_reload() -> usize {
    let mut count = 0;
    for name in [PROXY_COMM, SIDECAR_COMM] {
        for pid in pids_named(name) {
            if catches_sighup(pid) {
                signal(pid, libc::SIGHUP);
                count += 1;
            }
        }
    }
    count
}

fn signal(pid: i32, sig: i32) {
    // Re-check the name and owner immediately before signalling so a recycled
    // PID from another user's process can never be hit.
    if !pid_is_ours(pid) {
        return;
    }
    unsafe {
        libc::kill(pid, sig);
    }
}

/// Terminate one PID only while it still runs the expected program.
pub fn stop_pid(pid: i32, expected_comm: &str, patience: std::time::Duration) {
    if pid <= 0 || comm_of(pid).as_deref() != Some(expected_comm) || !pid_is_ours(pid) {
        return;
    }
    signal(pid, libc::SIGTERM);
    let deadline = std::time::Instant::now() + patience;
    while std::time::Instant::now() < deadline {
        if !pid_alive(pid) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    signal(pid, libc::SIGKILL);
    std::thread::sleep(std::time::Duration::from_millis(100));
}

pub fn read_pid_file(path: &Path) -> Option<i32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<i32>().ok()
}

pub fn stop_pid_file(path: &Path, expected_comm: &str) {
    if let Some(pid) = read_pid_file(path) {
        stop_pid(pid, expected_comm, std::time::Duration::from_secs(5));
    }
    let _ = fs::remove_file(path);
}

pub fn stop_all_named(name: &str) {
    for pid in pids_named(name) {
        stop_pid(pid, name, std::time::Duration::from_secs(5));
    }
}

// ----------------------------------------------------------------- spawning
/// Start a daemon detached, with its output in the user's log directory.
///
/// `private_tmp` is the run directory to bind over /tmp; `None` means the host
/// blocks user namespaces and the daemon uses the legacy shared path.
pub fn spawn(
    binary: &Path,
    envs: &[(String, String)],
    log: &Path,
    private_tmp: Option<&Path>,
) -> Result<i32> {
    paths::ensure_dir(
        log.parent()
            .ok_or_else(|| "log path has no parent".to_string())?,
    )?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log)
        .map_err(|error| format!("cannot open {}: {error}", log.display()))?;
    let stderr = file
        .try_clone()
        .map_err(|error| format!("cannot duplicate log handle: {error}"))?;

    let mut command = Command::new(binary);
    for (key, value) in envs {
        command.env(key, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(stderr));

    if let Some(run_dir) = private_tmp {
        let run_dir = run_dir.to_path_buf();
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                namespace::private_tmp(&run_dir)
            });
        }
    } else {
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = command
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", binary.display()))?;
    let pid = child.id() as i32;
    // Reap the child when it exits without blocking the app. The daemon is
    // setsid'ed, so it survives this process either way.
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(pid)
}
