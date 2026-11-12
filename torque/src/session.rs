//! Session setup: resolve the wheel, materialise the profile and make sure the
//! bridge is running before the game starts.
//!
//! This replaces `torque-ensure.sh` + `torque-sidecar.sh` + `torque-wheels.py --env` and
//! keeps their observable behaviour: idempotent, never starts the panel, prints
//! the profile it picked, and leaves the game nothing but the virtual wheel.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::daemon::{self, PROXY_COMM, SIDECAR_COMM};
use crate::paths::{self, Result};
use crate::profiles::{self, Profile};
use crate::tuning;
use crate::wheels::{self, Wheel};

#[derive(Clone, Debug)]
pub struct Session {
    pub values: HashMap<String, String>,
    pub tune: PathBuf,
    pub profile_name: String,
    pub slug: String,
}

impl Session {
    pub fn get(&self, key: &str) -> &str {
        self.values.get(key).map(String::as_str).unwrap_or("")
    }

    pub fn phys_event(&self) -> &str {
        self.get("PHYS_EVENT")
    }

    pub fn virt_event(&self) -> &str {
        self.get("VIRT_EVENT")
    }

    pub fn virt_name(&self) -> &str {
        self.get("VIRT_NAME")
    }
}

/// Where the proxy's session file lives.
///
/// The daemons run outside a user namespace (they need the game's memory), so
/// they are told this per-user path explicitly; the old shared `/tmp` name is
/// still read as an upgrade fallback.
pub fn session_path() -> PathBuf {
    paths::session_file().unwrap_or_else(|_| paths::legacy_session_file())
}

/// The session in force: ours, or the one a bridge started by the previous
/// version left in the shared location. Reading the old file keeps a game
/// launch working during an upgrade instead of refusing while the old bridge
/// is still running (R11).
pub fn read_any_session() -> HashMap<String, String> {
    let own = read_session(&session_path());
    if own.contains_key("VIRT_EVENT") {
        return own;
    }
    let legacy = read_session(&paths::legacy_session_file());
    if legacy.contains_key("VIRT_EVENT") {
        return legacy;
    }
    own
}

pub fn read_session(path: &std::path::Path) -> HashMap<String, String> {
    let mut values = HashMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return values;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value);
        values.insert(key.trim().to_string(), value.to_string());
    }
    values
}

