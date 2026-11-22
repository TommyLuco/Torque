//! The control panel, ported from the PySide6 window to egui/eframe.
//!
//! Behaviour follows the reference (D7): fit-to-screen sizing, live telemetry,
//! live SIGHUP tuning, the Invert toggle, the Steam strip, folded session and
//! event cards, profile load/save/export, app settings and confirmations.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, RichText, Stroke};

use crate::daemon;
use crate::doctor;
use crate::paths::{self, Result};
use crate::profiles;
use crate::session;
use crate::steam;
use crate::tuning::{self, TuneSpec, Values};
use crate::wheels::{self, Wheel};

const BG: Color32 = Color32::from_rgb(0x0d, 0x11, 0x17);
const CARD: Color32 = Color32::from_rgb(0x14, 0x1a, 0x23);
const BORDER: Color32 = Color32::from_rgb(0x22, 0x2c, 0x3a);
const TEXT: Color32 = Color32::from_rgb(0xdb, 0xe4, 0xf0);
const BRIGHT: Color32 = Color32::from_rgb(0xf5, 0xf7, 0xfb);
const MUTED: Color32 = Color32::from_rgb(0x82, 0x91, 0xa5);
const DIM: Color32 = Color32::from_rgb(0x70, 0x81, 0x96);
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb9, 0x4a);
const AMBER_BRIGHT: Color32 = Color32::from_rgb(0xff, 0xcb, 0x62);
const AMBER_BG: Color32 = Color32::from_rgb(0x2a, 0x22, 0x12);
const GREEN: Color32 = Color32::from_rgb(0x70, 0xe6, 0xa8);
const GREEN_BG: Color32 = Color32::from_rgb(0x10, 0x26, 0x1d);
const RED: Color32 = Color32::from_rgb(0xff, 0x9b, 0x9b);
const RED_BG: Color32 = Color32::from_rgb(0x2c, 0x18, 0x1c);
const OFF: Color32 = Color32::from_rgb(0x7e, 0x8e, 0xa3);
const OFF_BG: Color32 = Color32::from_rgb(0x1a, 0x20, 0x29);
const BUTTON: Color32 = Color32::from_rgb(0x1a, 0x24, 0x30);
const BUTTON_HOVER: Color32 = Color32::from_rgb(0x22, 0x32, 0x47);
const RAIL: Color32 = Color32::from_rgb(0x2b, 0x34, 0x42);

const PREFERRED_WIDTH: f32 = 1080.0;
const PREFERRED_HEIGHT: f32 = 900.0;
const CARD_ROUNDING: f32 = 10.0;
const LIVE_POLL: Duration = Duration::from_millis(50);
const TELEM_FRESH: f64 = 0.5;
const EVENT_WORDS: [&str; 5] = ["SPIN", "SCRAPE", "TRACTION", "IMPACT", "COLLISION"];
const REFRESH_CHOICES: [(u64, &str); 4] = [
    (500, "0.5 s"),
    (1000, "1 s"),
    (2000, "2 s"),
    (5000, "5 s"),
];

pub fn run() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Torque  ·  Le Mans Ultimate")
            .with_inner_size([PREFERRED_WIDTH, PREFERRED_HEIGHT])
            .with_min_inner_size([1000.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Torque",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
    .map_err(|error| format!("cannot open the panel: {error}"))
}

/// The panel's own preferences (`gui.json`), separate from the wheel tuning.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct PanelSettings {
    #[serde(default = "default_refresh")]
    refresh_ms: u64,
    #[serde(default = "default_true")]
    auto_start_bridge: bool,
    #[serde(default = "default_events")]
    events_kept: usize,
    #[serde(default)]
    always_show_steam_strip: bool,
    #[serde(default = "default_true")]
    confirm_destructive: bool,
}

fn default_refresh() -> u64 {
    1000
}
fn default_true() -> bool {
    true
}
fn default_events() -> usize {
    12
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            refresh_ms: default_refresh(),
            auto_start_bridge: true,
            events_kept: default_events(),
            always_show_steam_strip: false,
            confirm_destructive: true,
        }
    }
}

impl PanelSettings {
    /// A hand-edited file must never take the window down.
    fn normalise(&mut self) {
        if !REFRESH_CHOICES
            .iter()
            .any(|(ms, _)| *ms == self.refresh_ms)
        {
            self.refresh_ms = 1000;
        }
        self.events_kept = self.events_kept.clamp(5, 50);
    }
}

fn read_settings() -> PanelSettings {
    let mut settings = paths::settings_file()
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<PanelSettings>(&text).ok())
        .unwrap_or_default();
    settings.normalise();
    settings
}

fn save_settings_file(settings: &PanelSettings) -> Result<()> {
    let path = paths::settings_file()?;
    let text = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("cannot encode settings: {error}"))?;
    paths::write_private(&path, &format!("{text}\n"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    StopAll,
    RestartBridge,
    RestartLmu,
    RestartAll,
}

impl Action {
    fn question(self) -> &'static str {
        match self {
            Action::StopAll => {
                "Stop LMU and the FFB bridge?\n\nThe game will be closed."
            }
            Action::RestartBridge => {
                "Restart the proxy and the sidecar with the saved tuning?\n\n\
                 While LMU is running this removes the virtual wheel until the \
                 game is launched again."
            }
            Action::RestartLmu => {
                "Quit LMU and start it again through the bridge?\n\n\
                 Unsaved progress in the game will be lost."
            }
            Action::RestartAll => {
                "Restart LMU, the FFB bridge and Torque?\n\n\
                 Torque closes and reopens. Unsaved progress in the game will \
                 be lost."
            }
        }
    }
}

enum Dialog {
    None,
    Value {
        key: &'static str,
        text: String,
    },
    SaveProfile {
        name: String,
    },
    LoadProfile {
        path: String,
    },
    ExportProfile {
        path: String,
    },
    Confirm {
        action: Action,
    },
}

