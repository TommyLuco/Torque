//! The game sandbox: run Proton with only the virtual wheel visible.
//!
//! This replaces the 1.0 `bwrap` launcher. Every node comes from the running
//! bridge's session file, so no wheel is compiled in.

use std::fs;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::namespace;
use crate::paths::Result;
use crate::session::Session;

fn create_mount_target(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .open(path)
        .map(|_| ())
}

/// A device node held open across the tmpfs mount.
///
/// The node's path stops existing the moment a tmpfs covers /dev/input, so it
/// cannot be the bind source afterwards. The open descriptor still refers to
/// the real node, and `/proc/self/fd/<n>` is a valid source for a bind mount.
struct Node {
    fd: OwnedFd,
    path: PathBuf,
}

/// Hold a node open, or say nothing when it is not ours to use.
///
/// Desktops give the seat user an ACL on their own devices only; the keyboard,
/// touchpad and other seats' nodes fail with EACCES. They could not be used by
/// this user anyway, so skipping them silently is both correct and keeps the
/// Steam log readable.
fn collect_node(path: &Path, nodes: &mut Vec<Node>) -> bool {
    match fs::File::open(path) {
        Ok(file) => {
            nodes.push(Node {
                fd: OwnedFd::from(file),
                path: path.to_path_buf(),
            });
            true
        }
        Err(_) => false,
    }
}

fn bind_open_node(node: &Node) {
    let Some(target) = node.path.to_str() else {
        return;
    };
    let source = format!("/proc/self/fd/{}", node.fd.as_raw_fd());
    if let Err(error) = create_mount_target(&node.path).and_then(|_| {
        namespace::mount(Some(&source), target, None, libc::MS_BIND, None)
    }) {
        eprintln!("Torque: could not expose {}: {error}", node.path.display());
    }
}

/// Hide the physical wheel's evdev node and expose the virtual one.
fn overlay_dev_input(session: &Session) -> std::io::Result<()> {
    let input = Path::new("/dev/input");
    let mut entries: Vec<PathBuf> = Vec::new();
    if let Ok(read) = fs::read_dir(input) {
        for entry in read.flatten() {
            entries.push(entry.path());
        }
    }

    let phys = session.phys_event().to_string();
    let virt = session.virt_event().to_string();
    let hide: Vec<String> = session
        .get("PHYS_HIDE")
        .split_whitespace()
        .map(|item| item.to_string())
        .collect();
    let phys_js = session.get("PHYS_JS").to_string();

    let mut nodes: Vec<Node> = Vec::new();
    for path in &entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let text = path.to_string_lossy().to_string();
        if text == phys || hide.iter().any(|hidden| *hidden == text) {
            continue;
        }
        if name.starts_with("event") || name.starts_with("js") || name == "mice"
            || name.starts_with("mouse")
        {
            if !phys_js.is_empty() && text == phys_js {
                continue;
            }
            collect_node(path, &mut nodes);
        }
    }
    // The virtual wheel itself; if this one is not accessible the launch is
    // pointless, so it is the only node worth a warning.
    let virt_path = PathBuf::from(&virt);
    if !nodes.iter().any(|node| node.path == virt_path)
        && !collect_node(&virt_path, &mut nodes)
    {
        eprintln!("Torque: the virtual wheel {virt} is not accessible to this user");
    }

    // Mask the wheel's own HID node so the game cannot bypass the bridge.
    let hidraw = session.get("PHYS_HIDRAW").to_string();
    let null_fd = if !hidraw.is_empty() && Path::new(&hidraw).exists() {
        fs::File::open("/dev/null").ok().map(OwnedFd::from)
    } else {
        None
    };

    fs::create_dir_all(input)?;
    namespace::mount(
        Some("tmpfs"),
        "/dev/input",
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=755,size=1m"),
    )?;

    for node in &nodes {
        bind_open_node(node);
    }
    if let Some(fd) = &null_fd {
        let target = Path::new(&hidraw);
        let Some(target_text) = target.to_str() else {
            return Ok(());
        };
        let source = format!("/proc/self/fd/{}", fd.as_raw_fd());
        let _ = create_mount_target(target)
            .and_then(|_| namespace::mount(Some(&source), target_text, None, libc::MS_BIND, None));
    }
    Ok(())
}

fn exec(argv: &[String]) -> Result<()> {
    if argv.is_empty() {
        return Err("no command to run (Steam passes one after '%command%')".into());
    }
    let error = Command::new(&argv[0]).args(&argv[1..]).exec();
    Err(format!("cannot run {}: {error}", argv[0]))
}

/// Start the given command with the bridge's view of the world.
pub fn run(argv: &[String], session: &Session) -> Result<()> {
    if argv.is_empty() {
        return Err("no command to run (Steam passes one after '%command%')".into());
    }
    if session.virt_event().is_empty() {
        return Err("the bridge has not published a virtual wheel yet".into());
    }

    if !namespace::userns_available() {
        eprintln!(
            "Torque: this system blocks unprivileged namespaces, so the physical wheel \
             cannot be hidden from the game. The bridge is still running."
        );
        return exec(argv);
    }

    if let Err(error) = namespace::enter_userns() {
        eprintln!("Torque: could not enter a private namespace: {error}");
        return exec(argv);
    }
    if let Err(error) = namespace::mount(Some(""), "/", None, libc::MS_REC | libc::MS_PRIVATE, None) {
        eprintln!("Torque: could not make the mount tree private: {error}");
        return exec(argv);
    }
    if let Err(error) = overlay_dev_input(session) {
        eprintln!("Torque: could not build the game's device view: {error}");
    }
    exec(argv)
}
