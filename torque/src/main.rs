//! Torque - one multi-call binary.
//!
//! No argument or `gui` opens the panel; `run %command%` is the Steam launch
//! option; the rest are the small commands the installer, the panel and a user
//! at a terminal need.

mod daemon;
mod doctor;
mod game;
mod namespace;
mod paths;
mod profiles;
mod pulse;
mod sandbox;
mod session;
mod setup;
mod steam;
mod tuning;
mod wheels;

#[cfg(feature = "gui")]
mod panel;

use std::path::{Path, PathBuf};

fn main() {
    // Behave like a normal Unix tool when piped into `head`: exit quietly
    // instead of panicking on a closed stdout.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

fn fail(message: impl AsRef<str>) -> i32 {
    eprintln!("Torque: {}", message.as_ref());
    1
}

fn ok(message: impl AsRef<str>) -> i32 {
    println!("{}", message.as_ref());
    0
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

fn run(args: &[String]) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        return open_panel();
    };
    match command {
        "gui" | "panel" => cmd_gui(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "ensure" => cmd_ensure(),
        "launch" => cmd_launch(),
        "relaunch" => cmd_relaunch(&args[1..]),
        "restart" => cmd_restart(),
        "stop" => cmd_stop(&args[1..]),
        "status" => cmd_status(),
        "pulse" => cmd_pulse(&args[1..]),
        "wheels" => cmd_wheels(&args[1..]),
        "profiles" => cmd_profiles(&args[1..]),
        "tune" => cmd_tune(&args[1..]),
        "steam" => cmd_steam(&args[1..]),
        "setup" => cmd_setup(&args[1..]),
        "doctor" => doctor::run(has(args, "--verbose") || has(args, "-v")),
        "uninstall" => cmd_uninstall(&args[1..]),
        "--version" | "-V" | "version" => ok(format!("torque {}", paths::VERSION)),
        "help" | "--help" | "-h" => {
            print_help();
            0
        }
        "__torque-probe-userns" => namespace::probe(),
        other => {
            eprintln!("Torque: unknown command '{other}'");
            print_help();
            2
        }
    }
}

const HELP: &str = concat!(
    "Torque ",
    env!("CARGO_PKG_VERSION"),
    " - force feedback bridge for Le Mans Ultimate\n\n",
    "Usage: torque [command]\n\n",
    "  (none), gui               open the control panel\n",
    "  run %command%             Steam launch option\n",
    "  ensure                    start the bridge only (no game, no panel)\n",
    "  launch                    start the bridge, then LMU through Steam\n",
    "  relaunch                  quit LMU and the bridge, then launch LMU again\n",
    "  restart                   restart the bridge with the saved tuning\n",
    "  stop [--all]              stop the bridge (--all also quits LMU)\n",
    "  status                    what is running and which wheel/profile\n",
    "  pulse [level] [ms]        send a constant force to the wheel\n",
    "  wheels [--json]           detected force-feedback wheels\n",
    "  profiles [list|show <slug>|select <slug>|auto|\n",
    "            import <file>|export [slug] <file>]\n",
    "  tune [--list|--get KEY|--set KEY=VALUE...|--env|--reset]\n",
    "  steam [status|setup [--restart]|remove [--restart]]\n",
    "  setup [--auto] [--udev|--no-udev] [--no-steam] [--restart]\n",
    "                            install menu entry, icon, Steam, uinput rule\n",
    "  doctor [--verbose]        check this machine\n",
    "  uninstall [--yes]         remove the app, keep your profiles\n",
    "  --version\n",
);

fn print_help() {
    print!("{HELP}");
}

fn open_panel() -> i32 {
    #[cfg(feature = "gui")]
    {
        match panel::run() {
            Ok(()) => 0,
            Err(error) => fail(error),
        }
    }
    #[cfg(not(feature = "gui"))]
    {
        fail("this build has no panel; use a subcommand such as 'torque status'")
    }
}

fn cmd_run(args: &[String]) -> i32 {
    let session = match session::ensure(false) {
        Ok(session) => session,
        Err(error) => return fail(error),
    };
    match sandbox::run(args, &session) {
        Ok(()) => 0,
        Err(error) => fail(error),
    }
}

fn cmd_ensure() -> i32 {
    match session::ensure(false) {
        Ok(_) => 0,
        Err(error) => fail(error),
    }
}

/// Open the panel, optionally waiting for a previous panel to exit first.
///
/// `gui --after <pid>` lets the Restart button close the old window before the
/// replacement appears, instead of stacking a second panel on top of it.
fn cmd_gui(args: &[String]) -> i32 {
    if let Some(index) = args.iter().position(|arg| arg == "--after") {
        if let Some(pid) = args.get(index + 1).and_then(|text| text.parse::<i32>().ok()) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while daemon::pid_alive(pid) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    open_panel()
}

fn cmd_stop(args: &[String]) -> i32 {
    let all = has(args, "--all");
    let stopped = if all { session::stop_game() } else { 0 };
    match session::stop() {
        Ok(()) => {
            if all {
                ok(format!("Torque stopped; {stopped} game process(es) closed."))
            } else {
                ok("Torque stopped.")
            }
        }
        Err(error) => fail(error),
    }
}

fn cmd_restart() -> i32 {
    match session::restart() {
        Ok(_) => ok("Torque bridge restarted."),
        Err(error) => fail(error),
    }
}

fn cmd_launch() -> i32 {
    if let Err(error) = session::ensure(false) {
        return fail(error);
    }
    match steam::launch_game() {
        Ok(()) => ok("Torque started; asked Steam to launch Le Mans Ultimate."),
        Err(error) => fail(error),
    }
}

fn cmd_relaunch(args: &[String]) -> i32 {
    let panel = has(args, "--panel");
    let after = args
        .iter()
        .position(|arg| arg == "--after")
        .and_then(|index| args.get(index + 1))
        .cloned();
    let code = relaunch();
    // Restart Everything closes the panel before this process starts working,
    // so bring it back even when a step failed; otherwise the user would be
    // left with no window and no explanation.
    if panel {
        spawn_panel(after.as_deref());
    }
    code
}

fn relaunch() -> i32 {
    let stopped = session::stop_game();
    if session::game_running() {
        return fail("Le Mans Ultimate did not exit; close it and try again");
    }
    if let Err(error) = session::stop() {
        return fail(error);
    }
    if let Err(error) = session::ensure(false) {
        return fail(error);
    }
    match steam::launch_game() {
        Ok(()) => ok(format!(
            "Torque restarted; {stopped} game process(es) closed; asked Steam to launch LMU."
        )),
        Err(error) => fail(error),
    }
}

fn spawn_panel(after: Option<&str>) {
    let exe = paths::self_binary();
    if !exe.exists() {
        return;
    }
    let log = paths::log_file("panel.log").ok();
    let mut command = std::process::Command::new(exe);
    command.arg("gui");
    if let Some(pid) = after {
        command.args(["--after", pid]);
    }
    command.stdin(std::process::Stdio::null());
    match log {
        Some(path) => {
            if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                if let Ok(clone) = file.try_clone() {
                    command.stdout(std::process::Stdio::from(file));
                    command.stderr(std::process::Stdio::from(clone));
                }
            }
        }
        None => {
            command.stdout(std::process::Stdio::null());
            command.stderr(std::process::Stdio::null());
        }
    }
    let _ = command.spawn();
}

fn current_session() -> Option<session::Session> {
    let values = session::read_any_session();
    if values.is_empty() {
        return None;
    }
    Some(session::Session {
        values,
        tune: paths::tune_file().unwrap_or_default(),
        profile_name: String::new(),
        slug: String::new(),
    })
}

fn cmd_status() -> i32 {
    let mut running = false;
    let proxy_pids = daemon::pids_named(daemon::PROXY_COMM);
    if proxy_pids.is_empty() {
        println!("Torque proxy: NOT RUNNING");
    } else {
        running = true;
        println!("Torque proxy: RUNNING (pid {})", proxy_pids[0]);
    }
    let sidecar_pids = daemon::pids_named(daemon::SIDECAR_COMM);
    if sidecar_pids.is_empty() {
        println!("Torque sidecar: not running");
    } else {
        println!("Torque sidecar: RUNNING (pid {})", sidecar_pids[0]);
    }
    if session::game_running() {
        println!("Le Mans Ultimate: RUNNING");
    }
    match current_session() {
        Some(session) => {
            println!("Wheel: {}", session.phys_event());
            println!("Virtual wheel: {}", session.virt_event());
            if !session.virt_name().is_empty() {
                println!("Virtual name: {}", session.virt_name());
            }
            if !session.get("PROFILE").is_empty() {
                println!("Profile: {}", session.get("PROFILE"));
            }
        }
        None => println!("Session: none (the bridge is not running)"),
    }
    match paths::tune_file() {
        Ok(tune) => println!("Tuning: {}", tune.display()),
        Err(error) => println!("Tuning: {error}"),
    }
    if let Ok(link) = paths::symlink() {
        println!("Command: {}", link.display());
    }
    println!(
        "Steam launch option: {}",
        if steam::configured() {
            "configured"
        } else {
            "not configured"
        }
    );
    if current_session().is_some() {
        let log = paths::log_file("uinput.log").unwrap_or_default();
        println!("--- last FFB activity ---");
        for line in paths::tail_lines(&log, 8) {
            println!("{line}");
        }
    }
    if running {
        0
    } else {
        1
    }
}

fn cmd_pulse(args: &[String]) -> i32 {
    let level_text = args.first().map(String::as_str).unwrap_or("0x4000");
    let level = if let Some(hex) = level_text.strip_prefix("0x") {
        match i64::from_str_radix(hex, 16) {
            Ok(value) => value,
            Err(_) => return fail(format!("'{level_text}' is not a level")),
        }
    } else {
        match level_text.parse::<i64>() {
            Ok(value) => value,
            Err(_) => return fail(format!("'{level_text}' is not a level")),
        }
    };
    let ms = args
        .get(1)
        .and_then(|text| text.parse::<u64>().ok())
        .unwrap_or(1500);
    // Drive the physical wheel directly. The virtual wheel only works while
    // the proxy is healthy; a pulse is also the quickest way to tell a dead
    // bridge from a dead wheel, so it must not depend on LMU or the bridge.
    let mut device = String::new();
    if let Some(session) = current_session() {
        let phys = session.phys_event();
        if !phys.is_empty() && Path::new(phys).exists() {
            device = phys.to_string();
        }
    }
    if device.is_empty() {
        if let Ok(phys) = std::env::var("TORQUE_PHYS_EVENT") {
            let phys = phys.trim();
            if !phys.is_empty() && Path::new(phys).exists() {
                device = phys.to_string();
            }
        }
    }
    if device.is_empty() {
        if let Some(wheel) = wheels::preferred(None) {
            device = wheel.event;
        }
    }
    if device.is_empty() {
        return fail("no force-feedback wheel found");
    }
    let level = level.clamp(i16::MIN as i64, i16::MAX as i64) as i16;
    match pulse::send(&device, level, ms) {
        Ok(()) => 0,
        Err(error) => fail(error),
    }
}

fn cmd_wheels(args: &[String]) -> i32 {
    let detected = wheels::detect();
    if has(args, "--json") {
        let list: Vec<serde_json::Value> = detected.iter().map(|wheel| wheel.to_json()).collect();
        println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
        return 0;
    }
    print!("{}", wheels::render_list(&detected));
    let _ = profiles::ensure_presets();
    let (slug, profile) = profiles::resolve(wheels::preferred(Some(&detected)).as_ref());
    println!();
    println!("{}", profiles::describe(&profile, wheels::preferred(Some(&detected)).as_ref()));
    println!("Profile: {slug}");
    0
}

fn cmd_profiles(args: &[String]) -> i32 {
    let _ = profiles::ensure_presets();
    let Some(sub) = args.first().map(String::as_str) else {
        return list_profiles();
    };
    match sub {
        "list" => list_profiles(),
        "select" => {
            let Some(slug) = args.get(1) else {
                return fail("usage: torque profiles select <slug>");
            };
            if profiles::load(slug).is_none() {
                return fail(format!("unknown profile: {slug}"));
            }
            match profiles::set_active(Some(slug)) {
                Ok(()) => ok(format!("profile pinned: {slug}")),
                Err(error) => fail(error),
            }
        }
        "auto" => match profiles::set_active(None) {
            Ok(()) => ok("profile selection: auto"),
            Err(error) => fail(error),
        },
        "show" => {
            let slug = args
                .get(1)
                .map(|slug| slug.to_string())
                .unwrap_or_else(|| profiles::resolve(None).0);
            match profiles::load(&slug) {
                Some(profile) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&profile).unwrap_or_default()
                    );
                    0
                }
                None => fail(format!("unknown profile: {slug}")),
            }
        }
        "import" => {
            let Some(file) = args.get(1) else {
                return fail("usage: torque profiles import <file.json>");
            };
            match profiles::import_file(Path::new(file)) {
                Ok(slug) => {
                    let _ = profiles::set_active(Some(&slug));
                    ok(format!("imported profile: {slug}"))
                }
                Err(error) => fail(error),
            }
        }
        "export" => {
            let (slug, file) = match (args.get(1), args.get(2)) {
                (Some(slug), Some(file)) => (slug.clone(), PathBuf::from(file)),
                (Some(file), None) => (profiles::resolve(None).0, PathBuf::from(file)),
                _ => return fail("usage: torque profiles export [slug] <file.json>"),
            };
            let Some(profile) = profiles::load(&slug) else {
                return fail(format!("unknown profile: {slug}"));
            };
            match profiles::export_file(&profile, &file) {
                Ok(target) => ok(format!("exported to {}", target.display())),
                Err(error) => fail(error),
            }
        }
        other => fail(format!("unknown profiles command '{other}'")),
    }
}

