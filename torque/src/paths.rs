//! Every path the app uses, in one place.
//!
//! Rules (R3, R9): the binary and its files live under XDG locations chosen by
//! the installer, never in the source tree; per-user runtime files live in the
//! state directory with 0700 directories and 0600 files, never in a shared
//! world-writable /tmp name.

use std::env;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_NAME: &str = "Torque";
pub const BIN_NAME: &str = "torque";
pub const DATA_DIR_NAME: &str = "torque";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The app shipped as FFB Lab before 1.1. Only the paths it left behind keep
/// that name, so an upgrade finds the user's profiles and can clean up after
/// the old installation.
pub const LEGACY_DIR_NAME: &str = "ffblab";

pub type Error = String;
pub type Result<T> = std::result::Result<T, Error>;

/// The user's home. HOME is always set for an interactive session; a daemon
/// started with a scrubbed environment is the only case that can fail here.
pub fn home() -> Result<PathBuf> {
    match env::var_os("HOME") {
        Some(value) if !value.is_empty() => Ok(PathBuf::from(value)),
        _ => Err("HOME is not set, so the per-user locations cannot be resolved".into()),
    }
}

fn xdg_dir(var: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(value) = env::var_os(var) {
        if !value.is_empty() {
            return Ok(PathBuf::from(value));
        }
    }
    Ok(home()?.join(fallback))
}

pub fn config_home() -> Result<PathBuf> {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

pub fn data_home() -> Result<PathBuf> {
    xdg_dir("XDG_DATA_HOME", ".local/share")
}

pub fn state_home() -> Result<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state")
}

/// `${XDG_BIN_HOME:-~/.local/bin}` - where the stable symlink goes.
pub fn bin_home() -> Result<PathBuf> {
    match env::var_os("XDG_BIN_HOME") {
        Some(value) if !value.is_empty() => Ok(PathBuf::from(value)),
        _ => Ok(home()?.join(".local/bin")),
    }
}

/// Profiles, tuning and panel settings. Unchanged from the Python app (R11).
pub fn config_dir() -> Result<PathBuf> {
    let dir = config_home()?.join(DATA_DIR_NAME);
    migrate_legacy_config(&dir);
    Ok(dir)
}

/// Move a pre-rename config directory into place once.
///
/// A rename must not cost anyone their profiles or tuning, so an existing
/// `~/.config/ffblab` is moved to `~/.config/torque` the first time a path is
/// resolved. A directory that already exists wins: the app never overwrites
/// the new location with older files.
fn migrate_legacy_config(dir: &Path) {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let Ok(home) = config_home() else {
            return;
        };
        let old = home.join(LEGACY_DIR_NAME);
        if dir.exists() || !old.is_dir() {
            return;
        }
        let _ = fs::rename(&old, dir);
    });
}

pub fn profile_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("profiles"))
}

pub fn active_profile_file() -> Result<PathBuf> {
    Ok(config_dir()?.join("active.json"))
}

pub fn settings_file() -> Result<PathBuf> {
    Ok(config_dir()?.join("gui.json"))
}

/// App files: the real binary lives here, next to the icon and desktop entry.
pub fn app_dir() -> Result<PathBuf> {
    Ok(data_home()?.join(DATA_DIR_NAME))
}

pub fn installed_binary() -> Result<PathBuf> {
    Ok(app_dir()?.join(BIN_NAME))
}

/// The binary to launch for a child process (panel restart, relaunch, pulse).
///
/// `current_exe()` points at a deleted inode after an upgrade has replaced the
/// running file (Linux appends " (deleted)" and the path no longer exists), so
/// using it makes the panel's Restart buttons fail only after an upgrade. Use
/// the installed path in that case.
pub fn self_binary() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if exe.exists() {
            return exe;
        }
    }
    installed_binary().unwrap_or_else(|_| PathBuf::from(BIN_NAME))
}

/// The stable command users and the desktop entry call.
pub fn symlink() -> Result<PathBuf> {
    Ok(bin_home()?.join(BIN_NAME))
}

pub fn desktop_file() -> Result<PathBuf> {
    Ok(data_home()?.join("applications").join("torque.desktop"))
}

pub fn icon_file() -> Result<PathBuf> {
    Ok(data_home()?
        .join("icons/hicolor/scalable/apps")
        .join("torque.svg"))
}