struct App {
    detected: Vec<Wheel>,
    wheel_index: usize,
    wheel_span: Option<(i32, i32)>,
    wheels_polled: Instant,
    profile_list: Vec<(String, String)>,
    profile_index: usize,
    slug: String,
    values: Values,
    dirty: bool,
    telemetry: Option<session::Telemetry>,
    session: Option<session::Session>,
    proxy_pids: Vec<i32>,
    sidecar_pids: Vec<i32>,
    game_running: bool,
    game_pids: Vec<i32>,
    steam_ok: bool,
    steam_installed: bool,
    events: Vec<String>,
    note: String,
    note_error: bool,
    settings: PanelSettings,
    show_settings: bool,
    show_doctor: bool,
    doctor_text: String,
    show_session: bool,
    show_events: bool,
    dialog: Dialog,
    width: f32,
    height: f32,
    fitted: bool,
    last_status: Instant,
    last_live: Instant,
    tick: u64,
    auto_start_attempted: bool,
    auto_start_due: Option<Instant>,
    auto_start_at: Option<Instant>,
    auto_start_failed: bool,
    launch_at: Option<Instant>,
    pulse_at: Option<Instant>,
    content_height: f32,
    header_height: f32,
    frames: u32,
    height_fitted: bool,
    close_after_frame: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        style(&cc.egui_ctx);
        let mut app = Self {
            detected: Vec::new(),
            wheel_index: 0,
            wheel_span: None,
            wheels_polled: Instant::now() - Duration::from_secs(10),
            profile_list: Vec::new(),
            profile_index: 0,
            slug: String::new(),
            values: tuning::defaults(),
            dirty: false,
            telemetry: None,
            session: None,
            proxy_pids: Vec::new(),
            sidecar_pids: Vec::new(),
            game_running: false,
            game_pids: Vec::new(),
            steam_ok: false,
            steam_installed: false,
            events: Vec::new(),
            note: String::new(),
            note_error: false,
            settings: read_settings(),
            show_settings: false,
            show_doctor: false,
            doctor_text: String::new(),
            show_session: false,
            show_events: false,
            dialog: Dialog::None,
            width: PREFERRED_WIDTH,
            height: PREFERRED_HEIGHT,
            fitted: false,
            last_status: Instant::now() - Duration::from_secs(5),
            last_live: Instant::now() - LIVE_POLL,
            tick: 0,
            auto_start_attempted: false,
            auto_start_due: None,
            auto_start_at: None,
            auto_start_failed: false,
            launch_at: None,
            pulse_at: None,
            content_height: 0.0,
            header_height: 0.0,
            frames: 0,
            height_fitted: false,
            close_after_frame: false,
        };
        app.refresh_wheels();
        app.refresh_profiles();
        app.load_active_tune();
        app.refresh();
        app
    }

    fn refresh_wheels(&mut self) {
        self.detected = wheels::detect();
        if self.wheel_index >= self.detected.len() {
            self.wheel_index = 0;
        }
        self.wheel_span = self
            .detected
            .get(self.wheel_index)
            .and_then(|wheel| wheel.abs_x);
    }

    fn selected_wheel(&self) -> Option<Wheel> {
        self.detected.get(self.wheel_index).cloned()
    }

    fn refresh_profiles(&mut self) {
        let _ = profiles::ensure_presets();
        let mut list = vec![(String::new(), "Auto (match my wheel)".to_string())];
        list.extend(
            profiles::all()
                .into_iter()
                .map(|(slug, profile)| (slug, profile.name)),
        );
        self.profile_index = profiles::active_slug()
            .and_then(|slug| list.iter().position(|(candidate, _)| *candidate == slug))
            .unwrap_or(0);
        self.profile_list = list;
        self.slug = profiles::resolve(self.selected_wheel().as_ref()).0;
    }

    fn load_active_tune(&mut self) {
        let profile = profiles::load(&self.slug).unwrap_or_default();
        let _ = profiles::materialise(&profile);
        self.values = paths::tune_file()
            .map(|path| tuning::read(&path))
            .unwrap_or_else(|_| tuning::defaults());
        self.dirty = false;
    }

    fn note(&mut self, text: impl Into<String>) {
        self.note = text.into();
        self.note_error = false;
    }

    fn note_error(&mut self, text: impl Into<String>) {
        self.note = text.into();
        self.note_error = true;
    }

    fn refresh(&mut self) {
        self.proxy_pids = daemon::pids_named(daemon::PROXY_COMM);
        self.sidecar_pids = daemon::pids_named(daemon::SIDECAR_COMM);
        self.game_pids = session::game_pids();
        self.game_running = !self.game_pids.is_empty();
        self.steam_ok = steam::configured();
        self.steam_installed = !steam::configs().is_empty();
        self.session = current_session();
        self.telemetry = session::telemetry_for(None);

        let kept = self.settings.events_kept;
        let mut events = Vec::new();
        for line in paths::tail_lines(&paths::log_file("auto.log").unwrap_or_default(), 400)
            .into_iter()
            .rev()
        {
            if EVENT_WORDS.iter().any(|word| line.contains(word)) {
                events.push(line);
            }
            if events.len() >= kept {
                break;
            }
        }
        events.reverse();
        self.events = events;

        self.poll_wheels();
        self.auto_start_bridge();
    }

    /// Follow a wheel being plugged in or removed, without racing edits.
    fn poll_wheels(&mut self) {
        if self.wheels_polled.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.wheels_polled = Instant::now();
        let detected = wheels::detect();
        let before: Vec<String> = self.detected.iter().map(Wheel::label).collect();
        let after: Vec<String> = detected.iter().map(Wheel::label).collect();
        if before == after {
            return;
        }
        self.detected = detected;
        if self.wheel_index >= self.detected.len() {
            self.wheel_index = 0;
        }
        self.wheel_span = self
            .detected
            .get(self.wheel_index)
            .and_then(|wheel| wheel.abs_x);
        self.refresh_profiles();
        self.load_active_tune();
        self.note("Wheel list changed; the profile was matched again.");
    }

    /// The reference panel started the bridge itself when it saw LMU.
    fn auto_start_bridge(&mut self) {
        let bridge_up = !self.proxy_pids.is_empty() && !self.sidecar_pids.is_empty();
        if !self.game_running || bridge_up || !self.settings.auto_start_bridge {
            self.auto_start_due = None;
            self.auto_start_at = None;
            self.auto_start_attempted = false;
            self.auto_start_failed = false;
            return;
        }
        if self.auto_start_attempted {
            if let Some(at) = self.auto_start_at {
                if at.elapsed() > Duration::from_secs(4) && !self.auto_start_failed {
                    self.auto_start_failed = true;
                    self.note_error(
                        "LMU is running but the bridge did not start. Check the uinput log.",
                    );
                }
            }
            return;
        }
        let now = Instant::now();
        match self.auto_start_due {
            None => {
                self.auto_start_due = Some(now + Duration::from_millis(800));
                self.note("LMU launch detected; preparing the FFB bridge…");
            }
            Some(due) if now >= due => {
                self.auto_start_attempted = true;
                self.auto_start_at = Some(now);
                self.auto_start_due = None;
                self.spawn_self(&["ensure"], "LMU detected; starting the FFB bridge…");
            }
            Some(_) => {}
        }
    }

    fn save_tune(&mut self, notify: bool) {
        match profiles::save_active_tune(&self.values, Some(&self.slug)) {
            Ok(_) => {
                let signalled = daemon::signal_reload();
                self.dirty = false;
                if notify {
                    self.note(if signalled > 0 {
                        format!("Applied live; {signalled} daemon(s) reloaded.")
                    } else {
                        "Saved. The bridge reads the file when it next starts.".to_string()
                    });
                }
            }
            Err(error) => self.note_error(format!("Could not save tuning: {error}")),
        }
    }

    fn invert(&mut self) {
        let current = self.values.get("INVERT").copied().unwrap_or(1.0) > 0.5;
        self.values.insert("INVERT", if current { 0.0 } else { 1.0 });
        match profiles::save_active_tune(&self.values, Some(&self.slug)) {
            Ok(_) => {
                let signalled = daemon::signal_reload();
                self.note(if signalled > 0 {
                    if current {
                        "FFB direction restored live."
                    } else {
                        "FFB direction inverted live."
                    }
                } else {
                    "Saved. The bridge reads the direction when it next starts."
                });
            }
            Err(error) => self.note_error(format!("Could not save FFB direction: {error}")),
        }
    }

    fn spawn_self(&mut self, args: &[&str], message: &str) -> bool {
        let exe = paths::self_binary();
        if !exe.exists() {
            self.note_error("cannot find torque");
            return false;
        }
        let log = paths::log_file("panel.log").unwrap_or_else(|_| PathBuf::from("/dev/null"));
        let handle = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .ok();
        let mut command = Command::new(exe);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(
                handle
                    .as_ref()
                    .map(|file| Stdio::from(file.try_clone().unwrap()))
                    .unwrap_or_else(Stdio::null),
            )
            .stderr(handle.map(Stdio::from).unwrap_or_else(Stdio::null));
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                self.note(message);
                true
            }
            Err(error) => {
                self.note_error(format!("{message}: {error}"));
                false
            }
        }
    }

    fn launch(&mut self) {
        if self.game_running || !self.proxy_pids.is_empty() || !self.sidecar_pids.is_empty() {
            self.note_error("LMU or the bridge is already running. Stop the stack first.");
            return;
        }
        if self.dirty {
            self.save_tune(false);
        }
        // One child does the work in order: bridge first, then Steam. Splitting
        // it across two processes let Steam start before the virtual wheel
        // existed, so the game saw no FFB device.
        self.spawn_self(&["launch"], "Starting the bridge, then LMU…");
        self.auto_start_attempted = true;
        self.launch_at = Some(Instant::now() + Duration::from_secs(20));
    }

    /// Close this panel and open a fresh one. The replacement waits for this
    /// PID to disappear, so the screen does not end up with two panels.
    fn restart_app(&mut self) {
        let pid = std::process::id().to_string();
        if self.spawn_self(&["gui", "--after", &pid], "Restarting Torque…") {
            self.close_after_frame = true;
        }
    }

    fn request(&mut self, action: Action) {
        if self.settings.confirm_destructive {
            self.dialog = Dialog::Confirm { action };
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::StopAll => {
                // The command quits LMU first, then the bridge; the old code
                // only stopped the bridge and left the game running.
                self.spawn_self(&["stop", "--all"], "Stopping LMU and the FFB bridge…");
            }
            Action::RestartBridge => {
                self.spawn_self(
                    &["restart"],
                    "Restarting the bridge with the saved tuning…",
                );
            }
            Action::RestartLmu => {
                self.spawn_self(
                    &["relaunch"],
                    "Quitting LMU and the bridge, then launching LMU again…",
                );
                self.launch_at = Some(Instant::now() + Duration::from_secs(20));
                self.auto_start_attempted = true;
            }
            Action::RestartAll => {
                let pid = std::process::id().to_string();
                if self.spawn_self(
                    &["relaunch", "--panel", "--after", &pid],
                    "Restarting LMU, the bridge and Torque…",
                ) {
                    // The replacement panel is started by that command only
                    // after the game and bridge are back, so it never races
                    // the relaunch or shows a stale status.
                    self.close_after_frame = true;
                }
            }
        }
    }

    fn pulse(&mut self) {
        if self.selected_wheel().is_none() {
            self.note_error("No force-feedback wheel detected.");
            return;
        }
        self.pulse_at = Some(Instant::now());
        self.spawn_self(&["pulse", "0x4000", "1200"], "Pulse sent — hold the rim.");
    }

    fn set_profile(&mut self, index: usize) {
        let Some((slug, _)) = self.profile_list.get(index).cloned() else {
            return;
        };
        let result = if slug.is_empty() {
            profiles::set_active(None)
        } else {
            profiles::set_active(Some(&slug))
        };
        if let Err(error) = result {
            self.note_error(format!("Could not select the profile: {error}"));
            return;
        }
        self.refresh_profiles();
        self.load_active_tune();
        self.note("Profile selected. Restart the bridge so the wheel identity takes effect.");
    }

    fn save_profile(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        match profiles::clone_profile(&self.slug, name) {
            Ok(slug) => {
                let _ = profiles::set_active(Some(&slug));
                self.refresh_profiles();
                self.slug = slug.clone();
                self.note(format!("Saved as “{name}” ({slug})."));
            }
            Err(error) => self.note_error(format!("Could not save the profile: {error}")),
        }
    }

    fn export_profile(&mut self, path: &str) {
        let profile = profiles::load(&self.slug).unwrap_or_default();
        match profiles::export_file(&profile, Path::new(path)) {
            Ok(written) => self.note(format!("Profile exported to {}.", written.display())),
            Err(error) => self.note_error(format!("Could not export: {error}")),
        }
    }

    fn import_profile(&mut self, path: &str) {
        match profiles::import_file(Path::new(path)) {
            Ok(slug) => {
                let _ = profiles::set_active(Some(&slug));
                self.refresh_profiles();
                self.load_active_tune();
                self.note(format!("Imported profile {slug}."));
            }
            Err(error) => self.note_error(error),
        }
    }

    fn open_doctor(&mut self) {
        let (text, failed) = doctor::summary_text();
        self.doctor_text = text;
        self.show_doctor = true;
        self.note_error = failed;
    }

    fn write_settings(&mut self) {
        match save_settings_file(&self.settings) {
            Ok(()) => self.note("Settings saved."),
            Err(error) => self.note_error(format!("Settings applied but not saved: {error}")),
        }
    }
}