fn list_profiles() -> i32 {
    let pinned = profiles::active_slug();
    println!(
        "Profiles ({}):",
        if pinned.is_some() { "one pinned" } else { "automatic" }
    );
    for slug in profiles::list_slugs() {
        if let Some(profile) = profiles::load(&slug) {
            let marker = if pinned.as_deref() == Some(slug.as_str()) {
                "*"
            } else {
                " "
            };
            println!(" {marker} {slug:<16} {}", profile.name);
        }
    }
    0
}

fn cmd_tune(args: &[String]) -> i32 {
    let path = match paths::tune_file() {
        Ok(path) => path,
        Err(error) => return fail(error),
    };
    let mut values = tuning::read(&path);
    if has(args, "--reset") {
        values = tuning::defaults();
    }
    let mut changed = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {            "--get" => {
                let Some(key) = args.get(index + 1) else {
                    return fail("usage: torque tune --get KEY");
                };
                match tuning::spec(key) {
                    Some(spec) => {
                        println!(
                            "{}={:.3}",
                            spec.key,
                            values.get(spec.key).copied().unwrap_or(spec.default)
                        );
                        return 0;
                    }
                    None => return fail(format!("unknown tuning key: {key}")),
                }
            }
            "--list" => {}
            "--set" => {
                let mut pair_index = index + 1;
                while pair_index < args.len() && !args[pair_index].starts_with("--") {
                    let pair = &args[pair_index];
                    let Some((key, value)) = pair.split_once('=') else {
                        return fail(format!("expected KEY=VALUE, found '{pair}'"));
                    };
                    let Some(spec) = tuning::spec(key.trim()) else {
                        return fail(format!("unknown tuning key: {key}"));
                    };
                    let Ok(number) = value.trim().parse::<f64>() else {
                        return fail(format!("'{value}' is not a number"));
                    };
                    values.insert(spec.key, tuning::clamp(spec, number));
                    changed = true;
                    pair_index += 1;
                }
                index = pair_index;
                continue;
            }
            "--env" => {
                let detected = wheels::detect();
                let wheel = wheels::preferred(Some(&detected));
                let (slug, profile) = profiles::resolve(wheel.as_ref());
                for (key, value) in profiles::env_pairs(&profile, wheel.as_ref(), &slug) {
                    println!("{key}={}", profiles::shell_quote(&value));
                }
                return 0;
            }
            other if other.starts_with("--") => {
                return fail(format!("unknown tune option '{other}'"));
            }
            _ => {}
        }
        index += 1;
    }

    if changed || has(args, "--reset") {
        if let Err(error) = tuning::write(&values, &path) {
            return fail(error);
        }
        let slug = profiles::resolve(None).0;
        if let Err(error) = profiles::save_active_tune(&values, Some(&slug)) {
            return fail(error);
        }
        let signalled = daemon::signal_reload();
        println!("tuning saved ({} daemon(s) reloaded)", signalled);
        return 0;
    }

    for spec in tuning::TUNE_SPECS {
        if spec.toggle {
            continue;
        }
        let value = values.get(spec.key).copied().unwrap_or(spec.default);
        println!(
            "{:<14} {:>10}  {}",
            spec.key,
            tuning::format_value(spec, value),
            spec.label
        );
    }
    0
}

