//! Wheel detection.
//!
//! Nothing here knows about a particular wheel: every FF device is an evdev
//! node with a non-empty `capabilities/ff`. The virtual wheel the bridge makes
//! looks exactly like the real one, so it is excluded by its sysfs path.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

const DEVICES_FILE: &str = "/proc/bus/input/devices";
const SYS_INPUT: &str = "/sys/class/input";
const SYS_HIDRAW: &str = "/sys/class/hidraw";

const ABS_X: u32 = 0x00;
const FF_SPRING: u32 = 0x53;
const FF_DAMPER: u32 = 0x55;

#[derive(Clone, Debug, Default)]
pub struct Wheel {
    pub event: String,
    pub name: String,
    pub vendor: String,
    pub product: String,
    pub phys: String,
    pub driver: String,
    pub hidraw: String,
    pub js: String,
    pub ff_bits: Vec<u32>,
    pub abs_x: Option<(i32, i32)>,
}

impl Wheel {
    pub fn id(&self) -> String {
        format!("{}:{}", self.vendor, self.product)
    }

    pub fn label(&self) -> String {
        let mut parts = vec![if self.name.is_empty() {
            self.event.clone()
        } else {
            self.name.clone()
        }];
        if !self.id().trim_matches(':').is_empty() {
            parts.push(self.id());
        }
        if !self.driver.is_empty() {
            parts.push(self.driver.clone());
        }
        parts.join("  ·  ")
    }

    /// True when the driver advertises condition effects at all.
    pub fn native_conditions(&self) -> bool {
        self.ff_bits
            .iter()
            .any(|bit| *bit == FF_SPRING || *bit == FF_DAMPER)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "event": self.event,
            "name": self.name,
            "vendor": self.vendor,
            "product": self.product,
            "phys": self.phys,
            "driver": self.driver,
            "hidraw": self.hidraw,
            "js": self.js,
            "abs_x": self.abs_x,
            "label": self.label(),
        })
    }
}

fn sysfs_text(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

fn bits(text: &str) -> Vec<u32> {
    let mut found = Vec::new();
    for (index, word) in text.split_whitespace().enumerate() {
        let Ok(value) = u64::from_str_radix(word, 16) else {
            continue;
        };
        for bit in 0..64 {
            if value >> bit & 1 == 1 {
                found.push(index as u32 * 64 + bit as u32);
            }
        }
    }
    found
}

fn read_blocks() -> Vec<HashMap<char, String>> {
    let Ok(text) = fs::read_to_string(DEVICES_FILE) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    for raw in text.split("\n\n") {
        let mut info = HashMap::new();
        let mut name = String::new();
        for line in raw.lines() {
            let mut chars = line.chars();
            let key = match chars.next() {
                Some(key) => key,
                None => continue,
            };
            if chars.next() != Some(':') {
                continue;
            }
            let rest = chars.as_str().trim();
            let value = match rest.split_once('=') {
                Some((_prefix, value)) => value.trim().to_string(),
                None => rest.to_string(),
            };
            if key == 'N' {
                name = value.trim().trim_matches('"').to_string();
            }
            info.insert(key, value);
        }
        let Some(device_name) = info.get(&'N') else {
            continue;
        };
        let _ = device_name;
        info.insert('n', name);
        blocks.push(info);
    }
    blocks
}

fn event_node(block: &HashMap<char, String>) -> String {
    let handlers = block.get(&'H').cloned().unwrap_or_default();
    for handler in handlers.split_whitespace() {
        if let Some(number) = handler.strip_prefix("event") {
            if number.chars().all(|c| c.is_ascii_digit()) {
                return format!("/dev/input/{handler}");
            }
        }
    }
    String::new()
}

fn js_node(block: &HashMap<char, String>) -> String {
    let handlers = block.get(&'H').cloned().unwrap_or_default();
    for handler in handlers.split_whitespace() {
        if let Some(number) = handler.strip_prefix("js") {
            if number.chars().all(|c| c.is_ascii_digit()) {
                return format!("/dev/input/{handler}");
            }
        }
    }
    String::new()
}

fn is_virtual(block: &HashMap<char, String>) -> bool {
    let sysfs = block.get(&'S').cloned().unwrap_or_default();
    if sysfs.starts_with("/devices/virtual") {
        return true;
    }
    block
        .get(&'P')
        .map(|phys| phys.trim().is_empty())
        .unwrap_or(true)
}

fn driver_name(event: &str) -> String {
    let candidates = [
        format!("{SYS_INPUT}/{event}/device/device/driver"),
        format!("{SYS_INPUT}/{event}/device/driver"),
    ];
    for candidate in candidates {
        if let Ok(target) = fs::canonicalize(&candidate) {
            if let Some(name) = target.file_name().and_then(|name| name.to_str()) {
                return name.to_string();
            }
        }
    }
    String::new()
}

struct HidrawInfo {
    node: String,
    hid_id: String,
    phys: String,
}

fn hidraw_map() -> Vec<HidrawInfo> {
    let Ok(entries) = fs::read_dir(SYS_HIDRAW) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let uevent = match fs::read_to_string(entry.path().join("device/uevent")) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let mut values: HashMap<String, String> = HashMap::new();
        for line in uevent.lines() {
            if let Some((key, value)) = line.split_once('=') {
                values.insert(key.trim().to_string(), value.trim().to_string());
            }
        }
        found.push(HidrawInfo {
            node: format!("/dev/{}", entry.file_name().to_string_lossy()),
            hid_id: values.get("HID_ID").cloned().unwrap_or_default(),
            phys: values.get("HID_PHYS").cloned().unwrap_or_default(),
        });
    }
    found
}

