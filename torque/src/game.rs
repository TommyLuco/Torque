//! The game-side profile patch (D7).
//!
//! LMU keys its device entries by DirectInput name, so the entry to edit is the
//! one the active profile makes the game see. Inversion and vendor effects move
//! to the bridge, and the vibrotactile level is raised because LMU ships it at
//! zero and the bridge can only shape effects that exist.
//!
//! Every touched file is backed up first, and nothing is written while LMU is
//! running.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::paths::{self, Result};
use crate::profiles::Profile;

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// The game's per-player folder, when LMU is installed in a Steam library.
pub fn player_dir() -> Option<PathBuf> {
    let game = crate::steam::game_dir()?;
    let player = game.join("UserData/player");
    player.is_dir().then_some(player)
}

fn write_json(path: &Path, data: &Value) -> Result<()> {
    use serde::Serialize;
    let mut buffer = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut buffer, formatter);
    data.serialize(&mut serializer)
        .map_err(|error| format!("cannot serialise {}: {error}", path.display()))?;
    buffer.push(b'\n');
    let mode = paths::mode_of(path).unwrap_or(0o644) & 0o777;
    paths::write_atomic(path, &buffer, mode)
}

fn backup(path: &Path) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("game-config");
    let target = path.with_file_name(format!("{name}.torque-backup-{}", timestamp()));
    fs::copy(path, &target)
        .map(|_| ())
        .map_err(|error| format!("cannot back up {}: {error}", path.display()))
}

fn force_feedback(entry: &mut Value) -> Option<&mut Map<String, Value>> {
    entry
        .get_mut("Force Feedback")
        .and_then(Value::as_object_mut)
}

/// Point LMU's wheel entry at the virtual wheel. Returns the folder it edited.
pub fn patch_lmu(profile: &Profile) -> Result<Option<PathBuf>> {
    if !profile.game.lmu {
        return Ok(None);
    }
    let prefix = profile.game.device_prefix.trim();
    if prefix.is_empty() {
        return Ok(None);
    }
    let Some(player) = player_dir() else {
        return Ok(None);
    };
    if crate::session::game_running() {
        return Ok(None);
    }

    let config = player.join("direct input.json");
    let controls = player.join("current controls.json");
    for path in [&config, &controls] {
        if path.exists() {
            backup(path)?;
        }
    }

    let wanted = prefix.to_lowercase();
    let mut changed = 0usize;
    if config.exists() {
        let text = fs::read_to_string(&config)
            .map_err(|error| format!("cannot read {}: {error}", config.display()))?;
        let mut data: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} is not valid JSON: {error}", config.display()))?;
        if let Some(devices) = data.get_mut("Devices").and_then(Value::as_object_mut) {
            for (name, entry) in devices.iter_mut() {
                if !name.to_lowercase().starts_with(&wanted) {
                    continue;
                }
                let Some(feedback) = force_feedback(entry) else {
                    continue;
                };
                // A constant effect is signed, so the bridge can shape and
                // flip it; vendor effects bypass the emulated wheel entirely.
                feedback.insert("Invert Force Feedback".into(), Value::Bool(false));
                feedback.insert(
                    "Use vendor specific Force Feedback".into(),
                    Value::Bool(false),
                );
                feedback.insert("constant steering force".into(), Value::Bool(true));
                feedback.insert(
                    "Vibrotactile effects strength".into(),
                    Value::from(8000.0),
                );
                changed += 1;
            }
        }
        write_json(&config, &data)?;
    }

    if controls.exists() {
        let text = fs::read_to_string(&controls)
            .map_err(|error| format!("cannot read {}: {error}", controls.display()))?;
        let mut data: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} is not valid JSON: {error}", controls.display()))?;
        if let Some(root) = data.as_object_mut() {
            let section = root
                .entry("Force Feedback".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(feedback) = section.as_object_mut() {
                feedback.insert("Steering torque filter".into(), Value::from(8.0));
            }
        }
        write_json(&controls, &data)?;
    }

    println!("game profile: {changed} wheel profile(s) updated for '{prefix}'");
    Ok(Some(player))
}
