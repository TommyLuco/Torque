//! Show how much each tuning lever moves the force the bridge sends.
//!
//! Every setting is swept across its configured range while the rest stay at the
//! values in the tuning file. A row is a prediction from the same scalar
//! formulas the daemons run: the shaping and speed compensation in
//! `uinput-ff-proxy.c`, and the auto-center, kerb/surface, impact, slide, spin
//! and traction maths in `torque-auto.c`. The probe column says which situation
//! the row assumes, so a row is not mistaken for a universal measurement.
//!
//! `flat` means two slider positions produce the identical force: the setting
//! has a dead part of its range. `NO EFFECT` means it has no effect at all on
//! the probed channel.
//!
//! The RUNNING BRIDGE section reads the daemon logs: it shows the values the
//! daemons actually loaded, which effect types are really arriving, and warns
//! when the file and the running bridge disagree (a stale bridge or an
//! unsignalled reload). It also warns when a running daemon predates the
//! extracted binary, which is what a rebuild without a bridge restart looks
//! like.
//!
//! No game and no wheel movement are needed:
//!
//!     cargo run --bin torque-tune-check
//!     cargo run --bin torque-tune-check -- --speed 0     # standstill torque
//!     cargo run --bin torque-tune-check -- --strict      # exit 1 if a lever has no effect

use std::fs;
use std::path::{Path, PathBuf};

use torque::daemon;
use torque::paths;
use torque::tuning::{self, Values};

const DEFAULT_SPEED: f64 = 100.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Binary,
    Level,
    Ms,
}

struct Row {
    key: &'static str,
    probe: &'static str,
    kind: Kind,
    metric: fn(&Values, f64) -> f64,
}

