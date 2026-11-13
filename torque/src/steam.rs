//! Steam discovery and launch-option integration (R10).
//!
//! Writes into every `localconfig.vdf` found for native and Flatpak Steam,
//! always after a timestamped backup, and only while Steam is closed.

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::daemon;
use crate::paths::{self, Result};

pub const APP_ID: &str = "2399420";
pub const GAME_COMM: &str = "Le Mans Ultima";

/// Put a spawned Steam helper in its own session.
///
/// Without this the helper, and everything Steam starts from it, inherits the
/// caller's session and process group. When Torque asked Steam to start LMU
/// and Steam was not up yet, `steam` *becomes* the Steam client, so the game
/// showed up as part of the Torque process: a quit or a signal aimed at Torque
/// could reach it. `setsid` also drops the controlling terminal, so closing the
/// panel or its terminal leaves the game running.
fn detach(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Ask Steam to start LMU. Returns as soon as Steam has been asked.
pub fn launch_game() -> Result<()> {
    let mut command = Command::new("steam");
    command
        .args(["-applaunch", APP_ID])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot ask Steam to launch LMU: {error}"))
}
const FLATPAK_ID: &str = "com.valvesoftware.Steam";

fn quote_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('%', "%%");
    if text.contains(' ') {
        format!("\"{}\"", text.replace('"', "\\\""))
    } else {
        text
    }
}

/// The exact string Steam needs for this installation.
pub fn launch_option() -> String {
    let binary = paths::installed_binary().unwrap_or_else(|_| PathBuf::from("torque"));
    format!("{} run %command%", quote_path(&binary))
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    let resolved = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if list.iter().any(|existing| {
        *existing == path || fs::canonicalize(existing).map(|e| e == resolved).unwrap_or(false)
    }) {
        return;
    }
    list.push(path);
}

/// Every Steam installation we know how to find.
pub fn roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(home) = paths::home() {
        for relative in [
            ".local/share/Steam",
            ".steam/steam",
            ".steam/root",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ".var/app/com.valvesoftware.Steam/.steam/steam",
            "snap/steam/common/.local/share/Steam",
        ] {
            let candidate = home.join(relative);
            if candidate.exists() {
                push_unique(&mut roots, candidate);
            }
        }
    }
    roots
}

/// Steam install root plus every extra library folder.
pub fn library_roots() -> Vec<PathBuf> {
    let mut roots = roots();
    for root in roots.clone() {
        let vdf = root.join("steamapps/libraryfolders.vdf");
        let Ok(text) = fs::read_to_string(&vdf) else {
            continue;
        };
        for path in library_paths(&text) {
            let candidate = PathBuf::from(path);
            if candidate.exists() {
                push_unique(&mut roots, candidate);
            }
        }
    }
    roots
}

/// Pull the `"path"` values (and the old numeric keys) out of a VDF file.
fn library_paths(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let tokens = quoted_tokens(text);
    let mut index = 0;
    while index + 1 < tokens.len() {
        let key = &tokens[index];
        let value = &tokens[index + 1];
        if (key == "path" || key.chars().all(|ch| ch.is_ascii_digit()))
            && value.starts_with('/')
        {
            paths.push(value.clone());
        }
        index += 2;
    }
    paths
}

fn quoted_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_quote {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                tokens.push(std::mem::take(&mut current));
                in_quote = false;
            } else {
                current.push(ch);
            }
        } else if ch == '"' {
            in_quote = true;
        }
    }
    tokens
}

/// Every `userdata/<id>/config/localconfig.vdf` in every Steam installation.
pub fn configs() -> Vec<PathBuf> {
    let mut configs = Vec::new();
    for root in roots() {
        let Ok(users) = fs::read_dir(root.join("userdata")) else {
            continue;
        };
        for user in users.flatten() {
            let path = user.path().join("config/localconfig.vdf");
            if path.is_file() {
                push_unique(&mut configs, path);
            }
        }
    }
    configs
}

/// The installed game, if it is in a library we can see.
pub fn game_dir() -> Option<PathBuf> {
    library_roots()
        .into_iter()
        .map(|root| root.join("steamapps/common/Le Mans Ultimate"))
        .find(|path| path.is_dir())
}

pub fn game_installed() -> bool {
    game_dir().is_some()
}