fn style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.faint_bg_color = CARD;
    visuals.extreme_bg_color = Color32::from_rgb(0x0b, 0x0e, 0x13);
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = AMBER;
    visuals.selection.stroke = Stroke::new(1.0_f32, AMBER);
    visuals.window_rounding = egui::Rounding::same(12.0);
    visuals.menu_rounding = egui::Rounding::same(8.0);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.rounding = egui::Rounding::same(CARD_ROUNDING);
    visuals.widgets.inactive.bg_fill = BUTTON;
    visuals.widgets.inactive.weak_bg_fill = BUTTON;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x2f, 0x3b, 0x4d));
    visuals.widgets.inactive.rounding = egui::Rounding::same(7.0);
    visuals.widgets.hovered.bg_fill = BUTTON_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BUTTON_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x52, 0x72, 0x93));
    visuals.widgets.hovered.rounding = egui::Rounding::same(7.0);
    visuals.widgets.active.bg_fill = AMBER_BG;
    visuals.widgets.active.weak_bg_fill = AMBER_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, AMBER);
    visuals.widgets.active.rounding = egui::Rounding::same(7.0);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.slider_width = 200.0;
    style.spacing.interact_size.y = 22.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(12.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(10.5));
    ctx.set_style(style);
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(egui::Rounding::same(CARD_ROUNDING))
        .inner_margin(egui::Margin::symmetric(16.0, 12.0))
        .show(ui, add)
        .inner
}

fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .color(AMBER)
            .size(10.0)
            .strong()
            .extra_letter_spacing(1.4),
    );
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(DIM).size(11.0));
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32, background: Color32) {
    egui::Frame::none()
        .fill(background)
        .stroke(Stroke::new(1.0_f32, color))
        .rounding(egui::Rounding::same(9.0))
        .inner_margin(egui::Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("●  {text}"))
                    .color(color)
                    .size(10.0)
                    .strong()
                    .extra_letter_spacing(0.8),
            );
        });
}

fn primary_button(text: &str, fill: Color32, text_color: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(text_color).strong())
        .fill(fill)
        .stroke(Stroke::NONE)
}

fn toggle_button(text: &str, on: bool) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(if on { AMBER } else { TEXT }).strong())
        .fill(if on { AMBER_BG } else { BUTTON })
        .stroke(Stroke::new(
            1.0_f32,
            if on { AMBER } else { Color32::from_rgb(0x33, 0x46, 0x5b) },
        ))
}