fn clamp(value: f64, low: f64, high: f64) -> f64 {
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

// ---- uinput-ff-proxy.c -----------------------------------------------------
fn speed_gain(kmh: f64) -> f64 {
    if kmh < 0.0 {
        return 1.0;
    }
    if kmh <= 15.0 {
        return 0.55;
    }
    if kmh <= 120.0 {
        return 0.55 + (kmh - 15.0) / (120.0 - 15.0) * (1.0 - 0.55);
    }
    if kmh <= 220.0 {
        return 1.0 + (kmh - 120.0) / (220.0 - 120.0) * 0.40;
    }
    1.40
}

fn shape_mag(mut a: f64, cfg: &Values) -> f64 {
    let gamma = cfg["GAMMA"];
    if gamma > 0.0 && gamma != 1.0 {
        a = a.powf(gamma);
    }
    let minforce = cfg["MINFORCE"];
    if minforce > 0.0 {
        a *= 1.0 + minforce * (1.0 - a) * (1.0 - a);
    }
    let boost = cfg["BOOST"];
    if boost > 0.0 && boost != 1.0 {
        a *= boost;
    }
    let knee = cfg["KNEE"];
    if knee < 0.999 && a > knee {
        let t = (a - knee) / (1.0 - knee);
        a = knee + (1.0 - knee) * (t / (1.0 + t));
    }
    a.min(1.0)
}

/// Steady-state level after DC removal, shaping and speed compensation.
fn constant_level(level: f64, cfg: &Values, speed: f64) -> f64 {
    let mut v = clamp(level / 32767.0, -1.0, 1.0);
    if v.abs() < 0.0005 {
        return level;
    }
    // apply_dc() settles with the follower sitting on the target, so the
    // steady component is scaled by (1 - DC).
    v *= 1.0 - clamp(cfg["DC"], 0.0, 1.0);
    let sign = if v < 0.0 { -1.0 } else { 1.0 };
    let a = (shape_mag(v.abs(), cfg) * speed_gain(speed)).min(1.0);
    (sign * a * 32767.0).round()
}

// ---- torque-auto.c --------------------------------------------------------
fn autocenter_level(pos: f64, vel: f64, cfg: &Values, loss: f64) -> f64 {
    let idle = 0.008;
    let mut ac = clamp(cfg["AUTOCENTER"], 0.0, 1.0);
    // Grip decides how much of the slider is used: full grip is the slider,
    // a fully lost tyre gets 1.75x of it, never more than a full-scale slider.
    ac = (ac * (1.0 + 0.75 * clamp(loss, 0.0, 1.0))).min(1.0);
    let apos = pos.abs();
    let mut torque = 0.0;
    if apos > idle {
        let a = ((apos - idle) / (0.75 - idle)).min(1.0);
        let mag = ac * a.powf(0.4);
        let limit = (0.45 * ac).max(mag);
        let mut mag = mag.min(limit); // no standing-still boost while moving
        mag = mag.max(0.12 * ac); // the floor scales with the slider
        torque = if pos > 0.0 { -mag } else { mag };
    }
    torque -= (0.25 + clamp(cfg["DAMPER"], 0.0, 1.0) * 1.5) * vel * 0.9;
    torque = clamp(torque, -1.0, 1.0);
    (torque.abs() * 32000.0).trunc()
}

fn kerb_level(vert: f64, surface: i32, cfg: &Values, speed: f64) -> f64 {
    let k = clamp(cfg["KERB"], 0.0, 4.0);
    if k <= 0.0 || speed <= cfg["KERB_SPEED"] || !(surface == 5 || surface == 6) {
        return 0.0;
    }
    let mut rough = 0.0;
    if vert > cfg["KERB_THRESH"] {
        rough = clamp(
            (vert - cfg["KERB_THRESH"]) / cfg["KERB_SPAN"].max(0.1),
            0.0,
            1.0,
        );
    }
    let target = rough.max(clamp(cfg["KERB_FLOOR"], 0.0, 1.0));
    ((cfg["KERB_BASE"] + target * cfg["KERB_AMP"]) * k)
        .min(32767.0)
        .trunc()
}

fn offtrack_level(surface: i32, cfg: &Values, speed: f64) -> f64 {
    let k = clamp(cfg["KERB"], 0.0, 4.0);
    if k <= 0.0 || speed <= cfg["KERB_SPEED"] || !(2..=4).contains(&surface) {
        return 0.0;
    }
    let own = if surface <= 3 {
        cfg["GRASS"]
    } else {
        cfg["GRAVEL"]
    };
    ((cfg["KERB_BASE"] + cfg["KERB_AMP"]) * k * cfg["SURFACE"] * own)
        .min(32767.0)
        .trunc()
}

fn impact_level(mag: f64, drop: f64, cfg: &Values) -> f64 {
    let level = 6000.0 + (mag - 20.0) * 180.0 + drop * 700.0;
    let level = clamp(level, 6000.0, 20000.0).trunc();
    (level * clamp(cfg["IMPACT"], 0.0, 3.0)).trunc()
}

fn slide_level(slip: f64, cfg: &Values) -> f64 {
    let amount = clamp(
        (slip - cfg["SLIP_THRESH"]) / cfg["SLIP_SPAN"].max(0.1),
        0.0,
        1.0,
    );
    ((400.0 + amount * 9000.0) * clamp(cfg["SLIP"], 0.0, 3.0))
        .min(14000.0)
        .trunc()
}

fn spin_level(lon: f64, cfg: &Values) -> f64 {
    let amount = clamp((lon - cfg["SPIN_THRESH"]) / 5.0, 0.0, 1.0);
    ((400.0 + amount * 9000.0) * clamp(cfg["SPIN"], 0.0, 3.0))
        .min(14000.0)
        .trunc()
}

/// Weight the sidecar adds while grip is missing, at a given lock.
///
/// The peak is the car's recent cornering torque in Nm and the speed is in m/s;
/// a car and a speed are what makes the row a real number.
fn tyre_weight_level(cfg: &Values, pos: f64) -> f64 {
    let (peak, speed): (f64, f64) = (20.0, 33.3);
    let idle = 0.008;
    let tyre = clamp(cfg["TYRE_WEIGHT"], 0.0, 1.5);
    let lf = clamp((pos.abs() - idle) / (0.75 - idle), 0.0, 1.0);
    let haven = 0.55 + 0.45 * (peak / 20.0).min(1.0);
    let mut sf = clamp(speed / 25.0, 0.0, 1.0);
    if speed > 33.0 {
        sf *= 1.0 - ((speed - 33.0) / 30.0).min(0.40);
    }
    let mut weight = tyre * haven * sf * (0.45 + 0.35 * lf);
    let knee = clamp(cfg["TYRE_KNEE"], 0.05, 0.94);
    if pos.abs() > knee {
        let over = ((pos.abs() - knee) / (0.95 - knee)).min(1.0);
        weight += tyre * haven * 0.55 * over;
    }
    (weight.min(1.0) * 32000.0).trunc()
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            key: "INVERT",
            probe: "game torque sign",
            kind: Kind::Binary,
            metric: |c, _| if c["INVERT"] >= 0.5 { 1.0 } else { 0.0 },
        },
        Row {
            key: "GAIN",
            probe: "device gain",
            kind: Kind::Level,
            metric: |c, _| (c["GAIN"] * 32767.0).trunc(),
        },
        Row {
            key: "DC",
            probe: "constant 61%",
            kind: Kind::Level,
            metric: |c, s| constant_level(20000.0, c, s),
        },
        Row {
            key: "SLEW",
            probe: "time to full scale",
            kind: Kind::Ms,
            metric: |c, _| {
                if c["SLEW"] > 0.0 {
                    (32767.0 / c["SLEW"] * 1000.0).trunc()
                } else {
                    54.0
                }
            },
        },
        Row {
            key: "MINFORCE",
            probe: "constant 9%",
            kind: Kind::Level,
            metric: |c, s| constant_level(3000.0, c, s),
        },
        Row {
            key: "GAMMA",
            probe: "constant 37%",
            kind: Kind::Level,
            metric: |c, s| constant_level(12000.0, c, s),
        },
        Row {
            key: "BOOST",
            probe: "constant 49%",
            kind: Kind::Level,
            metric: |c, s| constant_level(16000.0, c, s),
        },
        Row {
            key: "KNEE",
            probe: "constant 92%",
            kind: Kind::Level,
            metric: |c, s| constant_level(30000.0, c, s),
        },
        Row {
            key: "RELEASE",
            probe: "texture decay time",
            kind: Kind::Ms,
            metric: |c, _| if c["RELEASE"] > 20.0 { c["RELEASE"] } else { 120.0 },
        },
        Row {
            key: "AUTOCENTER",
            probe: "half lock, still",
            kind: Kind::Level,
            metric: |c, _| autocenter_level(0.5, 0.0, c, 0.0),
        },
        Row {
            key: "DAMPER",
            probe: "half lock, moving",
            kind: Kind::Level,
            metric: |c, _| (((0.25 + c["DAMPER"] * 1.5) * 2.0 * 0.9).min(1.0) * 32000.0).trunc(),
        },
        Row {
            key: "TYRE_WEIGHT",
            probe: "grip loss, half lock",
            kind: Kind::Level,
            metric: |c, _| tyre_weight_level(c, 0.5),
        },
        Row {
            key: "TYRE_KNEE",
            probe: "grip loss, 80% lock",
            kind: Kind::Level,
            metric: |c, _| tyre_weight_level(c, 0.8),
        },
        Row {
            key: "TYRE_RELEASE",
            probe: "weight return time",
            kind: Kind::Ms,
            metric: |c, _| c["TYRE_RELEASE"],
        },
        Row {
            key: "KERB",
            probe: "rumble strip, vert 20",
            kind: Kind::Level,
            metric: |c, s| kerb_level(20.0, 6, c, s),
        },
        Row {
            key: "KERB_THRESH",
            probe: "rumble strip, vert 20",
            kind: Kind::Level,
            metric: |c, s| kerb_level(20.0, 6, c, s),
        },
        Row {
            key: "KERB_SPAN",
            probe: "rumble strip, vert 20",
            kind: Kind::Level,
            metric: |c, s| kerb_level(20.0, 6, c, s),
        },
        Row {
            key: "KERB_FREQ",
            probe: "texture period",
            kind: Kind::Ms,
            metric: |c, _| c["KERB_FREQ"],
        },
        Row {
            key: "KERB_SPEED",
            probe: "moves at 100 km/h",
            kind: Kind::Binary,
            metric: |c, _| if 100.0 > c["KERB_SPEED"] { 1.0 } else { 0.0 },
        },
        Row {
            key: "KERB_FLOOR",
            probe: "strip below threshold",
            kind: Kind::Level,
            metric: |c, s| kerb_level(3.0, 6, c, s),
        },
        Row {
            key: "KERB_BASE",
            probe: "rumble strip, vert 20",
            kind: Kind::Level,
            metric: |c, s| kerb_level(20.0, 6, c, s),
        },
        Row {
            key: "KERB_AMP",
            probe: "rumble strip, vert 20",
            kind: Kind::Level,
            metric: |c, s| kerb_level(20.0, 6, c, s),
        },
        Row {
            key: "SURFACE",
            probe: "gravel at 100 km/h",
            kind: Kind::Level,
            metric: |c, s| offtrack_level(4, c, s),
        },
        Row {
            key: "GRASS",
            probe: "grass at 100 km/h",
            kind: Kind::Level,
            metric: |c, s| offtrack_level(3, c, s),
        },
        Row {
            key: "GRAVEL",
            probe: "gravel at 100 km/h",
            kind: Kind::Level,
            metric: |c, s| offtrack_level(4, c, s),
        },
        Row {
            key: "SURFACE_FREQ",
            probe: "texture period",
            kind: Kind::Ms,
            metric: |c, _| c["SURFACE_FREQ"],
        },
        Row {
            key: "IMPACT",
            probe: "40 m/s², 2 m/s drop",
            kind: Kind::Level,
            metric: |c, _| impact_level(40.0, 2.0, c),
        },
        Row {
            key: "IMPACT_THRESH",
            probe: "trigger at 25 m/s²",
            kind: Kind::Binary,
            metric: |c, _| if 25.0 > c["IMPACT_THRESH"] { 1.0 } else { 0.0 },
        },
        Row {
            key: "IMPACT_DROP",
            probe: "trigger at 5 m/s drop",
            kind: Kind::Binary,
            metric: |c, _| if 5.0 > c["IMPACT_DROP"] { 1.0 } else { 0.0 },
        },
        Row {
            key: "IMPACT_MS",
            probe: "impact length",
            kind: Kind::Ms,
            metric: |c, _| c["IMPACT_MS"],
        },
        Row {
            key: "IMPACT_COOL",
            probe: "cooldown",
            kind: Kind::Ms,
            metric: |c, _| c["IMPACT_COOL"],
        },
        Row {
            key: "SLIP",
            probe: "slide, 5° slip",
            kind: Kind::Level,
            metric: |c, _| slide_level(5.0, c),
        },
        Row {
            key: "SLIP_THRESH",
            probe: "slide, 5° slip",
            kind: Kind::Level,
            metric: |c, _| slide_level(5.0, c),
        },
        Row {
            key: "SLIP_SPAN",
            probe: "slide, 5° slip",
            kind: Kind::Level,
            metric: |c, _| slide_level(5.0, c),
        },
        Row {
            key: "SLIP_FREQ",
            probe: "texture period",
            kind: Kind::Ms,
            metric: |c, _| c["SLIP_FREQ"],
        },
        Row {
            key: "SPIN",
            probe: "spin, lon 6",
            kind: Kind::Level,
            metric: |c, _| spin_level(6.0, c),
        },
        Row {
            key: "SPIN_THRESH",
            probe: "spin, lon 6",
            kind: Kind::Level,
            metric: |c, _| spin_level(6.0, c),
        },
        Row {
            key: "SPIN_FREQ",
            probe: "texture period",
            kind: Kind::Ms,
            metric: |c, _| c["SPIN_FREQ"],
        },
        Row {
            key: "TRACTION",
            probe: "pull, tmag 8000",
            kind: Kind::Level,
            metric: |c, _| (8000.0 * c["TRACTION"]).min(14000.0).trunc(),
        },
    ]
}

