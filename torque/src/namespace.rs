//! Unprivileged namespaces and mounts.
//!
//! The game sandbox has to hide the physical wheel, which is done with a private
//! user + mount namespace: no setuid helper, no `bwrap`, no root (D2, R1, R5,
//! R9). The C daemons deliberately stay outside it, because a user namespace
//! loses access to `/proc/<game>/mem` and therefore to telemetry.
//!
//! On a system that blocks unprivileged user namespaces (Ubuntu 24.04 with the
//! AppArmor restriction, for example) `userns_available()` is false and the
//! game runs unsandboxed instead of failing to play.

use std::ffi::CString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

fn cstring(value: &str) -> io::Result<CString> {
    CString::new(value).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul byte"))
}

fn errno(what: &str) -> io::Error {
    io::Error::new(io::Error::last_os_error().kind(), format!("{what}: {}", io::Error::last_os_error()))
}

/// The IDs we had before entering any namespace.
///
/// This has to be read *before* `unshare(CLONE_NEWUSER)`: inside a fresh user
/// namespace without a map, `getuid()` reports the overflow ID (65534), and an
/// unprivileged process may only map its own real ID, so using it would make
/// the map invalid and every mount fail with EPERM.
pub fn real_ids() -> (u32, u32) {
    static IDS: OnceLock<(u32, u32)> = OnceLock::new();
    *IDS.get_or_init(|| unsafe { (libc::getuid(), libc::getgid()) })
}

/// Create a user namespace plus a mount namespace owned by it.
pub fn enter_userns() -> io::Result<()> {
    let (uid, gid) = real_ids();
    let flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNS;
    if unsafe { libc::unshare(flags) } < 0 {
        return Err(errno("unshare(user+mount)"));
    }
    // setgroups must be denied before gid_map when we are not root.
    let _ = fs::write("/proc/self/setgroups", "deny\n");
    fs::write("/proc/self/uid_map", format!("0 {uid} 1\n"))
        .map_err(|error| io::Error::new(error.kind(), format!("uid_map: {error}")))?;
    fs::write("/proc/self/gid_map", format!("0 {gid} 1\n"))
        .map_err(|error| io::Error::new(error.kind(), format!("gid_map: {error}")))?;
    Ok(())
}

pub fn mount(
    source: Option<&str>,
    target: &str,
    fstype: Option<&str>,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> io::Result<()> {
    let source_c = cstring(source.unwrap_or(""))?;
    let target_c = cstring(target)?;
    let fstype_c = cstring(fstype.unwrap_or(""))?;
    let data_c = cstring(data.unwrap_or(""))?;
    let rc = unsafe {
        libc::mount(
            if source.is_some() {
                source_c.as_ptr()
            } else {
                std::ptr::null()
            },
            target_c.as_ptr(),
            if fstype.is_some() {
                fstype_c.as_ptr()
            } else {
                std::ptr::null()
            },
            flags,
            if data.is_some() {
                data_c.as_ptr() as *const libc::c_void
            } else {
                std::ptr::null()
            },
        )
    };
    if rc < 0 {
        return Err(errno(&format!("mount({target})")));
    }
    Ok(())
}

pub fn bind(source: &Path, target: &Path) -> io::Result<()> {
    let source_text = source
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path"))?;
    let target_text = target
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path"))?;
    mount(Some(source_text), target_text, None, libc::MS_BIND, None)
}

/// Mount a tmpfs over `/tmp` and bind the per-user run directory there.
///
/// The C proxy falls back to `/tmp/torque-uinput.env`; inside this namespace
/// that name resolves into the user's own 0700 state directory, so no two users
/// share it.
pub fn private_tmp(run_dir: &Path) -> io::Result<()> {
    enter_userns()?;
    mount(Some(""), "/", None, libc::MS_REC | libc::MS_PRIVATE, None)?;
    mount(
        Some("tmpfs"),
        "/tmp",
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=700,size=8m"),
    )?;
    fs::create_dir_all("/tmp")?;
    bind(run_dir, Path::new("/tmp"))?;
    Ok(())
}

/// True when this host lets us build the private namespaces.
///
/// Probed once per process by re-executing ourselves; a failure is cached so a
/// blocked host does not pay for a fork on every launch.
pub fn userns_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        std::process::Command::new(exe)
            .arg("__torque-probe-userns")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    })
}

/// Implementation of the hidden probe subcommand.
pub fn probe() -> i32 {
    let tmp = std::env::temp_dir();
    match private_tmp_probe(&tmp) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn private_tmp_probe(run_dir: &Path) -> io::Result<()> {
    enter_userns()?;
    fs::create_dir_all(run_dir).ok();
    mount(
        Some("tmpfs"),
        "/tmp",
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=700,size=1m"),
    )?;
    Ok(())
}
