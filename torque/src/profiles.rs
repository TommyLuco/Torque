//! Wheel profiles: the whole per-wheel contract.
//!
//! The format is the one the reference app already writes, so a user's tuning
//! and profiles keep working across the port (R11). Profiles are never read by
//! the C daemons: the active one is materialised into `tune.conf` plus a few
//! environment variables when the bridge starts.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::paths::{self, Result};
use crate::tuning::{self, Values};
use crate::wheels::Wheel;

pub const VERSION: u32 = 1;
const G29_SEED: &str = include_str!("../assets/g29-seed.conf");

fn one() -> u32 {
    VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Match {
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub product: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub driver_contains: Vec<String>,
}

impl Default for Match {
    fn default() -> Self {
        Self {
            vendor: String::new(),
            product: String::new(),
            name: String::new(),
            driver_contains: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Virtual {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub product: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backend {
    #[serde(default = "periodic_synthetic")]
    pub periodic: String,
    #[serde(default = "periodic_synthetic")]
    pub conditions: String,
    #[serde(default = "autocenter_software")]
    pub autocenter: String,
    #[serde(default = "gain_bridge")]
    pub gain: String,
    #[serde(default = "minus_one")]
    pub ac_sign: f64,
    #[serde(default = "yes")]
    pub invert: bool,
    #[serde(default = "yes")]
    pub speed_comp: bool,
}

fn periodic_synthetic() -> String {
    "synthetic".into()
}
fn autocenter_software() -> String {
    "software".into()
}
fn gain_bridge() -> String {
    "bridge".into()
}
fn minus_one() -> f64 {
    -1.0
}
fn yes() -> bool {
    true
}

impl Default for Backend {
    fn default() -> Self {
        Self {
            periodic: periodic_synthetic(),
            conditions: periodic_synthetic(),
            autocenter: autocenter_software(),
            gain: gain_bridge(),
            ac_sign: -1.0,
            invert: true,
            speed_comp: true,
        }
    }
}

impl Backend {
    fn native() -> Self {
        Self {
            periodic: "native".into(),
            conditions: "native".into(),
            autocenter: "hardware".into(),
            gain: "driver".into(),
            ac_sign: 1.0,
            invert: false,
            speed_comp: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Game {
    #[serde(default)]
    pub device_prefix: String,
    #[serde(default = "yes")]
    pub lmu: bool,
}

impl Default for Game {
    fn default() -> Self {
        Self {
            device_prefix: String::new(),
            lmu: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, rename = "match")]
    pub match_: Match,
    #[serde(default, rename = "virtual")]
    pub virtual_: Virtual,
    #[serde(default)]
    pub backend: Backend,
    #[serde(default)]
    pub game: Game,
    #[serde(default)]
    pub tune: BTreeMap<String, f64>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            version: VERSION,
            name: "Unnamed wheel".into(),
            note: String::new(),
            match_: Match::default(),
            virtual_: Virtual::default(),
            backend: Backend::default(),
            game: Game::default(),
            tune: BTreeMap::new(),
        }
    }
}

impl Profile {
    /// The profile's tuning with every known key filled in.
    pub fn values(&self) -> Values {
        self.tune_values()
    }

    fn tune_values(&self) -> Values {
        let mut values = tuning::defaults();
        for spec in tuning::TUNE_SPECS {
            if let Some(raw) = self.tune.get(spec.key) {
                values.insert(spec.key, tuning::clamp(spec, *raw));
            }
        }
        values
    }

    fn set_tune(&mut self, values: &Values) {
        self.tune = values
            .iter()
            .map(|(key, value)| (key.to_string(), *value))
            .collect();
    }
}

fn preset_g29() -> Profile {
    let seed = tuning::parse_text(G29_SEED);
    Profile {
        version: VERSION,
        name: "Logitech G29".into(),
        note: "Constant-force bridge for Logitech wheels on the kernel driver. \
               That driver draws only constant effects, so the bridge supplies \
               the textures and the auto-center itself."
            .into(),
        match_: Match {
            vendor: "046d".into(),
            product: "c24f".into(),
            name: "Logitech G29".into(),
            driver_contains: vec!["logitech".into()],
        },
        virtual_: Virtual {
            name: "Logitech G29".into(),
            vendor: String::new(),
            product: String::new(),
        },
        backend: Backend::default(),
        game: Game {
            device_prefix: "Logitech G29".into(),
            lmu: true,
        },
        tune: {
            let mut profile = Profile::default();
            profile.set_tune(&seed);
            profile.tune
        },
    }
}

/// The G923 is the same constant-force Logitech family as the G29. Its
/// product ID varies by market, so match its name and the Linux driver rather
/// than pinning one USB ID; the G29 preset keeps the exact G29 product match.
fn preset_g923() -> Profile {
    let mut profile = preset_g29();
    profile.name = "Logitech G923".into();
    profile.note = "Constant-force bridge for the Logitech G923 on the kernel \
                   driver. Uses the same worked-out feel as the G29 profile; \
                   the bridge supplies textures and auto-center."
        .into();
    profile.match_.product = String::new();
    profile.match_.name = "Logitech G923".into();
    profile.virtual_.name = "Logitech G923".into();
    profile.game.device_prefix = "Logitech G923".into();
    profile
}

fn preset_native() -> Profile {
    let values = tuning::with_overrides(&[
        ("INVERT", 0.0),
        ("AUTOCENTER", 0.0),
        ("DAMPER", 0.0),
        ("BOOST", 1.0),
        ("MINFORCE", 0.0),
        ("KNEE", 1.0),
        ("GAMMA", 1.0),
    ]);
    let mut profile = Profile {
        name: "Wheel with native force feedback".into(),
        note: "For wheels whose kernel driver renders periodic and condition \
               effects itself (hid-universal-pidff, hid-tmff2, hid-fanatecff, \
               hid-logitech-hidpp). Effects pass through untouched and the \
               auto-center sidecar is not started."
            .into(),
        match_: Match {
            driver_contains: ["pidff", "tmff", "fanatecff", "hidpp", "simagic", "ffbeast"]
                .iter()
                .map(|item| item.to_string())
                .collect(),
            ..Match::default()
        },
        backend: Backend::native(),
        ..Profile::default()
    };
    profile.set_tune(&values);
    profile
}

fn preset_generic() -> Profile {
    let values = tuning::with_overrides(&[
        ("MINFORCE", 0.15),
        ("BOOST", 1.20),
        ("AUTOCENTER", 0.20),
    ]);
    let mut profile = Profile {
        name: "Generic wheel".into(),
        note: "Fallback for any force-feedback device that matches another \
               profile. Uses the constant-force path, which every FF driver \
               renders, and the device keeps its own name so games see it."
            .into(),
        ..Profile::default()
    };
    profile.set_tune(&values);
    profile
}

pub fn presets() -> Vec<(&'static str, Profile)> {
    vec![
        ("g29", preset_g29()),
        ("g923", preset_g923()),
        ("native", preset_native()),
        ("generic", preset_generic()),
    ]
}

pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "profile".into()
    } else {
        slug
    }
}

fn normalise(raw: &Profile) -> Profile {
    let mut profile = Profile {
        version: VERSION,
        name: if raw.name.trim().is_empty() {
            "Unnamed wheel".into()
        } else {
            raw.name.clone()
        },
        note: raw.note.clone(),
        ..Profile::default()
    };

    profile.match_ = Match {
        vendor: raw.match_.vendor.trim().to_lowercase(),
        product: raw.match_.product.trim().to_lowercase(),
        name: raw.match_.name.clone(),
        driver_contains: raw
            .match_
            .driver_contains
            .iter()
            .filter(|item| !item.trim().is_empty())
            .map(|item| item.trim().to_lowercase())
            .collect(),
    };
    profile.virtual_ = Virtual {
        name: raw.virtual_.name.clone(),
        vendor: raw.virtual_.vendor.trim().to_lowercase(),
        product: raw.virtual_.product.trim().to_lowercase(),
    };

    let mut backend = raw.backend.clone();
    if !matches!(backend.periodic.as_str(), "synthetic" | "native") {
        backend.periodic = "synthetic".into();
    }
    if !matches!(backend.conditions.as_str(), "synthetic" | "native") {
        backend.conditions = "synthetic".into();
    }
    if !matches!(backend.autocenter.as_str(), "software" | "hardware" | "off") {
        backend.autocenter = "software".into();
    }
    if !matches!(backend.gain.as_str(), "bridge" | "driver") {
        backend.gain = "bridge".into();
    }
    backend.ac_sign = if backend.ac_sign < 0.0 { -1.0 } else { 1.0 };
    profile.backend = backend;

    profile.game = Game {
        device_prefix: raw.game.device_prefix.clone(),
        lmu: raw.game.lmu,
    };
    profile.set_tune(&raw.tune_values());
    profile
}

fn preset_for(slug: &str) -> Option<Profile> {
    presets()
        .into_iter()
        .find(|(name, _)| *name == slug)
        .map(|(_, profile)| profile)
}

pub fn ensure_presets() -> Result<()> {
    let dir = paths::profile_dir()?;
    paths::ensure_dir(&dir)?;
    for (slug, profile) in presets() {
        let path = dir.join(format!("{slug}.json"));
        if path.exists() {
            continue;
        }
        write_file(&path, &profile)?;
    }
    Ok(())
}

fn read_file(path: &Path) -> Option<Profile> {
    let text = fs::read_to_string(path).ok()?;
    let raw: Profile = serde_json::from_str(&text).ok()?;
    Some(normalise(&raw))
}

fn write_file(path: &Path, profile: &Profile) -> Result<()> {
    let normalised = normalise(profile);
    let text = serde_json::to_string_pretty(&normalised)
        .map_err(|error| format!("cannot serialise profile: {error}"))?;
    paths::write_private(path, &(text + "\n"))
}

pub fn list_slugs() -> Vec<String> {
    let _ = ensure_presets();
    let mut slugs: Vec<String> = fs::read_dir(paths::profile_dir().unwrap_or_default())
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
                        path.file_stem()
                            .and_then(|stem| stem.to_str())
                            .map(|stem| stem.to_string())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    slugs.sort();
    slugs
}

pub fn load(slug: &str) -> Option<Profile> {
    read_file(&paths::profile_dir().ok()?.join(format!("{slug}.json")))
}

pub fn all() -> Vec<(String, Profile)> {
    list_slugs()
        .into_iter()
        .filter_map(|slug| load(&slug).map(|profile| (slug, profile)))
        .collect()
}

pub fn save(profile: &Profile, slug: Option<&str>) -> Result<String> {
    let slug = slug
        .map(|slug| slug.to_string())
        .unwrap_or_else(|| slugify(&profile.name));
    let dir = paths::profile_dir()?;
    paths::ensure_dir(&dir)?;
    write_file(&dir.join(format!("{slug}.json")), profile)?;
    Ok(slug)
}

fn unique_slug(base: &str) -> String {
    let dir = match paths::profile_dir() {
        Ok(dir) => dir,
        Err(_) => return base.to_string(),
    };
    let mut slug = base.to_string();
    let mut counter = 2;
    while dir.join(format!("{slug}.json")).exists() {
        slug = format!("{base}-{counter}");
        counter += 1;
    }
    slug
}

pub fn import_file(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let raw: Profile = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not a profile: {error}", path.display()))?;
    let profile = normalise(&raw);
    let slug = unique_slug(&slugify(&profile.name));
    save(&profile, Some(&slug))?;
    Ok(slug)
}

pub fn export_file(profile: &Profile, path: &Path) -> Result<std::path::PathBuf> {
    let mut target = path.to_path_buf();
    if target.extension().and_then(|ext| ext.to_str()) != Some("json") {
        target.set_extension("json");
    }
    write_file(&target, profile)?;
    Ok(target)
}

pub fn clone_profile(slug: &str, name: &str) -> Result<String> {
    let source = load(slug).unwrap_or_else(|| preset_for("generic").unwrap());
    let mut profile = source.clone();
    profile.name = if name.trim().is_empty() {
        "New wheel".into()
    } else {
        name.trim().into()
    };
    profile.note = format!(
        "Copy of {}.",
        source.name
    );
    let new_slug = unique_slug(&slugify(&profile.name));
    save(&profile, Some(&new_slug))?;
    Ok(new_slug)
}

pub fn active_slug() -> Option<String> {
    let text = fs::read_to_string(paths::active_profile_file().ok()?).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("profile")
        .and_then(|profile| profile.as_str())
        .map(|profile| profile.to_string())
}

pub fn set_active(slug: Option<&str>) -> Result<()> {
    paths::ensure_config_dir()?;
    let value = serde_json::json!({ "profile": slug });
    let text = format!("{value}\n");
    paths::write_private(&paths::active_profile_file()?, &text)
}

pub fn score(match_: &Match, wheel: Option<&Wheel>) -> i32 {
    let Some(wheel) = wheel else {
        return 0;
    };
    if match_.vendor.is_empty()
        && match_.product.is_empty()
        && match_.name.is_empty()
        && match_.driver_contains.is_empty()
    {
        return 0;
    }
    let mut points = 0;
    if !match_.product.is_empty() && match_.product == wheel.product {
        points += 100;
        if !match_.vendor.is_empty() && match_.vendor == wheel.vendor {
            points += 40;
        }
    } else if !match_.vendor.is_empty() && match_.vendor == wheel.vendor {
        points += 10;
    }
    if !match_.name.is_empty() && wheel.name.to_lowercase().starts_with(&match_.name.to_lowercase())
    {
        points += 30;
    }
    let driver = wheel.driver.to_lowercase();
    if !driver.is_empty()
        && match_
            .driver_contains
            .iter()
            .any(|wanted| !wanted.is_empty() && driver.contains(wanted))
    {
        points += 50;
    }
    points
}

/// The profile in force for this wheel: pinned, best match, then generic.
pub fn resolve(wheel: Option<&Wheel>) -> (String, Profile) {
    let profiles = all();
    if let Some(pinned) = active_slug() {
        for (slug, profile) in &profiles {
            if *slug == pinned {
                return (slug.clone(), profile.clone());
            }
        }
    }
    let mut best: Option<(String, Profile, i32)> = None;
    for (slug, profile) in profiles {
        let points = score(&profile.match_, wheel);
        match &best {
            Some((_, _, best_points)) if points <= *best_points => {}
            _ => best = Some((slug, profile, points)),
        }
    }
    match best {
        Some((slug, profile, _)) => (slug, profile),
        None => (
            "generic".to_string(),
            preset_for("generic").unwrap_or_default(),
        ),
    }
}

pub fn materialise(profile: &Profile) -> Result<std::path::PathBuf> {
    let path = paths::tune_file()?;
    tuning::write(&profile.tune_values(), &path)?;
    Ok(path)
}

pub fn save_active_tune(values: &Values, slug: Option<&str>) -> Result<String> {
    let slug = slug
        .map(|slug| slug.to_string())
        .unwrap_or_else(|| resolve(None).0);
    let mut profile = load(&slug).unwrap_or_else(|| preset_for("generic").unwrap());
    profile.set_tune(values);
    save(&profile, Some(&slug))?;
    materialise(&profile)?;
    Ok(slug)
}

/// The launcher's environment: device paths, identity and backend flags.
pub fn env_pairs(profile: &Profile, wheel: Option<&Wheel>, slug: &str) -> Vec<(String, String)> {
    let tune_path = materialise(profile).unwrap_or_default();
    let backend = &profile.backend;
    let virtual_ = &profile.virtual_;
    let game = &profile.game;
    let needs_sidecar = backend.periodic == "synthetic" || backend.autocenter == "software";
    let mode = if backend.autocenter == "software" {
        "constant"
    } else {
        "off"
    };
    let wheel_name = wheel.map(|wheel| wheel.name.as_str()).unwrap_or("");
    let virt_name = if virtual_.name.is_empty() {
        wheel_name
    } else {
        &virtual_.name
    };
    let device_prefix = if game.device_prefix.is_empty() {
        virt_name
    } else {
        &game.device_prefix
    };
    let pair = |key: &str, value: String| (key.to_string(), value);
    vec![
        pair("PROFILE", profile.name.clone()),
        pair("PROFILE_SLUG", slug.to_string()),
        pair("TUNE", tune_path.display().to_string()),
        pair("PHYS_EVENT", wheel.map(|w| w.event.clone()).unwrap_or_default()),
        pair("PHYS_JS", wheel.map(|w| w.js.clone()).unwrap_or_default()),
        pair("PHYS_HIDRAW", wheel.map(|w| w.hidraw.clone()).unwrap_or_default()),
        pair("PHYS_NAME", wheel_name.to_string()),
        pair("WHEEL_VENDOR", wheel.map(|w| w.vendor.clone()).unwrap_or_default()),
        pair("WHEEL_PRODUCT", wheel.map(|w| w.product.clone()).unwrap_or_default()),
        pair("WHEEL_DRIVER", wheel.map(|w| w.driver.clone()).unwrap_or_default()),
        pair("VIRT_NAME", virt_name.to_string()),
        pair("VIRT_VENDOR", virtual_.vendor.clone()),
        pair("VIRT_PRODUCT", virtual_.product.clone()),
        pair("SIDECAR", if needs_sidecar { "1" } else { "0" }.to_string()),
        pair("AUTOCENTER_MODE", mode.to_string()),
        pair(
            "TEXTURES",
            if backend.periodic == "synthetic" { "1" } else { "0" }.to_string(),
        ),
        pair("AC_SIGN", format!("{}", backend.ac_sign as i32)),
        pair("GAIN_OWNER", backend.gain.clone()),
        pair(
            "HARDWARE_AUTOCENTER",
            if backend.autocenter == "hardware" { "1" } else { "0" }.to_string(),
        ),
        pair("GAME_DEVICE_PREFIX", device_prefix.to_string()),
        pair("GAME_LMU", if game.lmu { "1" } else { "0" }.to_string()),
        pair("LMU_SETUP", if game.lmu { "1" } else { "0" }.to_string()),
        pair(
            "SPEED_COMP",
            if backend.speed_comp { "1" } else { "0" }.to_string(),
        ),
    ]
}

/// Two lines a user can act on: what was found, and how it will be driven.
pub fn describe(profile: &Profile, wheel: Option<&Wheel>) -> String {
    let detected = match wheel {
        Some(wheel) => format!(
            "Detected: {} ({}), driver {}",
            wheel.name,
            wheel.id(),
            if wheel.driver.is_empty() {
                "unknown"
            } else {
                &wheel.driver
            }
        ),
        None => "Detected: no force-feedback device".to_string(),
    };
    let backend = &profile.backend;
    let effects = if backend.periodic == "native" {
        "the driver renders effects itself"
    } else {
        "the bridge generates textures as constants"
    };
    let centering = match backend.autocenter.as_str() {
        "software" => "bridge centering",
        "hardware" => "wheel centering",
        _ => "no centering",
    };
    let direction = if backend.invert {
        "direction mirrored"
    } else {
        "direction as-is"
    };
    let gain = if backend.gain == "bridge" {
        "bridge gain"
    } else {
        "game gain"
    };
    format!("{detected}\n  ·  {effects}  ·  {centering}  ·  {direction}  ·  {gain}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(name: &str, product: &str) -> Wheel {
        Wheel {
            event: "/dev/input/event3".into(),
            name: name.into(),
            vendor: "046d".into(),
            product: product.into(),
            driver: "logitech".into(),
            ..Wheel::default()
        }
    }

    #[test]
    fn g29_and_g923_choose_their_matching_profiles() {
        let g29 = wheel("Logitech G29 Driving Force Racing Wheel", "c24f");
        let g923 = wheel("Logitech G923 Racing Wheel for PlayStation 5", "c26d");
        assert!(score(&preset_g29().match_, Some(&g29)) > score(&preset_g923().match_, Some(&g29)));
        assert!(
            score(&preset_g923().match_, Some(&g923))
                > score(&preset_g29().match_, Some(&g923))
        );
    }
}

/// Shell-quote a value for `torque tune --env` output.
pub fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "/._-:".contains(ch))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
