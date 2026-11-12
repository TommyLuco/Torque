//! `torque doctor`: what works, what does not, and what the user should do.
//!
//! The installer ends with this, so it has to be readable by someone who does
//! not want to debug: one line per check and a short list of next actions.

use std::fs;
use std::path::Path;

use crate::daemon;
use crate::paths;
use crate::profiles;
use crate::setup;
use crate::steam;
use crate::wheels;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

pub struct Report {
    lines: Vec<(Level, String)>,
    actions: Vec<String>,
}

impl Report {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            actions: Vec::new(),
        }
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.lines.push((Level::Ok, text.into()));
    }

    fn warn(&mut self, text: impl Into<String>, action: impl Into<String>) {
        self.lines.push((Level::Warn, text.into()));
        self.actions.push(action.into());
    }

    fn fail(&mut self, text: impl Into<String>, action: impl Into<String>) {
        self.lines.push((Level::Fail, text.into()));
        self.actions.push(action.into());
    }

    pub fn failed(&self) -> bool {
        self.lines.iter().any(|(level, _)| *level == Level::Fail)
    }

    fn print(&self) {
        for (level, text) in &self.lines {
            let tag = match level {
                Level::Ok => "ok  ",
                Level::Warn => "warn",
                Level::Fail => "FAIL",
            };
            println!("[{tag}] {text}");
        }
        println!();
        if self.actions.is_empty() {
            println!("Torque is ready. Open it from the menu, then press Play in Steam.");
        } else {
            println!("What to do next:");
            for action in &self.actions {
                println!("  - {action}");
            }
        }
    }
}

fn module_loaded() -> bool {
    Path::new("/sys/module/uinput").exists()
}

pub fn report(verbose: bool) -> Report {
    let mut report = Report::new();

    report.ok(format!("Torque {}", paths::VERSION));

    // Installation
    let binary = paths::installed_binary();
    match &binary {
        Ok(path) if path.is_file() => report.ok(format!("Installed at {}", path.display())),
        _ => report.warn(
            "Not installed in the app directory yet",
            "run ./install.sh from the downloaded folder",
        ),
    }
    match paths::symlink() {
        Ok(link) if link.exists() => report.ok(format!("Command available at {}", link.display())),
        Ok(link) => {
            let parent = link.parent().map(|path| path.display().to_string()).unwrap_or_default();
            report.warn(
                format!("{} is missing", link.display()),
                format!("run 'torque setup' to create it, and add {parent} to PATH if the command is not found"),
            );
        }
        Err(error) => report.warn(error, "run 'torque setup'"),
    }
    match paths::desktop_file() {
        Ok(desktop) if desktop.is_file() => report.ok("Menu entry installed"),
        Ok(_) => report.warn(
            "Menu entry is missing",
            "run 'torque setup' to add Torque to the app menu",
        ),
        Err(error) => report.warn(error, "run 'torque setup'"),
    }
    match paths::icon_file() {
        Ok(icon) if icon.is_file() => report.ok("Icon installed"),
        _ => report.warn("Icon is missing", "run 'torque setup'"),
    }

    // Host prerequisites
    if setup::uinput_present() {
        if setup::uinput_writable() {
            report.ok("/dev/uinput is present and writable");
        } else {
            report.fail(
                "/dev/uinput is not writable by your user",
                "run 'torque setup' and approve the one password prompt (installs a udev rule)",
            );
        }
    } else {
        report.fail(
            "/dev/uinput is missing",
            "run 'torque setup' and approve the password prompt (loads the uinput module)",
        );
    }
    if module_loaded() {
        report.ok("uinput module is loaded");
    } else {
        report.warn(
            "uinput module is not loaded",
            "run 'torque setup' or ask an administrator for: sudo modprobe uinput",
        );
    }

    if crate::namespace::userns_available() {
        report.ok("Private namespaces work (game sees only the virtual wheel)");
    } else {
        report.warn(
            "This system blocks unprivileged namespaces",
            "the game will see both wheels; ask an administrator to allow unprivileged user namespaces (Ubuntu 24.04 restricts them)",
        );
    }

    // Wheel
    let detected = wheels::detect();
    let wheel = wheels::preferred(Some(&detected));
    match &wheel {
        Some(wheel) => {
            report.ok(format!(
                "Wheel: {} ({}) on {} with driver {}",
                wheel.name,
                wheel.id(),
                wheel.event,
                if wheel.driver.is_empty() {
                    "unknown"
                } else {
                    &wheel.driver
                }
            ));
        }
        None => report.warn(
            "No force-feedback wheel found",
            "connect the wheel and switch it on, then run 'torque doctor' again",
        ),
    }

    // Profiles and tuning
    let _ = profiles::ensure_presets();
    let profile_dir = paths::profile_dir();
    match &profile_dir {
        Ok(dir) if dir.is_dir() => {
            let count = profiles::list_slugs().len();
            if count == 0 {
                report.warn(
                    "No profiles found",
                    "run 'torque profiles' once to seed the shipped profiles",
                );
            } else {
                report.ok(format!("{count} wheel profile(s) in {}", dir.display()));
            }
        }
        _ => report.warn(
            "Profiles folder is missing",
            "run 'torque setup'",
        ),
    }
    match paths::tune_file() {
        Ok(tune) if tune.is_file() => report.ok(format!("Tuning at {}", tune.display())),
        _ => report.warn(
            "No tuning file yet",
            "it is created on the first bridge start",
        ),
    }

    // Steam
    let configs = steam::configs();
    if configs.is_empty() {
        report.warn(
            "Steam was not found",
            "start Steam once, then run 'torque steam setup'",
        );
    } else if steam::game_installed() {
        report.ok("Le Mans Ultimate found in a Steam library");
    } else {
        report.warn(
            "Le Mans Ultimate is not installed in a library Steam can see",
            "install it in Steam, or ignore this if you play on another machine",
        );
    }
    if steam::configured() {
        report.ok("Steam launch option is set");
    } else if !configs.is_empty() {
        report.fail(
            "Steam launch option is not set",
            "close Steam and run 'torque steam setup' (or press 'Set up Steam' in Torque)",
        );
    }

    // Bridge
    if daemon::running(daemon::PROXY_COMM) {
        report.ok("Bridge is running");
    } else if verbose {
        report.ok("Bridge is stopped (it starts with the game)");
    }
    if daemon::running("steam") {
        report.ok("Steam is running");
    }

    let _ = fs::metadata("/proc/bus/input/devices");
    report
}

pub fn run(verbose: bool) -> i32 {
    let report = report(verbose);
    report.print();
    if report.failed() {
        1
    } else {
        0
    }
}

/// The same report as plain text, for the panel's Doctor window.
pub fn summary_text() -> (String, bool) {
    let report = report(false);
    let mut text = String::new();
    for (level, line) in &report.lines {
        let tag = match level {
            Level::Ok => "ok  ",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        };
        text.push_str(&format!("[{tag}] {line}\n"));
    }
    text.push('\n');
    if report.actions.is_empty() {
        text.push_str("Torque is ready. Open it from the menu, then press Play in Steam.");
    } else {
        text.push_str("What to do next:\n");
        for action in &report.actions {
            text.push_str(&format!("  - {action}\n"));
        }
    }
    (text, report.failed())
}