fn fmt(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.2}")
    }
}

fn sweep(row: &Row, cfg: &Values, speed: f64) -> (Vec<f64>, Vec<f64>) {
    let spec = tuning::spec(row.key).expect("row key in the tuning table");
    let (low, high) = (spec.min, spec.max);
    let mut points = Vec::with_capacity(21);
    let mut values = Vec::with_capacity(21);
    for index in 0..21 {
        let point = low + (high - low) * f64::from(index) / 20.0;
        let mut probe = cfg.clone();
        probe.insert(spec.key, point);
        points.push(point);
        values.push((row.metric)(&probe, speed));
    }
    (points, values)
}

fn verdict(kind: Kind, points: &[f64], values: &[f64]) -> String {
    if kind == Kind::Binary {
        for index in 1..values.len() {
            if values[index] != values[index - 1] {
                return format!("switch {}→{}", fmt(points[index - 1]), fmt(points[index]));
            }
        }
        return format!(
            "stuck {}",
            if values[0] != 0.0 { "on" } else { "off" }
        );
    }

    if values.iter().all(|value| *value == values[0]) {
        return "NO EFFECT".to_string();
    }
    // A flat run needs at least two consecutive samples; a single endpoint is
    // not a dead part of the range.
    let mut prefix = 1;
    while prefix < values.len() && values[prefix] == values[0] {
        prefix += 1;
    }
    let mut suffix = 1;
    while suffix < values.len() && values[values.len() - 1 - suffix] == values[values.len() - 1] {
        suffix += 1;
    }
    let mut flat = Vec::new();
    if prefix > 1 {
        flat.push(format!("flat ≤{}", fmt(points[prefix - 1])));
    }
    if suffix > 1 {
        flat.push(format!("flat ≥{}", fmt(points[values.len() - suffix])));
    }
    if flat.is_empty() {
        "works".to_string()
    } else {
        format!("partial: {}", flat.join(", "))
    }
}