fn app_block(text: &str, app_id: &str) -> Option<(usize, usize)> {
    let marker = format!("\"{app_id}\"");
    let start = text.find(&marker)?;
    let brace = text[start..].find('{')? + start;
    let mut depth = 0i32;
    let mut in_quote = false;
    let mut escaped = false;
    for (index, ch) in text[brace..].char_indices() {
        let position = brace + index;
        if in_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quote = false;
            }
        } else if ch == '"' {
            in_quote = true;
        } else if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some((start, position + 1));
            }
        }
    }
    None
}

fn vdf_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn vdf_unescape(value: &str) -> String {
    value.replace("\\\"", "\"").replace("\\\\", "\\")
}

/// The launch option currently saved for LMU.
pub fn read_option(text: &str) -> Option<String> {
    let (start, end) = app_block(text, APP_ID)?;
    let block = &text[start..end];
    for line in block.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("\"LaunchOptions\"") else {
            continue;
        };
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('"')?;
        let mut value = String::new();
        let mut escaped = false;
        for ch in rest.chars() {
            if escaped {
                value.push('\\');
                value.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return Some(vdf_unescape(&value));
            } else {
                value.push(ch);
            }
        }
    }
    None
}

/// Replace (or insert) the launch option for LMU.
pub fn set_option(text: &str, option: &str) -> Result<String> {
    let (start, end) = app_block(text, APP_ID)
        .ok_or_else(|| format!("app {APP_ID} was not found in the Steam config"))?;
    let block = &text[start..end];
    let encoded = vdf_escape(option);

    if let Some(offset) = block.find("\"LaunchOptions\"") {
        let line_start = block[..offset].rfind('\n').map(|index| index + 1).unwrap_or(0);
        let line_end = block[offset..]
            .find('\n')
            .map(|index| offset + index + 1)
            .unwrap_or(block.len());
        let indent: String = block[line_start..]
            .chars()
            .take_while(|ch| *ch == '\t' || *ch == ' ')
            .collect();
        let replacement = format!("{indent}\"LaunchOptions\"\t\t\"{encoded}\"\n");
        let mut updated = String::new();
        updated.push_str(&block[..line_start]);
        updated.push_str(&replacement);
        if line_end < block.len() {
            updated.push_str(&block[line_end..]);
        }
        return Ok(format!("{}{}{}", &text[..start], updated, &text[end..]));
    }

    let brace = block
        .find('{')
        .ok_or_else(|| "app block has no opening brace".to_string())?;
    let line_end = block[brace..]
        .find('\n')
        .map(|index| brace + index + 1)
        .ok_or_else(|| "app block has no newline after its opening brace".to_string())?;
    let line_start = block[..brace].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let indent: String = block[line_start..]
        .chars()
        .take_while(|ch| *ch == '\t' || *ch == ' ')
        .collect();
    let insertion = format!("{indent}\t\"LaunchOptions\"\t\t\"{encoded}\"\n");
    Ok(format!(
        "{}{}{}{}{}",
        &text[..start],
        &block[..line_end],
        insertion,
        &block[line_end..],
        &text[end..]
    ))
}

pub fn configured() -> bool {
    let option = launch_option();
    let configs = configs();
    !configs.is_empty()
        && configs.iter().all(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|text| read_option(&text))
                .map(|current| current == option)
                .unwrap_or(false)
        })
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn write_config(path: &Path, option: &str) -> Result<Option<PathBuf>> {
    let original = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let updated = set_option(&original, option)?;
    if updated == original {
        return Ok(None);
    }
    let backup = path.with_file_name(format!(
        "{}.torque-backup-{}",
        path.file_name().and_then(|name| name.to_str()).unwrap_or("localconfig.vdf"),
        timestamp()
    ));
    fs::copy(path, &backup)
        .map_err(|error| format!("cannot back up {}: {error}", path.display()))?;
    let mode = fs::metadata(path)
        .map(|meta| {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o777
        })
        .unwrap_or(0o600);
    paths::write_atomic(path, updated.as_bytes(), mode)?;
    Ok(Some(backup))
}

fn steam_command() -> Vec<String> {
    let flatpak = roots()
        .iter()
        .any(|root| root.to_string_lossy().contains(".var/app"));
    if flatpak {
        vec![
            "flatpak".into(),
            "run".into(),
            FLATPAK_ID.into(),
        ]
    } else {
        vec!["steam".into()]
    }
}

