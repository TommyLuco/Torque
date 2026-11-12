//! Parity between the single tuning source, the generated Rust table and the
//! behaviour reference in spike/ (D6).
//!
//! The reference files are read as data, never modified. A drift in a key,
//! default or range fails the test instead of shipping a panel that edits a
//! setting the daemons spell differently.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use torque::tuning;

fn spike(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("spike")
        .join(name)
}

fn source_rows() -> Vec<(String, f64, f64, f64)> {
    let text = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tuning/tuning.conf"),
    )
    .expect("tuning source");
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        assert_eq!(fields.len(), 10, "malformed source row: {line}");
        rows.push((
            fields[0].to_string(),
            fields[2].parse().unwrap(),
            fields[3].parse().unwrap(),
            fields[4].parse().unwrap(),
        ));
    }
    rows
}

/// Pull `"KEY": number` pairs out of one dict literal in the Python reference.
fn python_dict(text: &str, marker: &str, stop: &str) -> BTreeMap<String, Vec<f64>> {
    let start = text.find(marker).expect("dict marker") + marker.len();
    let end = text[start..].find(stop).expect("dict end") + start;
    let body = &text[start..end];
    let mut values = BTreeMap::new();
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some((key, tail)) = rest.split_once('"') else {
            continue;
        };
        let tail = tail.trim_start();
        if !tail.starts_with(':') {
            continue;
        }
        let numbers: Vec<f64> = tail[1..]
            .split(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-'))
            .filter(|part| !part.is_empty() && *part != "-")
            .filter_map(|part| part.parse::<f64>().ok())
            .collect();
        values.insert(key.to_string(), numbers);
    }
    values
}

#[test]
fn generated_table_matches_the_source() {
    let rows = source_rows();
    assert_eq!(
        rows.len(),
        tuning::TUNE_SPECS.len(),
        "the generated table has a different number of keys than tuning/tuning.conf"
    );
    for (index, (key, default, min, max)) in rows.iter().enumerate() {
        let spec = &tuning::TUNE_SPECS[index];
        assert_eq!(spec.key, key, "key order drifted at index {index}");
        assert!(
            (spec.default - default).abs() < 1e-9,
            "{key}: default {} != {default}",
            spec.default
        );
        assert!((spec.min - min).abs() < 1e-9, "{key}: min drifted");
        assert!((spec.max - max).abs() < 1e-9, "{key}: max drifted");
    }
}

#[test]
fn keys_and_defaults_match_the_python_reference() {
    let text = fs::read_to_string(spike("torque_gui/tuning.py")).expect("tuning.py");
    let defaults = python_dict(&text, "DEFAULTS = {", "\n}\n");
    let ranges = python_dict(&text, "RANGES = {", "\n}\n");

    let mut rust_defaults = BTreeMap::new();
    let mut rust_ranges = BTreeMap::new();
    for spec in tuning::TUNE_SPECS {
        rust_defaults.insert(spec.key.to_string(), spec.default);
        rust_ranges.insert(spec.key.to_string(), (spec.min, spec.max));
    }

    for (key, numbers) in &defaults {
        let Some(value) = numbers.first() else { continue };
        let ours = rust_defaults
            .get(key)
            .unwrap_or_else(|| panic!("{key} exists in tuning.py but not in tuning.conf"));
        assert!(
            (ours - value).abs() < 1e-9,
            "{key}: Rust default {ours} != Python {value}"
        );
    }
    for key in rust_defaults.keys() {
        assert!(
            defaults.contains_key(key),
            "{key} is in tuning.conf but missing from tuning.py"
        );
    }

    for (key, numbers) in &ranges {
        if key == "INVERT" {
            continue;
        }
        let Some((low, high)) = numbers.first().zip(numbers.get(1)) else {
            continue;
        };
        let ours = rust_ranges
            .get(key)
            .unwrap_or_else(|| panic!("{key} has a range in tuning.py but not in tuning.conf"));
        assert!(
            (ours.0 - low).abs() < 1e-9 && (ours.1 - high).abs() < 1e-9,
            "{key}: Rust range {ours:?} != Python ({low}, {high})"
        );
    }
}

#[test]
fn every_key_in_the_reference_tuning_file_is_known() {
    let text = fs::read_to_string(spike("torque-tune.conf")).expect("torque-tune.conf");
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, _value)) = line.split_once('=') else {
            continue;
        };
        assert!(
            tuning::spec(key.trim()).is_some(),
            "spike/torque-tune.conf uses {key}, which the Rust table does not know"
        );
    }
}

#[test]
fn the_c_daemons_accept_the_same_keys() {
    // The daemons read keys by name through torque_tune(); every name they ask
    // for must exist in the table so the panel can set it.
    let text = fs::read_to_string(spike("torque-auto.c")).expect("torque-auto.c");
    for key in [
        "AUTOCENTER",
        "DAMPER",
        "GAIN",
        "TRACTION",
        "TYRE_WEIGHT",
        "TYRE_KNEE",
        "TYRE_RELEASE",
        "KERB",
        "KERB_THRESH",
        "KERB_SPAN",
        "KERB_FREQ",
        "KERB_SPEED",
        "SURFACE",
        "IMPACT",
        "IMPACT_THRESH",
        "IMPACT_DROP",
        "IMPACT_MS",
        "IMPACT_COOL",
        "SLIP",
        "SLIP_THRESH",
        "SLIP_SPAN",
        "SLIP_FREQ",
        "SPIN",
        "SPIN_THRESH",
        "SPIN_FREQ",
    ] {
        assert!(
            text.contains(&format!("\"{key}\"")),
            "{key} is not read by torque-auto.c any more; the table is out of date"
        );
        assert!(tuning::spec(key).is_some(), "{key} missing from tuning.conf");
    }
}

#[test]
fn rendered_tuning_file_round_trips() {
    let values = tuning::defaults();
    let text = tuning::render(&values);
    let parsed = tuning::parse_text(&text);
    for spec in tuning::TUNE_SPECS {
        let original = values.get(spec.key).copied().unwrap();
        let read_back = parsed.get(spec.key).copied().unwrap();
        assert!(
            (original - read_back).abs() < 5e-4,
            "{} did not survive the file format: {original} -> {read_back}",
            spec.key
        );
    }
    let first_key = text
        .lines()
        .find(|line| !line.starts_with('#') && !line.trim().is_empty())
        .unwrap_or_default();
    assert!(
        first_key.starts_with("INVERT="),
        "INVERT must stay the first key, found {first_key}"
    );
}