pub fn udev_rule() -> &'static Path {
    Path::new("/etc/udev/rules.d/70-torque-uinput.rules")
}

pub fn modules_file() -> &'static Path {
    Path::new("/etc/modules-load.d/torque-uinput.conf")
}

/// Privileged files the pre-rename version installed, removed on install and
/// on uninstall so an upgraded machine carries one rule, not two.
pub fn legacy_udev_files() -> [&'static Path; 2] {
    [
        Path::new("/etc/udev/rules.d/70-ffblab-uinput.rules"),
        Path::new("/etc/modules-load.d/ffblab-uinput.conf"),
    ]
}

/// Per-user state: extracted daemons, logs, pid files, session environment.
pub fn state_dir() -> Result<PathBuf> {
    Ok(state_home()?.join(DATA_DIR_NAME))
}

/// Versioned daemon directory. Extraction happens once per version (D4).
pub fn daemons_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("bin").join(VERSION))
}

pub fn log_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("logs"))
}

pub fn log_file(name: &str) -> Result<PathBuf> {
    Ok(log_dir()?.join(name))
}

pub fn run_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("run"))
}

pub fn pid_file(name: &str) -> Result<PathBuf> {
    Ok(run_dir()?.join(format!("{name}.pid")))
}

/// The profile tuning materialised for the daemons.
pub fn tune_file() -> Result<PathBuf> {
    if let Some(value) = env::var_os("TORQUE_TUNE") {
        if !value.is_empty() {
            return Ok(PathBuf::from(value));
        }
    }
    Ok(config_dir()?.join("tune.conf"))
}

/// Where the proxy publishes the nodes it opened.
///
/// The C proxy is given this path in `TORQUE_SESSION`; its source falls back to
/// `/tmp/torque-uinput.env`. The file FFB Lab 1.0 left in `/tmp` is still read
/// on upgrade, so a game launch works while an old bridge is running. Our path
/// is per-user, so no two users share a session file.
pub fn session_file() -> Result<PathBuf> {
    Ok(run_dir()?.join("torque-uinput.env"))
}

pub fn legacy_session_file() -> PathBuf {
    PathBuf::from("/tmp/ffblab-uinput.env")
}

pub fn settings_local_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("settings"))
}

pub fn ensure_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))
}

/// Directories this app owns and writes to.
pub fn ensure_state_dirs() -> Result<()> {
    ensure_dir(&state_dir()?)?;
    ensure_dir(&log_dir()?)?;
    ensure_dir(&run_dir()?)?;
    Ok(())
}

pub fn ensure_config_dir() -> Result<()> {
    ensure_dir(&config_dir()?)?;
    Ok(())
}

/// Create a shared data directory the way XDG expects it: 0755, not the 0700
/// of private state. Icon and menu-entry folders are read by the desktop, and
/// an existing directory is corrected rather than left private.
pub fn ensure_public_dir(path: &Path) -> Result<()> {
    ensure_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot set permissions on {}: {e}", path.display()))
}

/// Write a file atomically and, when it holds user data, readable by the user
/// only. Used for tune.conf, profiles, settings, pid files and logs.
pub fn write_atomic(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    ensure_dir(parent)?;
    let temporary = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("torque"),
        std::process::id()
    ));
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
            .map_err(|e| format!("cannot write {}: {e}", temporary.display()))?;
        use std::io::Write;
        file.write_all(contents)
            .map_err(|e| format!("cannot write {}: {e}", temporary.display()))?;
        file.sync_all().ok();
    }
    fs::rename(&temporary, path).map_err(|e| {
        let _ = fs::remove_file(&temporary);
        format!("cannot replace {}: {e}", path.display())
    })?;
    Ok(())
}

pub fn write_private(path: &Path, contents: &str) -> Result<()> {
    write_atomic(path, contents.as_bytes(), 0o600)
}

/// True when this process may modify the file's owner's data.
pub fn owned_by_us(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) => meta.uid() == unsafe { libc::geteuid() },
        Err(_) => false,
    }
}

pub fn mode_of(path: &Path) -> Option<u32> {
    fs::metadata(path).ok().map(|meta| meta.permissions().mode())
}

/// Last `count` lines of a log, without loading a huge file twice.
pub fn tail_lines(path: &Path, count: usize) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].iter().map(|line| line.to_string()).collect()
}