fn hidraw_for(hidraws: &[HidrawInfo], vendor: &str, product: &str, phys: &str) -> String {
    if !phys.is_empty() {
        if let Some(entry) = hidraws.iter().find(|entry| entry.phys == phys) {
            return entry.node.clone();
        }
    }
    for entry in hidraws {
        let parts: Vec<&str> = entry.hid_id.split(':').collect();
        if parts.len() != 3 {
            continue;
        }
        let parsed: Option<Vec<u32>> = parts
            .iter()
            .map(|part| u32::from_str_radix(part, 16).ok())
            .collect();
        let Some(parsed) = parsed else { continue };
        if parsed[0] != 3 {
            continue;
        }
        if format!("{:04x}", parsed[1]) == vendor && format!("{:04x}", parsed[2]) == product {
            return entry.node.clone();
        }
    }
    String::new()
}

fn abs_info(path: &Path, code: u32) -> Option<[i32; 6]> {
    use std::os::unix::io::AsRawFd;
    let file = fs::OpenOptions::new().read(true).open(path).ok()?;
    // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution.
    let request: libc::c_ulong = 0x8000_0000u64
        | (24u64 << 16)
        | ((b'E' as u64) << 8)
        | (0x40 + code as u64);
    let mut info = [0i32; 6];
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), request, info.as_mut_ptr()) };
    if rc < 0 {
        return None;
    }
    Some(info)
}

fn abs_value(path: &Path, code: u32) -> Option<(i32, i32)> {
    let info = abs_info(path, code)?;
    Some((info[1], info[2]))
}

/// The wheel's current steering position and its own full range.
///
/// This reads the evdev node directly, so it also works when LMU and the
/// telemetry bridge are not running.
pub fn position(event: &str) -> Option<(i32, (i32, i32))> {
    let info = abs_info(Path::new(event), ABS_X)?;
    Some((info[0], (info[1], info[2])))
}

