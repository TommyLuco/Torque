//! Install, integrate and remove the app's own files (R3, R4, R5, R7).

use std::fs;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths::{self, Result};

const ICON: &str = include_str!("../assets/torque.svg");

const UDEV_RULE: &str = "KERNEL==\"uinput\", SUBSYSTEM==\"misc\", OPTIONS+=\"static_node=uinput\", TAG+=\"uaccess\"\n";
const MODULES_FILE: &str = "uinput\n";

fn desktop_entry(binary: &Path) -> String {
    fn escape_exec(path: &Path) -> String {
        let text = path
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        format!("\"{text}\"")
    }
    format!(
        "[Desktop Entry]\n\
         Version=1.0\n\
         Type=Application\n\
         Name=Torque\n\
         GenericName=Force feedback control panel\n\
         Comment=Le Mans Ultimate force feedback bridge and control panel\n\
         Exec={} gui\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Utility;\n\
         Keywords=FFB;force feedback;Le Mans;G29;steering;\n\
         StartupNotify=true\n\
         StartupWMClass=torque\n",
        escape_exec(binary),
        // A theme icon name, not a path: KDE resolves Icon= through the icon
        // theme, so an absolute path renders as a blank icon there. The SVG is
        // installed into hicolor, which both KDE and GTK search.
        paths::BIN_NAME
    )
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Copy this executable into the app directory (the canonical install path).
pub fn install_self() -> Result<PathBuf> {
    let target = paths::installed_binary()?;
    let current = std::env::current_exe()
        .map_err(|error| format!("cannot locate the running executable: {error}"))?;
    if fs::canonicalize(&current).ok() == fs::canonicalize(&target).ok() {
        return Ok(target);
    }
    let bytes = fs::read(&current)
        .map_err(|error| format!("cannot read {}: {error}", current.display()))?;
    paths::write_atomic(&target, &bytes, 0o755)?;
    Ok(target)
}

fn create_symlink(target: &Path, link: &Path) -> Result<()> {
    paths::ensure_dir(link.parent().unwrap_or(Path::new(".")))?;
    match fs::symlink_metadata(link) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(link)
                .map_err(|error| format!("cannot replace {}: {error}", link.display()))?;
        }
        Ok(_) => {
            return Err(format!(
                "{} already exists and is not a Torque symlink; move it away first",
                link.display()
            ))
        }
        Err(_) => {}
    }
    std::os::unix::fs::symlink(target, link)
        .map_err(|error| format!("cannot create {}: {error}", link.display()))
}

