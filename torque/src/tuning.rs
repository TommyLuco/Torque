//! The tuning model: keys, ranges, defaults, the file format and display.
//!
//! The table is generated from `tuning/tuning.conf`, which is also checked
//! against the C daemons and the Python reference by `tests/parity.rs`, so a
//! key can never drift between the two implementations (D6).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::paths::{self, Result};

#[derive(Clone, Copy, Debug)]
pub struct TuneSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    /// Slider step in panel units (see `panel_step`).
    pub step: f64,
    /// Panel units per config unit: 100 = shown as a percentage.
    pub divisor: f64,
    pub unit: &'static str,
    pub group: &'static str,
    pub toggle: bool,
}

include!("generated.rs");

pub type Values = BTreeMap<&'static str, f64>;

pub fn spec(key: &str) -> Option<&'static TuneSpec> {
    TUNE_SPECS.iter().find(|spec| spec.key == key)
}

pub fn defaults() -> Values {
    TUNE_SPECS
        .iter()
        .map(|spec| (spec.key, spec.default))
        .collect()
}

pub fn clamp(spec: &TuneSpec, value: f64) -> f64 {
    if !value.is_finite() {
        return spec.default;
    }
    value.max(spec.min).min(spec.max)
}

/// Parse the flat KEY=VALUE file the daemons read. Unknown keys are ignored and
/// missing keys keep the default, exactly like `torque-tune.h`.
pub fn parse_text(text: &str) -> Values {
    let mut values = defaults();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let Some(spec) = TUNE_SPECS.iter().find(|spec| spec.key.eq_ignore_ascii_case(key)) else {
            continue;
        };
        match value.trim().parse::<f64>() {
            Ok(parsed) => {
                values.insert(spec.key, clamp(spec, parsed));
            }
            Err(_) => continue,
        }
    }
    values
}

pub fn read(path: &Path) -> Values {
    match fs::read_to_string(path) {
        Ok(text) => parse_text(&text),
        Err(_) => defaults(),
    }
}

/// The tuning file as the daemons and the Python panel already read it.
pub fn render(values: &Values) -> String {
    let mut out = String::from(
        "# Torque tuning. Shared by the bridge daemons and the panel.\n\
         # Values are normalized unless noted.\n\
         # MINFORCE is a low-force lift (zero in stays zero), not a floor.\n\
         # *_FREQ keys are periods in milliseconds; IMPACT_DROP is a speed drop in m/s.\n",
    );
    for spec in TUNE_SPECS {
        let value = values.get(spec.key).copied().unwrap_or(spec.default);
        out.push_str(&format!("{}={:.3}\n", spec.key, value));
    }
    out
}

pub fn write(values: &Values, path: &Path) -> Result<()> {
    paths::write_private(path, &render(values))
}

/// Slider bounds in config units.
pub fn bounds(spec: &TuneSpec) -> (f64, f64) {
    (spec.min, spec.max)
}

/// One slider step expressed in config units.
pub fn config_step(spec: &TuneSpec) -> f64 {
    if spec.divisor > 0.0 {
        spec.step / spec.divisor
    } else {
        spec.step
    }
}

fn trimmed(value: String) -> String {
    value.trim_end().to_string()
}

/// The value as the panel shows it.
///
/// These are the reference app's formatting quirks, kept deliberately: a
/// setting is shown in the unit the daemon compares in, and ratios are shown
/// as percentages even when their label says "strength".
pub fn format_value(spec: &TuneSpec, value: f64) -> String {
    match spec.key {
        "SLEW" => {
            if value <= 0.0 {
                "Off".to_string()
            } else if value >= 1000.0 {
                format!("{}k u/s", trim_number(value / 1000.0, 1))
            } else {
                format!("{} u/s", value.round() as i64)
            }
        }
        "GAMMA" | "SURFACE" | "BOOST" | "KNEE" | "GRASS" | "GRAVEL" => {
            format!("{:.2}×", value)
        }
        "IMPACT_DROP" => format!("{:.1} km/h", value * 3.6),
        _ if spec.divisor == 1.0 => trimmed(format!("{} {}", value.round() as i64, spec.unit)),
        _ if spec.divisor == 10.0 => trimmed(format!("{value:.1} {}", spec.unit)),
        _ => format!("{}%", (value * 100.0).round() as i64),
    }
}

fn trim_number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// A tuning file for a specific profile seed, defaulting anything it omits.
pub fn with_overrides(pairs: &[(&str, f64)]) -> Values {
    let mut values = defaults();
    for (key, value) in pairs {
        if let Some(spec) = spec(key) {
            values.insert(spec.key, clamp(spec, *value));
        }
    }
    values
}