/// Every physical force-feedback device, wheel-like first.
pub fn detect() -> Vec<Wheel> {
    let blocks = read_blocks();
    let hidraws = hidraw_map();

    // Devices that belong to one physical unit (same P: physical path) are
    // grouped so the joystick node can be found next to the event node.
    let mut groups: HashMap<String, Vec<&HashMap<char, String>>> = HashMap::new();
    for block in &blocks {
        let phys = block.get(&'P').cloned().unwrap_or_default();
        let key = if phys.trim().is_empty() {
            format!("@{}", block.get(&'S').cloned().unwrap_or_default())
        } else {
            phys
        };
        groups.entry(key).or_default().push(block);
    }

    let mut wheels: Vec<Wheel> = Vec::new();
    for group in groups.values() {
        for block in group {
            let event = event_node(block);
            if event.is_empty() || is_virtual(block) {
                continue;
            }
            let event_name = Path::new(&event)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let ff_bits = bits(&sysfs_text(
                &PathBuf::from(SYS_INPUT)
                    .join(event_name)
                    .join("device/capabilities/ff"),
            ));
            if ff_bits.is_empty() {
                continue;
            }
            if wheels.iter().any(|wheel| wheel.event == event) {
                continue;
            }
            let identity = block.get(&'I').cloned().unwrap_or_default();
            let vendor = identity
                .split_whitespace()
                .find_map(|part| part.strip_prefix("Vendor="))
                .and_then(|value| u32::from_str_radix(value, 16).ok())
                .map(|value| format!("{value:04x}"))
                .unwrap_or_default();
            let product = identity
                .split_whitespace()
                .find_map(|part| part.strip_prefix("Product="))
                .and_then(|value| u32::from_str_radix(value, 16).ok())
                .map(|value| format!("{value:04x}"))
                .unwrap_or_default();
            let phys = block.get(&'P').cloned().unwrap_or_default();
            let js = group
                .iter()
                .find_map(|sibling| {
                    let node = js_node(sibling);
                    if node.is_empty() {
                        None
                    } else {
                        Some(node)
                    }
                })
                .unwrap_or_default();
            wheels.push(Wheel {
                name: block
                    .get(&'n')
                    .cloned()
                    .unwrap_or_else(|| event.clone()),
                hidraw: hidraw_for(&hidraws, &vendor, &product, phys.trim()),
                driver: driver_name(event_name),
                abs_x: abs_value(Path::new(&event), ABS_X),
                event,
                vendor,
                product,
                phys: phys.trim().to_string(),
                js,
                ff_bits,
            });
        }
    }

    wheels.sort_by(|a, b| {
        (a.abs_x.is_none(), &a.event).cmp(&(b.abs_x.is_none(), &b.event))
    });
    wheels
}

pub fn find(event: &str) -> Option<Wheel> {
    detect().into_iter().find(|wheel| wheel.event == event)
}

/// The wheel to use when the user has not chosen one.
pub fn preferred(candidates: Option<&[Wheel]>) -> Option<Wheel> {
    let detected;
    let wheels: &[Wheel] = match candidates {
        Some(list) => list,
        None => {
            detected = detect();
            &detected
        }
    };
    if wheels.is_empty() {
        return None;
    }
    if let Ok(wanted) = std::env::var("TORQUE_PHYS_EVENT") {
        let wanted = wanted.trim();
        if !wanted.is_empty() {
            if let Some(wheel) = wheels.iter().find(|wheel| wheel.event == wanted) {
                return Some(wheel.clone());
            }
        }
    }
    wheels
        .iter()
        .find(|wheel| wheel.abs_x.is_some())
        .or_else(|| wheels.first())
        .cloned()
}

/// Steering as percent of the wheel's own reported range.
pub fn steer_percent(raw: i32, span: (i32, i32)) -> f32 {
    let (low, high) = span;
    let centre = (low as f64 + high as f64) / 2.0;
    let half = (high as f64 - low as f64) / 2.0;
    if half <= 0.0 {
        return 0.0;
    }
    ((raw as f64 - centre) / half * 100.0) as f32
}

/// One-line human summary used by `torque wheels`.
pub fn render_list(wheels: &[Wheel]) -> String {
    if wheels.is_empty() {
        return "no force-feedback device found\n".to_string();
    }
    let mut out = String::new();
    for wheel in wheels {
        let range = wheel
            .abs_x
            .map(|(low, high)| format!("{low}..{high}"))
            .unwrap_or_else(|| "no steering axis".to_string());
        let _ = writeln!(
            out,
            "{}  {}  driver={}  hidraw={}  js={}  range={}",
            wheel.event,
            wheel.name,
            if wheel.driver.is_empty() {
                "unknown"
            } else {
                &wheel.driver
            },
            if wheel.hidraw.is_empty() {
                "-"
            } else {
                &wheel.hidraw
            },
            if wheel.js.is_empty() { "-" } else { &wheel.js },
            range
        );
    }
    out
}