/// Desktop/icon caches: refreshed when the tools exist, skipped silently when
/// they do not (R4).
pub fn refresh_caches() {
    let Ok(data) = paths::data_home() else {
        return;
    };
    if let Some(tool) = find_in_path("update-desktop-database") {
        let _ = Command::new(tool)
            .arg(data.join("applications"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    if let Some(tool) = find_in_path("gtk-update-icon-cache") {
        let _ = Command::new(tool)
            .args(["-f", "-t"])
            .arg(data.join("icons/hicolor"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

pub fn uinput_writable() -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok()
}

pub fn uinput_present() -> bool {
    Path::new("/dev/uinput").exists()
}

fn privilege_tool() -> Option<PathBuf> {
    find_in_path("pkexec")
}

fn run_root_script(script: &str) -> Result<()> {
    let Some(tool) = privilege_tool() else {
        return Err("pkexec is not installed".into());
    };
    let status = Command::new(tool)
        .arg("/bin/sh")
        .arg("-c")
        .arg(script)
        .status()
        .map_err(|error| format!("cannot start pkexec: {error}"))?;
    if !status.success() {
        return Err("the privileged step was cancelled or failed".into());
    }
    Ok(())
}

fn ask(question: &str) -> bool {
    if !std::io::stdin().is_terminal() {
        return false;
    }
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Install the udev rule that makes /dev/uinput usable without root.
///
/// The only privileged action in the product, optional and explained in one
/// sentence (R5). `torque` never calls sudo.
pub fn install_udev(assume_yes: bool) -> Result<bool> {
    if uinput_writable() {
        println!("uinput: already usable, no privileged step needed");
        return Ok(false);
    }
    println!(
        "Torque can let your user reach /dev/uinput without root by installing one \
         udev rule; this needs your administrator password."
    );
    if !assume_yes && !ask("Install the uinput access rule?") {
        println!("Skipped. Force feedback needs /dev/uinput to be writable by your user.");
        return Ok(false);
    }
    let tool = privilege_tool();
    if tool.is_none() {
        println!(
            "No privilege tool is available, so nothing was changed. Ask an administrator \
             to add this line to {}:\n{}",
            paths::udev_rule().display(),
            UDEV_RULE.trim_end()
        );
        return Ok(false);
    }
    // Any rule the pre-rename version installed is removed first, so an
    // upgraded machine ends up with one rule rather than two.
    let legacy = paths::legacy_udev_files()
        .iter()
        .map(|path| format!("rm -f {}", path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    let script = format!(
        "{legacy}\n\
         printf '%s\\n' '{rule}' > {udev}\n\
         printf '%s\\n' '{modules}' > {modules_file}\n\
         udevadm control --reload-rules\n\
         udevadm trigger --subsystem-match=misc\n\
         modprobe uinput 2>/dev/null || true\n",
        legacy = legacy,
        rule = UDEV_RULE.trim_end(),
        udev = paths::udev_rule().display(),
        modules = MODULES_FILE.trim_end(),
        modules_file = paths::modules_file().display(),
    );
    run_root_script(&script)?;
    println!("uinput: access rule installed");
    Ok(true)
}

pub fn remove_udev() -> Result<()> {
    let files = std::iter::once(paths::udev_rule())
        .chain(std::iter::once(paths::modules_file()))
        .chain(paths::legacy_udev_files().into_iter())
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    if privilege_tool().is_none() {
        println!("No privilege tool is available; remove these files by hand if they exist: {files}");
        return Ok(());
    }
    let script = format!("rm -f {files}; udevadm control --reload-rules");
    run_root_script(&script)?;
    println!("uinput: access rule removed");
    Ok(())
}

/// Remove what the pre-rename version installed, under that version's own
/// names only: the old command, menu entry, icon and binary. Without this an
/// upgrade shows two copies of the app in the menu, one of them pointing at a
/// binary that is no longer maintained.
fn remove_legacy_install() {
    let Ok(data) = paths::data_home() else {
        return;
    };
    for path in [
        data.join("applications/ffb-lab.desktop"),
        data.join("icons/hicolor/scalable/apps/ffb-lab.svg"),
    ] {
        let _ = fs::remove_file(path);
    }
    if let Ok(bin) = paths::bin_home() {
        let link = bin.join("ffb-lab");
        if fs::symlink_metadata(&link)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            let _ = fs::remove_file(&link);
        }
    }
    let old_app = data.join(paths::LEGACY_DIR_NAME);
    let _ = fs::remove_file(old_app.join("ffb-lab"));
    let _ = fs::remove_dir(&old_app);
}

/// Install the binary, symlink, desktop entry and icon.
pub fn install_files() -> Result<()> {
    paths::ensure_config_dir()?;
    remove_legacy_install();
    let binary = install_self()?;
    let link = paths::symlink()?;
    create_symlink(&binary, &link)?;

    let icon = paths::icon_file()?;
    let desktop = paths::desktop_file()?;
    // These folders are read by the desktop, so every level is public (0755).
    // Creating them through the private-state helper left `scalable` at 0700,
    // and a desktop that cannot traverse it cannot find the icon.
    let data = paths::data_home()?;
    for dir in [
        data.join("applications"),
        data.join("icons"),
        data.join("icons/hicolor"),
        data.join("icons/hicolor/scalable"),
        data.join("icons/hicolor/scalable/apps"),
    ] {
        paths::ensure_public_dir(&dir)?;
    }
    paths::write_atomic(&icon, ICON.as_bytes(), 0o644)?;
    paths::write_atomic(&desktop, desktop_entry(&binary).as_bytes(), 0o644)?;
    refresh_caches();

    println!("Torque installed:");
    println!("  binary   {}", binary.display());
    println!("  command  {}", link.display());
    println!("  menu     {}", desktop.display());
    println!("  icon     {}", icon.display());
    println!("  state    {}", paths::state_dir()?.display());
    println!("  profiles {}", paths::config_dir()?.display());
    Ok(())
}

fn remove_if_ours(path: &Path) {
    if fs::symlink_metadata(path).is_ok() {
        let _ = fs::remove_file(path);
    }
}

/// Remove directories this app created, but only while they are empty.
/// A real desktop has other entries in these folders, and then they stay.
fn prune_empty_dirs() {
    let Ok(data) = paths::data_home() else {
        return;
    };
    let dirs = [
        data.join("icons/hicolor/scalable/apps"),
        data.join("icons/hicolor/scalable"),
        data.join("icons/hicolor"),
        data.join("icons"),
        data.join("applications"),
    ];
    for dir in dirs {
        let _ = fs::remove_dir(&dir);
    }
    // Directories the installer creates on a fresh account, removed only when
    // nothing else lives in them.
    let mut leftovers = Vec::new();
    if let Ok(path) = paths::bin_home() {
        leftovers.push(path);
    }
    if let Ok(path) = paths::data_home() {
        leftovers.push(path);
    }
    if let Ok(path) = paths::state_home() {
        leftovers.push(path);
    }
    if let Ok(home) = paths::home() {
        leftovers.push(home.join(".local"));
    }
    for dir in leftovers {
        let _ = fs::remove_dir(&dir);
    }
}

/// Restore the machine (R7): everything except the user's profiles and tuning.
pub fn uninstall(assume_yes: bool) -> Result<()> {
    println!("Removing Torque, keeping {} (your profiles and tuning).", paths::config_dir()?.display());

    // Stop the bridge first so no daemon is left running from a deleted binary.
    let _ = crate::session::stop();

    match crate::steam::remove(false) {
        Ok(changes) if changes.is_empty() => {}
        Ok(changes) => {
            for change in changes {
                println!("Steam: launch option removed from {}", change.config.display());
            }
        }
        Err(error) => println!("Steam: launch option not removed ({error})"),
    }

    remove_if_ours(&paths::symlink()?);
    remove_if_ours(&paths::desktop_file()?);
    remove_if_ours(&paths::icon_file()?);

    let rule_present = std::iter::once(paths::udev_rule())
        .chain(paths::legacy_udev_files().into_iter())
        .any(|path| path.exists());
    if rule_present {
        if assume_yes || ask("Remove the uinput access rule too?") {
            if let Err(error) = remove_udev() {
                println!("uinput rule: {error}");
            }
        }
    }

    let state = paths::state_dir()?;
    if state.exists() {
        let _ = fs::remove_dir_all(&state);
        println!("Removed {}", state.display());
    }
    remove_if_ours(&paths::installed_binary()?);
    if let Ok(dir) = paths::app_dir() {
        let _ = fs::remove_dir(&dir);
    }
    // Only now can the directories the installer created be empty.
    prune_empty_dirs();
    refresh_caches();
    println!("Done. Your profiles are still in {}", paths::config_dir()?.display());
    Ok(())
}

/// The desktop entry content, exposed for tests.
pub fn desktop_contents() -> Result<String> {
    Ok(desktop_entry(&paths::installed_binary()?))
}

pub fn icon_path() -> Result<PathBuf> {
    paths::icon_file()
}

#[allow(dead_code)]
pub fn permissions_of(path: &Path) -> u32 {
    fs::metadata(path)
        .map(|meta| meta.permissions().mode())
        .unwrap_or(0)
}
