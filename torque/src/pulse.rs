//! `torque pulse`: a short constant force, replacing `ffkick2`.

use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;

use crate::{paths, tuning};
use crate::paths::Result;

const FF_CONSTANT: u16 = 0x52;
const FF_GAIN: u16 = 0x5c;
const EV_FF: u16 = 0x15;
const EVIOCSFF: libc::c_ulong = 0x4030_4580;
const EVIOCRMFF: libc::c_ulong = 0x4004_4581;

#[repr(C)]
#[derive(Clone, Copy)]
struct TimeVal {
    seconds: i64,
    microseconds: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    time: TimeVal,
    type_: u16,
    code: u16,
    value: i32,
}

/// struct ff_effect on x86_64: 14 bytes of header, padded to the 8-byte aligned
/// union at offset 16, 32 bytes of union, 48 total.
#[repr(C)]
struct FfEffect {
    type_: u16,
    id: i16,
    direction: u16,
    trigger_button: u16,
    trigger_interval: u16,
    replay_length: u16,
    replay_delay: u16,
    _pad: [u8; 2],
    constant_level: i16,
    attack_length: u16,
    attack_level: u16,
    fade_length: u16,
    fade_level: u16,
    _tail: [u8; 22],
}

impl FfEffect {
    fn constant(level: i16, length_ms: u16) -> Self {
        let mut effect: Self = unsafe { std::mem::zeroed() };
        effect.type_ = FF_CONSTANT;
        effect.id = -1;
        // A wheel ignores a constant effect with direction 0. 0x4000 is the
        // forward direction the G29 and ff_memless expect for a usable force.
        effect.direction = 0x4000;
        effect.replay_length = length_ms;
        effect.constant_level = level;
        effect
    }
}

/// Send a constant force to a device node for `ms` milliseconds.
pub fn send(device: &str, level: i16, ms: u64) -> Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .map_err(|error| format!("cannot open {device}: {error}"))?;
    let fd = file.as_raw_fd();
    // A pulse is an output test: do not let a wheel whose master gain was left
    // at zero (or very low) report success without moving. Restore the normal
    // configured gain after the test.
    let configured_gain = configured_gain();
    let _ = write_gain(fd, 1.0, device);
    let mut effect = FfEffect::constant(level, ms.min(u16::MAX as u64) as u16);
    if unsafe { libc::ioctl(fd, EVIOCSFF, &mut effect as *mut FfEffect) } < 0 {
        let _ = write_gain(fd, configured_gain, device);
        return Err(format!(
            "EVIOCSFF on {device}: {}",
            std::io::Error::last_os_error()
        ));
    }
    let play = InputEvent {
        time: TimeVal {
            seconds: 0,
            microseconds: 0,
        },
        type_: EV_FF,
        code: effect.id as u16,
        value: 1,
    };
    write_event(fd, &play, device)?;
    std::thread::sleep(std::time::Duration::from_millis(ms));
    let stop = InputEvent {
        value: 0,
        ..play
    };
    let _ = write_event(fd, &stop, device);
    unsafe {
        libc::ioctl(fd, EVIOCRMFF, effect.id as libc::c_int);
    }
    let _ = write_gain(fd, configured_gain, device);
    println!(
        "Torque: pulse sent to {device} (level {level}, {ms} ms, effect {})",
        effect.id
    );
    Ok(())
}

fn configured_gain() -> f32 {
    paths::tune_file()
        .ok()
        .and_then(|path| tuning::read(&path).get("GAIN").copied())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0) as f32
}

fn write_gain(fd: i32, gain: f32, device: &str) -> Result<()> {
    let event = InputEvent {
        time: TimeVal {
            seconds: 0,
            microseconds: 0,
        },
        type_: EV_FF,
        code: FF_GAIN,
        value: (gain.clamp(0.0, 1.0) * 65535.0) as i32,
    };
    write_event(fd, &event, device)
}

fn write_event(fd: i32, event: &InputEvent, device: &str) -> Result<()> {
    let bytes = unsafe {
        std::slice::from_raw_parts(
            event as *const InputEvent as *const u8,
            std::mem::size_of::<InputEvent>(),
        )
    };
    let written = unsafe { libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
    if written < 0 {
        return Err(format!(
            "cannot play effect on {device}: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}