pub fn steam_running() -> bool {
    daemon::running("steam")
}

fn shutdown() -> Result<bool> {
    if !steam_running() {
        return Ok(false);
    }
    let mut command = steam_command();
    command.push("-shutdown".into());
    let _ = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if !steam_running() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(false)
}

fn start_steam() {
    let mut command = steam_command();
    command.push(String::new());
    command.pop();
    let log = paths::log_file("steam-restart.log").unwrap_or_else(|_| PathBuf::from("/dev/null"));
    let handle = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .ok();
    let mut process = Command::new(&command[0]);
    process
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(handle.as_ref().map(|file| Stdio::from(file.try_clone().unwrap())).unwrap_or_else(Stdio::null))
        .stderr(handle.map(Stdio::from).unwrap_or_else(Stdio::null));
    detach(&mut process);
    let _ = process.spawn();
}

pub struct Change {
    pub config: PathBuf,
    pub backup: Option<PathBuf>,
}

/// Install the launch option into every user config (R10).
pub fn configure(allow_restart: bool) -> Result<Vec<Change>> {
    if !daemon::pids_with_prefix(GAME_COMM).is_empty() {
        return Err("close Le Mans Ultimate before changing the Steam launch option".into());
    }
    let configs = configs();
    if configs.is_empty() {
        return Err(
            "no Steam user config found (start Steam once so it creates userdata)".into(),
        );
    }
    let was_running = steam_running();
    if was_running && !allow_restart {
        return Err(
            "Steam is running; quit it and run this again, or add --restart to let Torque \
             close and reopen it"
                .into(),
        );
    }
    if was_running && !shutdown()? {
        return Err("Steam did not exit; no config was changed".into());
    }

    let option = launch_option();
    let mut changes = Vec::new();
    for config in &configs {
        let backup = write_config(config, &option)?;
        let verified = fs::read_to_string(config)
            .ok()
            .and_then(|text| read_option(&text));
        if verified.as_deref() != Some(option.as_str()) {
            return Err(format!("verification failed for {}", config.display()));
        }
        changes.push(Change {
            config: config.clone(),
            backup,
        });
    }
    if was_running {
        start_steam();
    }
    Ok(changes)
}

/// Remove our launch option, leaving any of the user's own text alone.
pub fn remove(allow_restart: bool) -> Result<Vec<Change>> {
    let configs = configs();
    if configs.is_empty() {
        return Ok(Vec::new());
    }
    let was_running = steam_running();
    if was_running && !allow_restart {
        return Err("Steam is running; quit it before removing the launch option".into());
    }
    if was_running && !shutdown()? {
        return Err("Steam did not exit; no config was changed".into());
    }
    let mut changes = Vec::new();
    for config in &configs {
        let Ok(text) = fs::read_to_string(config) else {
            continue;
        };
        let Some(current) = read_option(&text) else {
            continue;
        };
        // The pre-rename version wrote an option pointing at `ffb-lab`; match
        // it too, so upgrading removes the option instead of leaving the game
        // launched through a binary that is gone.
        if !current.contains("torque") && !current.contains("ffb-lab") {
            continue;
        }
        let backup = write_config(config, "")?;
        changes.push(Change {
            config: config.clone(),
            backup,
        });
    }
    if was_running {
        start_steam();
    }
    Ok(changes)
}

pub fn status_lines() -> Vec<String> {
    let option = launch_option();
    let mut lines = Vec::new();
    let roots = roots();
    if roots.is_empty() {
        lines.push("Steam: not found".into());
    } else {
        for root in &roots {
            lines.push(format!("Steam: {}", root.display()));
        }
    }
    let configs = configs();
    if configs.is_empty() {
        lines.push("Steam users: none found".into());
    }
    for config in &configs {
        let current = fs::read_to_string(config)
            .ok()
            .and_then(|text| read_option(&text));
        let state = match current {
            Some(current) if current == option => "configured".to_string(),
            Some(current) if current.is_empty() => "not configured".to_string(),
            Some(current) => format!("other option: {current}"),
            None => "not configured".to_string(),
        };
        lines.push(format!("{}: {state}", config.display()));
    }
    if let Some(game) = game_dir() {
        lines.push(format!("Game: {}", game.display()));
    } else {
        lines.push("Game: Le Mans Ultimate not found in a library".into());
    }
    lines.push(format!("Required option: {option}"));
    lines
}