fn detail_button(expanded: bool) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(if expanded { "Hide" } else { "Details" })
            .color(TEXT)
            .size(11.0),
    )
    .fill(BUTTON)
    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x33, 0x46, 0x5b)))
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.fitted {
            self.fitted = true;
            fit_to_screen(ctx, &mut self.width, &mut self.height);
        }
        self.tick += 1;

        let status_every = Duration::from_millis(self.settings.refresh_ms);
        if self.last_status.elapsed() >= status_every {
            self.last_status = Instant::now();
            self.refresh();
            self.telemetry = session::telemetry_for(None);
        }
        if self.last_live.elapsed() >= LIVE_POLL {
            self.last_live = Instant::now();
            self.telemetry = session::telemetry_for(None);
        }
        if let Some(deadline) = self.launch_at {
            if self.game_running || Instant::now() >= deadline {
                self.launch_at = None;
            }
        }
        if self.pulse_at.is_some_and(|at| at.elapsed() > Duration::from_millis(1400)) {
            self.pulse_at = None;
        }

        let header = egui::TopBottomPanel::top("header")
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin {
                left: 24.0,
                right: 24.0,
                top: 0.0,
                bottom: 0.0,
            }))
            .show(ctx, |ui| self.header(ui));
        self.header_height = header.response.rect.height();

        let mut content_height = 0.0;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin {
                left: 24.0,
                right: 24.0,
                top: 4.0,
                bottom: 16.0,
            }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.steam_strip(ui);
                        ui.add_space(4.0);
                        self.wheel_card(ui);
                        self.tuning_card(ui);
                        self.folded_cards(ui);
                        self.bottom_cards(ui);
                        ui.add_space(8.0);
                        content_height = ui.min_rect().height();
                    });
            });
        self.content_height = content_height;
        self.frames += 1;
        // Open at the height the cards actually need, once the layout has
        // settled, instead of leaving a band of empty window underneath.
        if !self.height_fitted && self.frames >= 5 && content_height > 240.0 {
            self.height_fitted = true;
            let chrome = self.header_height + 38.0;
            let monitor = ctx.input(|input| input.viewport().monitor_size);
            let cap = monitor
                .map(|size| (size.y - 72.0).max(560.0))
                .unwrap_or(f32::INFINITY);
            let height = (content_height + chrome).clamp(620.0, cap);
            if (height - self.height).abs() > 4.0 {
                self.height = height;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    self.width, height,
                )));
            }
        }

        self.dialogs(ctx);
        if self.show_settings {
            self.settings_window(ctx);
        }
        if self.show_doctor {
            let mut open = self.show_doctor;
            egui::Window::new("Doctor")
                .open(&mut open)
                .default_width(560.0)
                .show(ctx, |ui| {
                    ui.label(RichText::new(&self.doctor_text).monospace().size(12.0));
                    if ui.button("Close").clicked() {
                        self.show_doctor = false;
                    }
                });
            self.show_doctor = open;
        }

        if self.close_after_frame {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(LIVE_POLL);
    }
}