fn cmd_steam(args: &[String]) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        for line in steam::status_lines() {
            println!("{line}");
        }
        return 0;
    };
    match sub {
        "status" => {
            for line in steam::status_lines() {
                println!("{line}");
            }
            0
        }
        "setup" => {
            if has(args, "--check") {
                println!(
                    "Steam launch option: {}",
                    if steam::configured() {
                        "configured"
                    } else {
                        "not configured"
                    }
                );
                return if steam::configured() { 0 } else { 1 };
            }
            match steam::configure(has(args, "--restart")) {
                Ok(changes) => {
                    for change in changes {
                        println!("Torque: Steam launch option installed in {}", change.config.display());
                        if let Some(backup) = change.backup {
                            println!("Torque: backup: {}", backup.display());
                        }
                    }
                    if has(args, "--restart") {
                        println!("Torque: Steam restarted; the next LMU Play click uses the bridge");
                    }
                    0
                }
                Err(error) => fail(error),
            }
        }
        "remove" => match steam::remove(has(args, "--restart")) {
            Ok(changes) => {
                if changes.is_empty() {
                    println!("Steam launch option: nothing to remove");
                }
                for change in changes {
                    println!("Torque: launch option removed from {}", change.config.display());
                }
                0
            }
            Err(error) => fail(error),
        },
        other => fail(format!("unknown steam command '{other}'")),
    }
}