fn proxy_env(profile: &Profile, wheel: &Wheel, slug: &str) -> Vec<(String, String)> {
    let pairs = profiles::env_pairs(profile, Some(wheel), slug);
    let lookup = |key: &str| {
        pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    vec![
        ("TORQUE_TUNE".into(), lookup("TUNE")),
        ("TORQUE_PROFILE".into(), profile.name.clone()),
        ("TORQUE_PHYS_EVENT".into(), wheel.event.clone()),
        ("TORQUE_PHYS_HIDRAW".into(), wheel.hidraw.clone()),
        ("TORQUE_PHYS_JS".into(), wheel.js.clone()),
        ("TORQUE_PHYS_HIDE".into(), String::new()),
        ("TORQUE_VIRT_NAME".into(), lookup("VIRT_NAME")),
        ("TORQUE_VIRT_VENDOR".into(), lookup("VIRT_VENDOR")),
        ("TORQUE_VIRT_PRODUCT".into(), lookup("VIRT_PRODUCT")),
        ("TORQUE_GAIN_OWNER".into(), lookup("GAIN_OWNER")),
        ("TORQUE_SPEED_COMP".into(), lookup("SPEED_COMP")),
        (
            "TORQUE_SESSION".into(),
            paths::session_file()
                .unwrap_or_else(|_| paths::legacy_session_file())
                .display()
                .to_string(),
        ),
    ]
}

fn sidecar_env(profile: &Profile, wheel: &Wheel, slug: &str) -> Vec<(String, String)> {
    let pairs = profiles::env_pairs(profile, Some(wheel), slug);
    let lookup = |key: &str| {
        pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    // The sidecar runs outside the private-/tmp namespace (see `ensure`), so
    // give it the per-user telemetry and pid paths explicitly instead of the
    // shared /tmp names its reference source falls back to.
    let run = paths::run_dir().unwrap_or_default();
    vec![
        ("TORQUE_TUNE".into(), lookup("TUNE")),
        ("TORQUE_AUTO_EVENT".into(), wheel.event.clone()),
        ("TORQUE_AUTOCENTER_MODE".into(), lookup("AUTOCENTER_MODE")),
        ("TORQUE_TEXTURES".into(), lookup("TEXTURES")),
        ("TORQUE_AC_SIGN".into(), lookup("AC_SIGN")),
        ("TORQUE_GAIN_OWNER".into(), lookup("GAIN_OWNER")),
        ("TORQUE_HARDWARE_AUTOCENTER".into(), lookup("HARDWARE_AUTOCENTER")),
        (
            "TORQUE_TELEM".into(),
            run.join("torque-telem").display().to_string(),
        ),
        (
            "TORQUE_PIDFILE".into(),
            run.join("torque-sidecar.pid").display().to_string(),
        ),
    ]
}

fn tail(path: &std::path::Path, lines: usize) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

/// Make the bridge available. Idempotent and safe while the game runs.
pub fn ensure(quiet: bool) -> Result<Session> {
    paths::ensure_state_dirs()?;
    paths::ensure_config_dir().ok();
    profiles::ensure_presets()?;

    if !std::path::Path::new("/dev/uinput").exists() {
        return Err("/dev/uinput is missing: load the uinput module (sudo modprobe uinput) \
                    or run 'torque setup'"
            .into());
    }

    let detected = wheels::detect();
    let wheel = wheels::preferred(Some(&detected))
        .ok_or("could not resolve a wheel and profile (is the wheel connected?)")?;
    let (slug, profile) = profiles::resolve(Some(&wheel));
    let tune = profiles::materialise(&profile)?;

    // Point LMU at the wheel the game will actually see. This is a no-op for a
    // machine without the game, and it is skipped while LMU runs (D7).
    match crate::game::patch_lmu(&profile) {
        Ok(Some(path)) if !quiet => {
            println!("Torque: game profile updated in {}", path.display());
        }
        Ok(_) => {}
        Err(error) => eprintln!("Torque: game profile: {error}"),
    }

    if !quiet {
        println!(
            "Torque: profile '{}' on {} ({} driver)",
            profile.name,
            wheel.event,
            if wheel.driver.is_empty() {
                "unknown"
            } else {
                &wheel.driver
            }
        );
    }

    let session_path = session_path();

    if !daemon::running(PROXY_COMM) {
        let _ = fs::remove_file(&session_path);
        let _ = fs::remove_file(paths::legacy_session_file());
        let (proxy, _) = daemon::extract()?;
        if !quiet {
            println!("Torque: starting proxy");
        }
        let envs = proxy_env(&profile, &wheel, &slug);
        let log = paths::log_file("uinput.log")?;
        // Outside the user namespace: the proxy also reads the game's memory
        // for speed compensation, which /proc refuses across one. Its session
        // path is passed in TORQUE_SESSION.
        let pid = daemon::spawn(&proxy, &envs, &log, None)?;
        let _ = paths::write_private(
            &paths::pid_file(PROXY_COMM)?,
            &format!("{pid}\n"),
        );

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if !daemon::pid_alive(pid) {
                return Err(format!(
                    "proxy exited during startup:\n{}",
                    tail(&log, 20)
                ));
            }
            if session_path.exists() {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "proxy did not create {}:\n{}",
                    session_path.display(),
                    tail(&log, 20)
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    } else if !session_path.exists() && !paths::legacy_session_file().exists() {
        return Err("the proxy is running but its session file is missing; stop it first with \
                    'torque stop'"
            .into());
    }

    let needs_sidecar = profile.backend.periodic == "synthetic"
        || profile.backend.autocenter == "software";
    if needs_sidecar {
        if !daemon::running(SIDECAR_COMM) {
            let (_, sidecar) = daemon::extract()?;
            if !quiet {
                println!("Torque: starting sidecar");
            }
            let envs = sidecar_env(&profile, &wheel, &slug);
            let log = paths::log_file("auto.log")?;
            // Deliberately outside the user namespace: /proc/<LMU>/mem is
            // refused across one, which would leave telemetry stale and the
            // auto-center (and every synthetic channel) silently at zero.
            // Per-user paths come in through TORQUE_TELEM/TORQUE_PIDFILE.
            let pid = daemon::spawn(&sidecar, &envs, &log, None)?;
            let _ = paths::write_private(
                &paths::pid_file(SIDECAR_COMM)?,
                &format!("{pid}\n"),
            );
            std::thread::sleep(Duration::from_millis(200));
            if !daemon::pid_alive(pid) {
                return Err(format!(
                    "sidecar failed to start:\n{}",
                    tail(&log, 20)
                ));
            }
        }
    } else {
        stop_sidecar();
    }

    if !daemon::running(PROXY_COMM) {
        return Err("Torque: proxy is not running".into());
    }
    if needs_sidecar && !daemon::running(SIDECAR_COMM) {
        return Err("Torque: sidecar is not running".into());
    }

    let values = read_any_session();
    if !values.contains_key("VIRT_EVENT") {
        return Err("Torque: session file is missing the virtual wheel".into());
    }
    if !quiet {
        println!(
            "Torque: bridge ready on {}",
            values
                .get("VIRT_EVENT")
                .map(String::as_str)
                .unwrap_or("unknown")
        );
    }
    Ok(Session {
        values,
        tune,
        profile_name: profile.name,
        slug,
    })
}

pub fn stop_sidecar() {
    daemon::stop_pid_file(&paths::pid_file(SIDECAR_COMM).unwrap_or_default(), SIDECAR_COMM);
    daemon::stop_all_named(SIDECAR_COMM);
}

/// Stop the bridge. Never signals a process that is not ours (R9).
pub fn stop() -> Result<()> {
    let sidecar_pidfile = paths::pid_file(SIDECAR_COMM)?;
    let proxy_pidfile = paths::pid_file(PROXY_COMM)?;
    daemon::stop_pid_file(&sidecar_pidfile, SIDECAR_COMM);
    daemon::stop_all_named(SIDECAR_COMM);
    daemon::stop_pid_file(&proxy_pidfile, PROXY_COMM);
    daemon::stop_all_named(PROXY_COMM);
    let _ = fs::remove_file(paths::session_file()?);
    let _ = fs::remove_file(paths::legacy_session_file());
    let _ = fs::remove_file(&sidecar_pidfile);
    let _ = fs::remove_file(&proxy_pidfile);
    Ok(())
}

/// Restart the bridge with the saved tuning.
pub fn restart() -> Result<Session> {
    stop()?;
    ensure(false)
}

pub fn tune_values(session: &Session) -> tuning::Values {
    tuning::read(&session.tune)
}

/// Read the newest telemetry snapshot the sidecar published.
///
/// `FFBT <seq> t= <mono> speed= <km/h> accel= <m/s2> steer= <raw> valid=<0|1>`
pub fn telemetry(session: &Session) -> Option<Telemetry> {
    let _ = session;
    telemetry_for(None)
}

pub fn telemetry_for(path: Option<&std::path::Path>) -> Option<Telemetry> {
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => paths::run_dir().ok()?.join("torque-telem"),
    };
    // The sidecar publishes into /tmp; inside its namespace that is our run dir.
    let text = fs::read_to_string(&path)
        .or_else(|_| fs::read_to_string("/tmp/ffblab-telem"))
        .ok()?;
    let mut telemetry = Telemetry::default();
    for token in text.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        match key {
            "t" => telemetry.monotonic = value.parse().ok()?,
            "speed" => telemetry.speed = value.parse().ok()?,
            "accel" => telemetry.accel = value.parse().ok()?,
            "steer" => telemetry.steer_raw = value.parse().ok()?,
            "valid" => telemetry.valid = value == "1",
            _ => {}
        }
    }
    Some(telemetry)
}

#[derive(Clone, Debug, Default)]
pub struct Telemetry {
    pub monotonic: f64,
    pub speed: f64,
    pub accel: f64,
    pub steer_raw: i32,
    pub valid: bool,
}

/// The game process, if it is running for this user.
pub fn game_pids() -> Vec<i32> {
    daemon::pids_with_prefix(crate::steam::GAME_COMM)
        .into_iter()
        .filter(|pid| daemon::pid_alive(*pid))
        .collect()
}

pub fn game_running() -> bool {
    !game_pids().is_empty()
}

/// Quit LMU and wait for it to go. Returns how many processes were signalled.
/// Only processes running under the game's exact name and this user are hit.
pub fn stop_game() -> usize {
    let pids = game_pids();
    for pid in &pids {
        // `GAME_COMM` is the 14-character prefix used for detection; the
        // kernel's comm is truncated to 15 characters, so compare against the
        // name the process actually reports, not the prefix.
        if let Some(comm) = daemon::comm_of(*pid) {
            daemon::stop_pid(*pid, &comm, Duration::from_secs(5));
        }
    }
    pids.len()
}