impl App {
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TORQUE")
                            .size(22.0)
                            .strong()
                            .extra_letter_spacing(2.5)
                            .color(BRIGHT),
                    );
                    ui.label(
                        RichText::new(shorten(&self.subtitle(), 78))
                            .color(Color32::from_rgb(0x7f, 0x8f, 0xa3))
                            .size(12.0),
                    );
                });
                ui.horizontal(|ui| {
                    if self.game_running {
                        pill(ui, "GAME RUNNING", GREEN, GREEN_BG);
                    } else if self.launch_at.is_some() {
                        pill(ui, "LMU STARTING", AMBER, AMBER_BG);
                    } else {
                        pill(ui, "GAME OFFLINE", OFF, OFF_BG);
                    }
                    let proxy = !self.proxy_pids.is_empty();
                    let sidecar = !self.sidecar_pids.is_empty();
                    if proxy && sidecar {
                        pill(ui, "BRIDGE ACTIVE", GREEN, GREEN_BG);
                    } else if proxy || sidecar {
                        pill(ui, "BRIDGE PARTIAL", AMBER, AMBER_BG);
                    } else {
                        pill(ui, "BRIDGE OFFLINE", OFF, OFF_BG);
                    }
                    if !self.settings.auto_start_bridge {
                        pill(ui, "AUTO-START OFF", OFF, OFF_BG);
                    } else if self.game_running && self.auto_start_failed {
                        pill(ui, "AUTO-START FAILED", RED, RED_BG);
                    } else {
                        pill(ui, "AUTO-START", GREEN, GREEN_BG);
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::BOTTOM), |ui| {
                if ui
                    .add_sized([104.0, 36.0], egui::Button::new("Settings"))
                    .clicked()
                {
                    self.show_settings = true;
                }
                let inverted = self.values.get("INVERT").copied().unwrap_or(1.0) > 0.5;
                if ui
                    .add_sized(
                        [150.0, 36.0],
                        toggle_button(
                            &format!("Invert FFB: {}", if inverted { "On" } else { "Off" }),
                            inverted,
                        ),
                    )
                    .clicked()
                {
                    self.invert();
                }
                let running =
                    self.game_running || !self.proxy_pids.is_empty() || !self.sidecar_pids.is_empty();
                let stop = egui::Button::new(RichText::new("Stop all").color(RED).strong())
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x5b, 0x30, 0x37)));
                if ui.add_sized([105.0, 36.0], stop).clicked() && running {
                    self.request(Action::StopAll);
                }
                let launch = primary_button(
                    "Launch LMU",
                    if running { BUTTON } else { AMBER },
                    if running { DIM } else { Color32::from_rgb(0x14, 0x10, 0x0a) },
                );
                let launch = ui.add_enabled_ui(!running && self.launch_at.is_none(), |ui| {
                    ui.add_sized([170.0, 36.0], launch)
                });
                if launch.inner.clicked() {
                    self.launch();
                }
            });
        });
        if !self.note.is_empty() && self.note_error {
            ui.label(RichText::new(&self.note).color(RED).size(11.0));
        }
        ui.add_space(6.0);
    }

    fn subtitle(&self) -> String {
        let wheel = self
            .detected
            .get(self.wheel_index)
            .map(Wheel::label)
            .unwrap_or_else(|| "no wheel".to_string());
        let profile = self
            .profile_list
            .get(self.profile_index)
            .map(|(_, name)| name.clone())
            .unwrap_or_default();
        format!("Le Mans Ultimate  ·  {wheel}  ·  profile: {profile}")
    }

    fn steam_strip(&mut self, ui: &mut egui::Ui) {
        let bridge_up = !self.proxy_pids.is_empty() && !self.sidecar_pids.is_empty();
        let visible = !self.steam_ok
            || self.settings.always_show_steam_strip
            || (self.game_running && !bridge_up)
            || self.game_running;
        if !visible {
            return;
        }
        let (text, status) = if self.game_running && bridge_up {
            (
                "LMU detected from Steam. The bridge is active.",
                "Auto-start: active",
            )
        } else if self.game_running {
            (
                "LMU launch detected. Preparing the bridge…",
                if self.auto_start_failed {
                    "Auto-start failed  ·  check the uinput log"
                } else {
                    "Auto-start: working"
                },
            )
        } else if self.steam_ok {
            (
                "Start LMU from Steam. The bridge starts with it.",
                "Auto-start armed  ·  Steam launch option ready",
            )
        } else {
            (
                "Start LMU from Steam. The bridge starts with it.",
                "Auto-start armed  ·  Steam setup optional",
            )
        };
        ui.add_space(4.0);
        egui::Frame::none()
            .fill(Color32::from_rgb(0x1b, 0x24, 0x30))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x35, 0x47, 0x5d)))
            .rounding(egui::Rounding::same(CARD_ROUNDING))
            .inner_margin(egui::Margin::symmetric(14.0, 8.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (bar, _) = ui
                        .allocate_exact_size(egui::vec2(3.0, 24.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 1.5, AMBER);
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("STEAM LAUNCH")
                            .color(AMBER)
                            .size(10.0)
                            .strong()
                            .extra_letter_spacing(1.6),
                    );
                    ui.label(RichText::new(text).color(BRIGHT).strong().size(12.5));
                    ui.label(
                        RichText::new(status)
                            .color(if self.steam_ok { GREEN } else { MUTED })
                            .size(11.0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.steam_ok {
                            if ui
                                .add_sized([150.0, 30.0], egui::Button::new("Remove Steam option"))
                                .clicked()
                            {
                                self.spawn_self(
                                    &["steam", "remove", "--restart"],
                                    "Removing the Steam launch option…",
                                );
                            }
                        } else if ui
                            .add_sized([140.0, 30.0], egui::Button::new("Set up Steam"))
                            .clicked()
                        {
                            self.spawn_self(
                                &["steam", "setup", "--restart"],
                                "Setting up Steam: it will close, update and reopen.",
                            );
                        }
                    });
                });
            });
    }

    fn wheel_card(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section(ui, "WHEEL & PROFILE");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_sized([112.0, 28.0], egui::Button::new("Export profile")).clicked() {
                        let path = paths::home()
                            .map(|home| home.join(format!("{}.json", self.slug)))
                            .unwrap_or_default();
                        self.dialog = Dialog::ExportProfile {
                            path: path.display().to_string(),
                        };
                    }
                    if ui.add_sized([104.0, 28.0], egui::Button::new("Save profile")).clicked() {
                        self.dialog = Dialog::SaveProfile {
                            name: format!("{} copy", self.slug),
                        };
                    }
                    if ui.add_sized([104.0, 28.0], egui::Button::new("Load profile")).clicked() {
                        let path = paths::home()
                            .map(|home| home.display().to_string())
                            .unwrap_or_default();
                        self.dialog = Dialog::LoadProfile { path };
                    }
                });
            });
            ui.add_space(2.0);
            let total = ui.available_width();
            let gap = 18.0;
            let wheel_width = (total * 0.56).max(300.0);
            let profile_width = (total - wheel_width - gap).max(220.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(wheel_width);
                    ui.label(RichText::new("Wheel").color(MUTED).size(11.5));
                    let current = self
                        .detected
                        .get(self.wheel_index)
                        .map(Wheel::label)
                        .unwrap_or_else(|| "No force-feedback device detected".to_string());
                    let mut chosen_wheel = self.wheel_index;
                    let width = ui.available_width();
                    egui::ComboBox::from_id_salt("wheel")
                        .selected_text(current)
                        .width(width)
                        .show_ui(ui, |ui| {
                            for (index, wheel) in self.detected.iter().enumerate() {
                                ui.selectable_value(&mut chosen_wheel, index, wheel.label());
                            }
                        });
                    if chosen_wheel != self.wheel_index {
                        self.wheel_index = chosen_wheel;
                        self.wheel_span = self
                            .detected
                            .get(self.wheel_index)
                            .and_then(|wheel| wheel.abs_x);
                        self.refresh_profiles();
                        self.load_active_tune();
                        self.note("Wheel changed; the profile was matched again.");
                    }
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_width(profile_width);
                    ui.label(RichText::new("Profile").color(MUTED).size(11.5));
                    let current = self
                        .profile_list
                        .get(self.profile_index)
                        .map(|(_, name)| name.clone())
                        .unwrap_or_else(|| "Auto (match my wheel)".to_string());
                    let mut chosen = self.profile_index;
                    let width = ui.available_width();
                    egui::ComboBox::from_id_salt("profile")
                        .selected_text(current)
                        .width(width)
                        .show_ui(ui, |ui| {
                            for (index, (_, name)) in self.profile_list.iter().enumerate() {
                                ui.selectable_value(&mut chosen, index, name);
                            }
                        });
                    if chosen != self.profile_index {
                        self.profile_index = chosen;
                        self.set_profile(chosen);
                    }
                });
            });
            let wheel = self.selected_wheel();
            let profile = profiles::load(&self.slug).unwrap_or_default();
            ui.label(
                RichText::new(profiles::describe(&profile, wheel.as_ref()))
                    .color(MUTED)
                    .size(11.0),
            );
        });
    }

    fn tuning_card(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        card(ui, |ui| {
            let mut apply = false;
            ui.horizontal(|ui| {
                section(ui, "TUNING");
                ui.label(
                    RichText::new(if self.dirty {
                        "Unsaved changes — Apply to send them to the bridge."
                    } else {
                        "Every slider applies live; nothing restarts."
                    })
                    .color(if self.dirty { AMBER } else { DIM })
                    .size(11.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized(
                            [112.0, 30.0],
                            primary_button(
                                "Apply",
                                if self.dirty { AMBER } else { BUTTON },
                                if self.dirty { Color32::from_rgb(0x14, 0x10, 0x0a) } else { TEXT },
                            ),
                        )
                        .clicked()
                    {
                        apply = true;
                    }
                });
            });

            let mut values = std::mem::take(&mut self.values);
            let mut dirty = self.dirty;
            let mut edit: Option<&'static str> = None;
            let mut released = false;
            let gap = 14.0_f32;
            let column = ((ui.available_width() - gap * 3.0) / 4.0).max(205.0);

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                tune_section(ui, "MASTER", 2, column, gap, &mut values, &mut dirty, &mut edit, &mut released);
                tune_section(ui, "AUTO-CENTER", 1, column, gap, &mut values, &mut dirty, &mut edit, &mut released);
                tune_section(ui, "IMPACT", 1, column, gap, &mut values, &mut dirty, &mut edit, &mut released);
            });
            ui.add_space(5.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                tune_section(ui, "KERB / RUMBLE", 2, column, gap, &mut values, &mut dirty, &mut edit, &mut released);
                tune_section(ui, "SLIDE / SPIN", 2, column, gap, &mut values, &mut dirty, &mut edit, &mut released);
            });

            self.values = values;
            self.dirty = dirty;
            if let Some(key) = edit {
                if let Some(spec) = tuning::spec(key) {
                    let value = self.values.get(key).copied().unwrap_or(spec.default);
                    self.dialog = Dialog::Value {
                        key: spec.key,
                        text: prefill_value(spec, value),
                    };
                }
            }
            // The card tells the user a slider applies live, so letting go of
            // one has to save and signal the daemons there and then; Apply
            // stays for values typed into the dialog.
            if apply || (released && dirty) {
                self.save_tune(true);
            }

            if !self.note.is_empty() && !self.note_error {
                ui.label(
                    RichText::new(&self.note)
                        .color(Color32::from_rgb(0xae, 0xbd, 0xd0))
                        .size(11.0),
                );
            }
        });
    }

    fn folded_cards(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let gap = 12.0;
        let width = ((ui.available_width() - gap) / 2.0).max(280.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_min_width(width);
                ui.set_max_width(width);
                self.session_card(ui);
            });
            ui.vertical(|ui| {
                ui.set_min_width(width);
                ui.set_max_width(width);
                self.events_card(ui);
            });
        });
    }

    fn session_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let summary = self.session_summary();
            ui.horizontal(|ui| {
                section(ui, "SESSION");
                ui.label(RichText::new(summary).color(AMBER).strong().size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(detail_button(self.show_session)).clicked() {
                        self.show_session = !self.show_session;
                    }
                });
            });
            if self.show_session {
                let (game, bridge, virt, phys, telemetry) = self.session_values();
                row(ui, "LMU game", &game);
                row(ui, "FFB bridge", &bridge);
                row(ui, "Virtual wheel", &virt);
                row(ui, "Physical wheel", &phys);
                row(ui, "Telemetry", &telemetry);
            }
            hint(ui, &self.session_hint());
        });
    }

    fn events_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let summary = if self.events.is_empty() {
                "No FFB events yet".to_string()
            } else {
                let last = self
                    .events
                    .last()
                    .map(|line| {
                        EVENT_WORDS
                            .iter()
                            .find(|word| line.contains(**word))
                            .copied()
                            .unwrap_or("event")
                    })
                    .unwrap_or("event");
                format!("{} recent  ·  last: {last}", self.events.len())
            };
            ui.horizontal(|ui| {
                section(ui, "RECENT FFB EVENTS");
                ui.label(RichText::new(summary).color(AMBER).strong().size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(detail_button(self.show_events)).clicked() {
                        self.show_events = !self.show_events;
                    }
                });
            });
            if self.show_events {
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if self.events.is_empty() {
                            hint(ui, "No FFB events yet. Drive or use the pulse test.");
                        }
                        for line in &self.events {
                            ui.label(RichText::new(line).monospace().size(11.0).color(MUTED));
                        }
                    });
            } else {
                hint(ui, "Open to see spin, scrape, impact and traction events.");
            }
        });
    }

    fn bottom_cards(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.columns(3, |columns| {
            self.live_card(&mut columns[0]);
            self.restart_card(&mut columns[1]);
            self.pulse_card(&mut columns[2]);
        });
    }

    fn live_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            section(ui, "LIVE TELEMETRY");
            hint(ui, "LMU telemetry, with the wheel's own position as fallback");
            let (speed, accel, steer, fresh) = self.metrics();
            ui.horizontal(|ui| {
                metric(ui, speed.as_deref().unwrap_or("—"), "KM/H", speed.is_some());
                metric(ui, accel.as_deref().unwrap_or("—"), "M/S²", accel.is_some());
                metric(ui, steer.as_deref().unwrap_or("—"), "% LOCK", steer.is_some());
            });
            hint(
                ui,
                if fresh && self.game_running {
                    "20 Hz refresh  ·  live"
                } else if fresh {
                    "Wheel position  ·  LMU closed"
                } else {
                    "Waiting for the game or wheel"
                },
            );
        });
    }

    fn restart_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            section(ui, "RESTART");
            hint(ui, "Rebuild the bridge, this app or the game session");
            let width = ((ui.available_width() - 8.0) / 2.0).max(80.0);
            ui.horizontal(|ui| {
                if ui.add_sized([width, 30.0], egui::Button::new("Bridge")).clicked() {
                    self.request(Action::RestartBridge);
                }
                if ui
                    .add_sized([width, 30.0], egui::Button::new("Torque"))
                    .clicked()
                {
                    self.restart_app();
                }
            });
            ui.horizontal(|ui| {
                if ui.add_sized([width, 30.0], egui::Button::new("LMU")).clicked() {
                    self.request(Action::RestartLmu);
                }
                let all = egui::Button::new(RichText::new("Everything").color(RED).strong())
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x5b, 0x30, 0x37)));
                if ui.add_sized([width, 30.0], all).clicked() {
                    self.request(Action::RestartAll);
                }
            });
        });
    }

    fn pulse_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            section(ui, "OUTPUT TEST");
            hint(ui, "Quick check without LMU or driving");
            hint(ui, "Hold the rim; sends a 1.2 second constant force.");
            let wheel_ready = self.selected_wheel().is_some();
            let ready = wheel_ready && self.pulse_at.is_none();
            let button = egui::Button::new(RichText::new("Pulse wheel").color(TEXT).strong())
                .fill(BUTTON)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x33, 0x46, 0x5b)));
            let response = ui.add_enabled_ui(ready, |ui| {
                ui.add_sized([ui.available_width(), 34.0], button)
            });
            if response.inner.clicked() {
                self.pulse();
            }
            if !wheel_ready {
                hint(ui, "No force-feedback wheel detected.");
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut keep = true;
        match &mut dialog {
            Dialog::None => {}
            Dialog::Value { key, text } => {
                let spec = tuning::spec(key).copied();
                let mut commit = false;
                let mut cancel = false;
                egui::Window::new("Set value")
                    .collapsible(false)
                    .resizable(false)
                    .default_width(380.0)
                    .show(ctx, |ui| {
                        if let Some(spec) = spec {
                            ui.label(
                                RichText::new(format!(
                                    "{} — type the number you see in the panel",
                                    spec.label
                                ))
                                .color(MUTED)
                                .size(12.0),
                            );
                        }
                        let response = ui.add(
                            egui::TextEdit::singleline(text)
                                .desired_width(150.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        if !response.has_focus() && !response.lost_focus() {
                            response.request_focus();
                        }
                        // A single-line TextEdit consumes Enter and reports a
                        // lost focus, so that pair is the submit signal.
                        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if !cancel && (response.lost_focus() || enter) {
                            commit = true;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            cancel = true;
                            keep = false;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Set").clicked() {
                                commit = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                                keep = false;
                            }
                        });
                    });
                if commit {
                    if let Some(spec) = spec {
                        if let Some(parsed) = parse_value(&spec, text) {
                            let value = tuning::clamp(&spec, parsed);
                            self.values.insert(spec.key, value);
                            self.dirty = true;
                            self.note(format!("{} set to {}.", spec.label, tuning::format_value(&spec, value)));
                        } else {
                            self.note_error(format!("“{text}” is not a number."));
                        }
                    }
                    keep = false;
                }
            }
            Dialog::SaveProfile { name } => {
                let mut commit = false;
                let mut cancel = false;
                egui::Window::new("Save profile")
                    .collapsible(false)
                    .resizable(false)
                    .default_width(360.0)
                    .show(ctx, |ui| {
                        hint(ui, "Keep the current tuning under a name of your own.");
                        let response = ui.add(egui::TextEdit::singleline(name).desired_width(280.0));
                        if !response.has_focus() && !response.lost_focus() {
                            response.request_focus();
                        }
                        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if !cancel && (response.lost_focus() || enter) {
                            commit = true;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            cancel = true;
                            keep = false;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Save").clicked() {
                                commit = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                                keep = false;
                            }
                        });
                    });
                if commit {
                    let name = name.clone();
                    self.save_profile(&name);
                    keep = false;
                }
            }
            Dialog::LoadProfile { path } => {
                let mut commit = false;
                let mut cancel = false;
                egui::Window::new("Load profile")
                    .collapsible(false)
                    .resizable(false)
                    .default_width(460.0)
                    .show(ctx, |ui| {
                        hint(ui, "Full path to an Torque .json profile.");
                        let response = ui.add(egui::TextEdit::singleline(path).desired_width(420.0));
                        if !response.has_focus() && !response.lost_focus() {
                            response.request_focus();
                        }
                        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if !cancel && (response.lost_focus() || enter) {
                            commit = true;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            cancel = true;
                            keep = false;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Load").clicked() {
                                commit = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                                keep = false;
                            }
                        });
                    });
                if commit {
                    let path = path.clone();
                    self.import_profile(&path);
                    keep = false;
                }
            }
            Dialog::ExportProfile { path } => {
                let mut commit = false;
                let mut cancel = false;
                egui::Window::new("Export profile")
                    .collapsible(false)
                    .resizable(false)
                    .default_width(460.0)
                    .show(ctx, |ui| {
                        hint(ui, "Where to write the .json file.");
                        let response = ui.add(egui::TextEdit::singleline(path).desired_width(420.0));
                        if !response.has_focus() && !response.lost_focus() {
                            response.request_focus();
                        }
                        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if !cancel && (response.lost_focus() || enter) {
                            commit = true;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            cancel = true;
                            keep = false;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Export").clicked() {
                                commit = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                                keep = false;
                            }
                        });
                    });
                if commit {
                    let path = path.clone();
                    self.export_profile(&path);
                    keep = false;
                }
            }
            Dialog::Confirm { action } => {
                let action = *action;
                let mut choice: Option<bool> = None;
                egui::Window::new("Please confirm")
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.label(RichText::new(action.question()).size(13.0));
                        ui.horizontal(|ui| {
                            if ui
                                .add(primary_button("Yes", AMBER, Color32::from_rgb(0x14, 0x10, 0x0a)))
                                .clicked()
                            {
                                choice = Some(true);
                            }
                            if ui.button("No").clicked() {
                                choice = Some(false);
                            }
                        });
                    });
                if let Some(choice) = choice {
                    keep = false;
                    if choice {
                        self.perform(action);
                    }
                }
            }
        }
        if keep {
            self.dialog = dialog;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut save = false;
        let mut doctor = false;
        let mut settings = self.settings.clone();
        egui::Window::new("Torque settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .show(ctx, |ui| {
                hint(
                    ui,
                    "App behaviour only. Wheel forces stay in the TUNING card, and saved settings apply immediately.",
                );
                egui::Grid::new("settings_grid")
                    .num_columns(2)
                    .spacing([18.0, 10.0])
                    .show(ui, |ui| {
                        ui.label("Refresh rate");
                        let label = REFRESH_CHOICES
                            .iter()
                            .find(|(ms, _)| *ms == settings.refresh_ms)
                            .map(|(_, label)| *label)
                            .unwrap_or("1 s");
                        egui::ComboBox::from_id_salt("refresh_rate")
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for (ms, label) in REFRESH_CHOICES {
                                    ui.selectable_value(&mut settings.refresh_ms, ms, label);
                                }
                            });
                        ui.end_row();

                        ui.label("Auto-start");
                        ui.checkbox(
                            &mut settings.auto_start_bridge,
                            "Start the bridge when LMU launches",
                        );
                        ui.end_row();

                        ui.label("Event log");
                        ui.add(
                            egui::DragValue::new(&mut settings.events_kept)
                                .range(5..=50)
                                .suffix(" events"),
                        );
                        ui.end_row();

                        ui.label("Steam strip");
                        ui.checkbox(
                            &mut settings.always_show_steam_strip,
                            "Always show the Steam launch strip",
                        );
                        ui.end_row();

                        ui.label("Confirmations");
                        ui.checkbox(
                            &mut settings.confirm_destructive,
                            "Ask before stopping or restarting",
                        );
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    if ui
                        .add(primary_button("Save", AMBER, Color32::from_rgb(0x14, 0x10, 0x0a)))
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button("Restore defaults").clicked() {
                        settings = PanelSettings::default();
                    }
                    if ui.button("Run doctor").clicked() {
                        doctor = true;
                    }
                });
            });
        self.show_settings = open;
        if save {
            settings.normalise();
            self.settings = settings;
            self.write_settings();
            self.show_settings = false;
        }
        if doctor {
            self.show_settings = false;
            self.open_doctor();
        }
    }
}