fn cmd_setup(args: &[String]) -> i32 {
    let auto = has(args, "--auto");
    if let Err(error) = setup::install_files() {
        return fail(error);
    }
    if !has(args, "--no-udev") {
        if let Err(error) = setup::install_udev(auto || has(args, "--udev")) {
            eprintln!("Torque: {error}");
        }
    }

    // Steam integration is part of installing (R10). With --auto the app is
    // allowed to close and reopen Steam when it is open, because an installer
    // that stops half way leaves the user pressing Play into nothing.
    if !has(args, "--no-steam") {
        if steam::configs().is_empty() {
            println!("Steam: no user config found yet; start Steam once and run 'torque steam setup'");
        } else {
            match steam::configure(auto || has(args, "--restart")) {
                Ok(changes) => {
                    for change in changes {
                        println!("Steam: launch option installed in {}", change.config.display());
                        if let Some(backup) = change.backup {
                            println!("Steam: backup: {}", backup.display());
                        }
                    }
                }
                Err(error) => println!("Steam: launch option not set ({error})"),
            }
        }
    }

    println!();
    doctor::run(true)
}

fn cmd_uninstall(args: &[String]) -> i32 {
    match setup::uninstall(has(args, "--yes")) {
        Ok(()) => 0,
        Err(error) => fail(error),
    }
}