// ---- the running bridge ---------------------------------------------------
fn tail_or_head(path: &Path, max: usize, from_start: bool) -> Option<String> {
    let data = fs::read(path).ok()?;
    let slice = if from_start {
        &data[..data.len().min(max)]
    } else {
        &data[data.len().saturating_sub(max)..]
    };
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn last_matching(path: &Path, prefix: &str) -> Option<String> {
    let text = tail_or_head(path, 262_144, false)?;
    text.lines()
        .rev()
        .find(|line| line.starts_with(prefix))
        .map(str::to_string)
}

/// The daemons log their startup tuning once, at the top of the log.
fn first_matching(path: &Path, prefix: &str) -> Option<String> {
    let text = tail_or_head(path, 8192, true)?;
    text.lines()
        .find(|line| line.starts_with(prefix))
        .map(str::to_string)
}

/// The number that follows `key` on a log line, e.g. `gain=0.61`.
fn number_after(line: &str, key: &str) -> Option<f64> {
    let start = line.find(key)? + key.len();
    let rest = &line[start..];
    let end = rest
        .find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn process_start_epoch(pid: i32) -> Option<f64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks: f64 = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
    let btime: f64 = fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    // SAFETY: sysconf only reads a constant.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    Some(btime + ticks / hz)
}

fn main() {
    let mut config: Option<PathBuf> = None;
    let mut speed = DEFAULT_SPEED;
    let mut strict = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => config = args.next().map(PathBuf::from),
            "--speed" => {
                if let Some(value) = args.next().and_then(|value| value.parse().ok()) {
                    speed = value;
                }
            }
            "--strict" => strict = true,
            "--help" | "-h" => {
                println!(
                    "usage: torque-tune-check [--config FILE] [--speed KMH] [--strict]\n\
                     \n\
                     Sweeps every tuning lever across its range and prints the force it\n\
                     produces for a stated probe, then reports what the running bridge\n\
                     actually loaded."
                );
                return;
            }
            other => {
                eprintln!("torque-tune-check: unknown argument {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    let path = config
        .or_else(|| paths::tune_file().ok())
        .unwrap_or_default();
    let cfg = tuning::read(&path);

    println!("Torque TUNE IMPACT — one setting swept, everything else at the file value");
    println!("speed probe {speed} km/h; no game or wheel movement needed\n");

    let mut broken: Vec<&'static str> = Vec::new();
    let mut group = "";
    let header = format!(
        "  {:<18}{:>7}  {:<12}{:<24}{:<16}verdict",
        "setting", "value", "range", "probe", "output"
    );
    for row in rows() {
        let spec = tuning::spec(row.key).expect("row key in the tuning table");
        if spec.group != group {
            if !group.is_empty() {
                println!();
            }
            println!("{}", spec.group);
            println!("{header}");
            group = spec.group;
        }
        let (points, values) = sweep(&row, &cfg, speed);
        let result = verdict(row.kind, &points, &values);
        if result.starts_with("NO EFFECT") || result.starts_with("stuck") {
            broken.push(row.key);
        }
        let range = format!("{}..{}", fmt(spec.min), fmt(spec.max));
        let low = values.iter().copied().fold(f64::INFINITY, f64::min);
        let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mut output = if row.kind == Kind::Binary {
            "on/off".to_string()
        } else {
            format!("{} → {}", fmt(low), fmt(high))
        };
        if row.kind == Kind::Ms {
            output.push_str(" ms");
        }
        println!(
            "  {:<18}{:>7.2}  {:<12}{:<24}{:<16}{}",
            spec.label, cfg[row.key], range, row.probe, output, result
        );
    }

    println!("\nRUNNING BRIDGE");
    let proxy_log = paths::log_file("uinput.log").unwrap_or_default();
    let sidecar_log = paths::log_file("auto.log").unwrap_or_default();

    let proxy = last_matching(&proxy_log, "tuning:").or_else(|| first_matching(&proxy_log, "tuning:"));
    let stats = last_matching(&proxy_log, "stats:");
    let sidecar = last_matching(&sidecar_log, "auto: steer=");

    if let Some(line) = &proxy {
        println!("  proxy   {}", line.trim());
        let loaded = [
            ("INVERT", "invert="),
            ("SLEW", "slew="),
            ("DC", "dc="),
            ("MINFORCE", "minforce="),
            ("GAMMA", "gamma="),
            ("BOOST", "boost="),
            ("KNEE", "knee="),
        ];
        let mut seen = 0;
        let mut stale = Vec::new();
        for (key, marker) in loaded {
            let Some(value) = number_after(line, marker) else {
                continue;
            };
            seen += 1;
            if (value - cfg[key]).abs() > 0.02 {
                stale.push(key);
            }
        }
        if seen == loaded.len() && !stale.is_empty() {
            println!(
                "  ! file and running proxy differ for {} — apply live or restart the bridge",
                stale.join(", ")
            );
        }
    } else {
        println!("  proxy   no tuning line in {}", proxy_log.display());
    }

    if let Some(line) = &stats {
        let types = ["const:", "per:", "cond:", "oth:"]
            .iter()
            .map(|marker| number_after(line, marker))
            .collect::<Option<Vec<f64>>>();
        if let Some(numbers) = types {
            let (constant, periodic, condition, other) = (
                numbers[0] as i64,
                numbers[1] as i64,
                numbers[2] as i64,
                numbers[3] as i64,
            );
            let effects = number_after(line, "effects=").map(|value| value as i64);
            println!(
                "  traffic constant={constant} periodic={periodic} condition={condition} other={other}{}",
                effects.map(|value| format!(" effects={value}")).unwrap_or_default()
            );
            if condition == 0 {
                println!("  ! no condition effects arrive: spring/damper modes are inert");
            }
            if periodic == 0 && other == 0 {
                println!("  ! no periodic/ramp effects arrive: texture-only levers cannot be felt");
            }
        }
    } else {
        println!("  proxy   no stats line in {}", proxy_log.display());
    }

    if let Some(line) = &sidecar {
        println!("  sidecar {}", line.trim());
        if let Some(gain) = number_after(line, "gain=") {
            if (gain - cfg["GAIN"]).abs() > 0.02 {
                println!(
                    "  ! sidecar gain={gain} differs from GAIN={:.2} — apply live or restart the bridge",
                    cfg["GAIN"]
                );
            }
        }
    } else {
        println!("  sidecar no status line in {}", sidecar_log.display());
    }

    if let Ok(dir) = paths::daemons_dir() {
        for (label, comm, binary) in [
            ("proxy", daemon::PROXY_COMM, "uinput-ff-proxy"),
            ("sidecar", daemon::SIDECAR_COMM, "torque-auto"),
        ] {
            let Ok(built) = fs::metadata(dir.join(binary)).and_then(|meta| meta.modified()) else {
                continue;
            };
            let Ok(built) = built.duration_since(std::time::UNIX_EPOCH) else {
                continue;
            };
            let built = built.as_secs_f64();
            for pid in daemon::pids_named(comm) {
                let Some(started) = process_start_epoch(pid) else {
                    continue;
                };
                if started + 1.0 < built {
                    println!(
                        "  ! {label} pid {pid} started before {binary} was extracted — restart the bridge to run the current code"
                    );
                }
            }
        }
    }

    println!("\nA row is the predicted force for its probe. 'flat' means part of the range makes no difference.");
    if !broken.is_empty() {
        println!("No-effect levers: {}", broken.join(", "));
    }
    if strict && !broken.is_empty() {
        std::process::exit(1);
    }
}