fn tune_section(
    ui: &mut egui::Ui,
    group: &str,
    span: usize,
    column: f32,
    gap: f32,
    values: &mut Values,
    dirty: &mut bool,
    edit: &mut Option<&'static str>,
    released: &mut bool,
) {
    let span = span.max(1);
    let block = column * span as f32 + gap * (span - 1) as f32;
    let sub = (block - gap * (span - 1) as f32) / span as f32;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_min_width(block);
        ui.set_max_width(block);
        section(ui, group);
        ui.add_space(2.0);
        let rows: Vec<&'static TuneSpec> = tuning::TUNE_SPECS
            .iter()
            .filter(|spec| spec.group == group && !spec.toggle)
            .collect();
        let per_column = rows.len().div_ceil(span);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for col in 0..span {
                if col > 0 {
                    ui.add_space(gap);
                }
                ui.vertical(|ui| {
                    ui.set_min_width(sub);
                    ui.set_max_width(sub);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, spec) in rows.iter().enumerate() {
                        if (index / per_column.max(1)).min(span - 1) == col {
                            if slider_row(ui, spec, values, dirty, edit) {
                                *released = true;
                            }
                        }
                    }
                });
            }
        });
    });
}

/// One tuning slider. Returns true on the frame a gesture finishes (the click,
/// or the end of a drag), so the panel can send the value to the bridge at once.
fn slider_row(
    ui: &mut egui::Ui,
    spec: &'static TuneSpec,
    values: &mut Values,
    dirty: &mut bool,
    edit: &mut Option<&'static str>,
) -> bool {
    let mut value = values.get(spec.key).copied().unwrap_or(spec.default);
    let mut finished = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_sized(
            [94.0, 19.0],
            egui::Label::new(RichText::new(spec.label).color(MUTED).size(11.0)).truncate(),
        );
        let rail_width = (ui.available_width() - 56.0 - 6.0).max(44.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(rail_width, 19.0), egui::Sense::click_and_drag());
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 4.0, rect.center().y - 2.0),
            egui::pos2(rect.right() - 4.0, rect.center().y + 2.0),
        );
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| ui.ctx().input(|input| input.pointer.interact_pos()))
            .or_else(|| response.hover_pos());
        // A held pointer keeps the handle following it; a plain click has no
        // drag frames, so the press itself must count as interaction.
        let editing = response.clicked()
            || response.dragged()
            || response.drag_stopped()
            || response.is_pointer_button_down_on();
        finished = response.clicked() || response.drag_stopped();
        if editing {
            if let Some(pointer) = pointer {
                let fraction = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
                let raw = spec.min + f64::from(fraction) * (spec.max - spec.min);
                let step = tuning::config_step(spec).max(f64::EPSILON);
                let snapped = (raw / step).round() * step;
                let candidate = tuning::clamp(spec, snapped);
                if (candidate - value).abs() > step * 0.4 {
                    value = candidate;
                    values.insert(spec.key, value);
                    *dirty = true;
                }
            }
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let span = spec.max - spec.min;
        let fraction = if span > 0.0 {
            ((value - spec.min) / span).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let handle = track.left() + fraction * track.width();
        let hot = response.hovered() || response.dragged();
        {
            let painter = ui.painter();
            painter.rect_filled(track, 2.0, RAIL);
            painter.rect_filled(
                egui::Rect::from_min_max(track.min, egui::pos2(handle, track.max.y)),
                2.0,
                AMBER,
            );
            painter.circle_filled(
                egui::pos2(handle, track.center().y),
                if hot { 7.0 } else { 6.0 },
                if hot { AMBER_BRIGHT } else { AMBER },
            );
        }

        let (value_rect, value_response) =
            ui.allocate_exact_size(egui::vec2(56.0, 19.0), egui::Sense::click());
        ui.painter().text(
            value_rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            tuning::format_value(spec, value),
            egui::FontId::proportional(11.5),
            if value_response.hovered() { AMBER } else { TEXT },
        );
        if value_response.clicked() {
            *edit = Some(spec.key);
        }
        if value_response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            value_response.on_hover_text("Click to type an exact value.");
        }
    });
    finished
}

fn prefill_value(spec: &TuneSpec, value: f64) -> String {
    match spec.key {
        "SLEW" => format!("{}", value.round() as i64),
        "GAMMA" | "SURFACE" | "BOOST" | "KNEE" | "GRASS" | "GRAVEL" => format!("{value:.2}"),
        "IMPACT_DROP" => format!("{:.1}", value * 3.6),
        _ if spec.divisor == 1.0 => format!("{}", value.round() as i64),
        _ if spec.divisor == 10.0 => format!("{value:.1}"),
        _ => format!("{}", (value * 100.0).round() as i64),
    }
}

/// Turn what the panel shows back into a config value.
///
/// The user retypes the quantity on screen — a percentage, a × factor, or
/// something like `6k u/s` or `5.4 km/h` — so no mental conversion is needed.
fn parse_value(spec: &TuneSpec, text: &str) -> Option<f64> {
    let cleaned = text
        .trim()
        .to_lowercase()
        .replace('×', " ")
        .replace(',', ".");
    if spec.key == "SLEW" && matches!(cleaned.as_str(), "off" | "none") {
        return Some(0.0);
    }
    let mut number = String::new();
    let mut rest = String::new();
    let mut started = false;
    for (index, character) in cleaned.char_indices() {
        let numeric = character.is_ascii_digit() || character == '.';
        let sign = (character == '-' || character == '+') && !started;
        if numeric || sign {
            number.push(character);
            started = true;
        } else {
            rest = cleaned[index..].trim().to_string();
            break;
        }
    }
    let mut value: f64 = number.parse().ok()?;
    if rest.starts_with('k') && !rest.starts_with("km") {
        value *= 1000.0;
    }
    let converted = match spec.key {
        "GAMMA" | "SURFACE" | "BOOST" | "KNEE" | "GRASS" | "GRAVEL" => value,
        "IMPACT_DROP" => value / 3.6,
        _ if spec.divisor == 1.0 || spec.divisor == 10.0 => value,
        _ => value / 100.0,
    };
    Some(converted)
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut short: String = text.chars().take(limit.saturating_sub(1)).collect();
    short.push('…');
    short
}

fn metric(ui: &mut egui::Ui, value: &str, unit: &str, live: bool) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(value)
                .size(26.0)
                .strong()
                .color(if live { BRIGHT } else { MUTED }),
        );
        ui.label(RichText::new(unit).color(DIM).size(10.0));
    });
    ui.add_space(16.0);
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(MUTED).size(12.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).color(AMBER).strong().size(12.0));
        });
    });
}

impl App {
    fn metrics(&self) -> (Option<String>, Option<String>, Option<String>, bool) {
        let sample = self.telemetry.as_ref().filter(|sample| {
            let age = monotonic_now() - sample.monotonic;
            age >= 0.0 && age <= TELEM_FRESH
        });
        let wheel_lock = self
            .selected_wheel()
            .and_then(|wheel| wheels::position(&wheel.event))
            .map(|(raw, span)| format!("{:+.0}", wheels::steer_percent(raw, span)));
        let steer = sample
            .map(|sample| {
                let span = self.wheel_span.unwrap_or((0, 65535));
                format!("{:+.0}", wheels::steer_percent(sample.steer_raw, span))
            })
            .or(wheel_lock);
        let (speed, accel) = match sample.filter(|sample| sample.valid) {
            Some(sample) => (
                Some(format!("{:.1}", sample.speed)),
                Some(format!("{:.1}", sample.accel)),
            ),
            None => (None, None),
        };
        let fresh = sample.is_some() || steer.is_some();
        (speed, accel, steer, fresh)
    }

    fn session_summary(&self) -> String {
        let game = if self.game_running {
            "Game running"
        } else if self.launch_at.is_some() {
            "Game starting"
        } else {
            "Game offline"
        };
        let proxy = !self.proxy_pids.is_empty();
        let sidecar = !self.sidecar_pids.is_empty();
        let bridge = if proxy && sidecar {
            "bridge active"
        } else if proxy || sidecar {
            "bridge partial"
        } else {
            "bridge offline"
        };
        let speed = self
            .telemetry
            .as_ref()
            .filter(|sample| sample.valid)
            .map(|sample| format!("{:.1} km/h", sample.speed))
            .unwrap_or_else(|| "0.0 km/h".to_string());
        format!("{game}  ·  {bridge}  ·  {speed}")
    }

    fn session_values(&self) -> (String, String, String, String, String) {
        let game = if self.game_running {
            let pids: Vec<String> = self.game_pids.iter().map(i32::to_string).collect();
            format!("Running  ·  PID {}", pids.join(", "))
        } else if self.launch_at.is_some() {
            "Starting  ·  detected via Steam".to_string()
        } else {
            "Stopped".to_string()
        };
        let bridge = match (self.proxy_pids.first(), self.sidecar_pids.first()) {
            (Some(proxy), Some(sidecar)) => format!("Proxy {proxy}  ·  sidecar {sidecar}"),
            (Some(proxy), None) => format!("Proxy {proxy}  ·  sidecar stopped"),
            (None, Some(sidecar)) => format!("Proxy stopped  ·  sidecar {sidecar}"),
            (None, None) => "Stopped".to_string(),
        };
        let (virt, phys) = match &self.session {
            Some(session) => (
                session.virt_event().to_string(),
                session.phys_event().to_string(),
            ),
            None => ("Waiting".to_string(), "—".to_string()),
        };
        let telemetry = if self.sidecar_pids.is_empty() {
            "Sidecar offline".to_string()
        } else if let Some(sample) = &self.telemetry {
            if sample.valid && monotonic_now() - sample.monotonic < TELEM_FRESH {
                format!("Live  ·  {:.1} km/h", sample.speed)
            } else {
                "Stale / game not driving".to_string()
            }
        } else {
            "Waiting for first sample".to_string()
        };
        (game, bridge, virt, phys, telemetry)
    }

    fn session_hint(&self) -> String {
        let proxy = !self.proxy_pids.is_empty();
        let sidecar = !self.sidecar_pids.is_empty();
        if self.game_running && !(proxy && sidecar) {
            if self.auto_start_failed {
                "LMU was detected, but the FFB bridge could not start. Check the uinput log and the wheel connection."
            } else {
                "LMU launch detected. Torque is starting the bridge automatically…"
            }
            .to_string()
        } else if self.game_running {
            "LMU is running; the bridge is active.".to_string()
        } else if proxy || sidecar {
            "Bridge is running; waiting for LMU.".to_string()
        } else if self.steam_ok {
            "Steam launch is ready. Click Play in Steam; Torque starts the bridge automatically."
                .to_string()
        } else {
            "Start LMU from Steam. Torque auto-starts the bridge when it detects the launch."
                .to_string()
        }
    }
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

fn monotonic_now() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time);
    }
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

/// Open at the size the dashboard needs, capped by the display (D7).
fn fit_to_screen(ctx: &egui::Context, width: &mut f32, height: &mut f32) {
    let monitor = ctx.input(|input| input.viewport().monitor_size);
    if let Some(monitor) = monitor {
        let room_w = (monitor.x - 80.0).max(600.0);
        let room_h = (monitor.y - 80.0).max(500.0);
        *width = PREFERRED_WIDTH.min(room_w);
        *height = PREFERRED_HEIGHT.min(room_h);
        let position = egui::pos2(
            ((monitor.x - *width) / 2.0).max(0.0),
            ((monitor.y - *height) / 4.0).max(0.0),
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(*width, *height)));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
    }
}
