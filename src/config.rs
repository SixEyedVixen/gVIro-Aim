// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration loaded from `GyroAim.ini` beside `GyroAim.dll`, with
//! optional `LARP_DS_GYRO_*` environment-variable overrides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

pub const DEFAULT_MENU_KEY: &str = "F4";
pub const DEFAULT_MENU_VK: u32 = 0x73; // VK_F4

pub const DEFAULT_SMOOTHING_MS: f32 = 10.0;
pub const DEFAULT_TIGHTENING_DPS: f32 = 3.0;
pub const DEFAULT_DEADZONE_DPS: f32 = 0.5;
pub const DEFAULT_ACCEL_MAX: f32 = 1.0;
pub const DEFAULT_ACCEL_MIN_DPS: f32 = 5.0;
pub const DEFAULT_ACCEL_MAX_DPS: f32 = 75.0;
pub const DEFAULT_STEERING_SENS: f32 = 1.0;
pub const DEFAULT_STEERING_DEADZONE_DEG: f32 = 1.5;
pub const DEFAULT_STEERING_LOCK_DEG: f32 = 45.0;

pub const DEFAULT_INI: &str = include_str!("../GyroAim.ini.example");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivationMode {
    #[default]
    L2Hold,
    WeaponHeld,
    L2OrWeapon,
    AlwaysOn,
}

impl ActivationMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "weapon" | "weapon_held" | "armed" => Self::WeaponHeld,
            "l2_or_weapon" | "l2_weapon" | "weapon_or_l2" | "aim_or_weapon" => Self::L2OrWeapon,
            "always" | "always_on" | "on" => Self::AlwaysOn,
            _ => Self::L2Hold,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::L2Hold => "l2_hold",
            Self::WeaponHeld => "weapon",
            Self::L2OrWeapon => "l2_or_weapon",
            Self::AlwaysOn => "always",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::L2Hold => "Hold L2",
            Self::WeaponHeld => "Weapon Held",
            Self::L2OrWeapon => "L2 or Weapon",
            Self::AlwaysOn => "Always On",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [ActivationMode; 4] = [
            ActivationMode::L2Hold,
            ActivationMode::WeaponHeld,
            ActivationMode::L2OrWeapon,
            ActivationMode::AlwaysOn,
        ];
        let idx = match self {
            Self::L2Hold => 0,
            Self::WeaponHeld => 1,
            Self::L2OrWeapon => 2,
            Self::AlwaysOn => 3,
        };
        ALL[(idx + dir.rem_euclid(4) as usize) % 4]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GyroSpace {
    #[default]
    Player,
    World,
    Local,
}

impl GyroSpace {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "world" => Self::World,
            "local" => Self::Local,
            _ => Self::Player,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::World => "world",
            Self::Local => "local",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Player => "Player Space",
            Self::World => "World Space",
            Self::Local => "Local Pad",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [GyroSpace; 3] = [GyroSpace::Player, GyroSpace::World, GyroSpace::Local];
        let idx = match self {
            Self::Player => 0,
            Self::World => 1,
            Self::Local => 2,
        };
        ALL[(idx + dir.rem_euclid(3) as usize) % 3]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrivingMode {
    #[default]
    R3Toggle,
    L2Hold,
    Off,
}

impl DrivingMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "l2_hold" | "same" | "hold" => Self::L2Hold,
            "off" | "disabled" => Self::Off,
            _ => Self::R3Toggle,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::R3Toggle => "r3_toggle",
            Self::L2Hold => "l2_hold",
            Self::Off => "off",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::R3Toggle => "R3 Toggle",
            Self::L2Hold => "L2 Hold",
            Self::Off => "Off",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [DrivingMode; 3] = [DrivingMode::R3Toggle, DrivingMode::L2Hold, DrivingMode::Off];
        let idx = match self {
            Self::R3Toggle => 0,
            Self::L2Hold => 1,
            Self::Off => 2,
        };
        ALL[(idx + dir.rem_euclid(3) as usize) % 3]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub gain_x: f32,
    pub gain_y: f32,
    /// Gains while aiming a sniper rifle. Always positive: the signs of `gain_x` and
    /// `gain_y` (`invert_x`, `invert_y`) apply to them too, see [`Settings::gains`].
    pub sniper_gain_x: f32,
    pub sniper_gain_y: f32,
    pub smoothing_ms: f32,
    pub tightening_dps: f32,
    pub deadzone_dps: f32,
    pub accel_max: f32,
    pub accel_min_dps: f32,
    pub accel_max_dps: f32,
    pub activation: ActivationMode,
    pub space: GyroSpace,
    pub driving: DrivingMode,
    pub auto_calibrate: bool,
    /// Only turn camera while a finger touches the DualSense / DualShock 4 touchpad (ratcheting).
    pub touch_gate: bool,
    /// Tilt-based gyro steering wheel while driving (auto-recenters on entry & 2-finger tap).
    pub steering: bool,
    pub steering_sensitivity: f32,
    pub steering_deadzone_deg: f32,
    pub steering_lock_deg: f32,
    /// Virtual-key code to toggle the live settings menu (`None` = disabled). Default: `VK_F4` (`0x73`).
    pub menu_vk: Option<u32>,
    /// Check GitHub once per session for a newer GyroAim release.
    pub check_updates: bool,
    /// A magnified scope is fitted on the rifles / revolver that can also take a
    /// red dot: use the sniper gains for them. Sniper rifles always use them.
    pub scope_on_rifles: bool,
}

static LIVE_SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| RwLock::new(Settings::default()));
static SETTINGS_REV: AtomicU64 = AtomicU64::new(1);
static INI_PATH: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(RwLock::default);

pub fn current() -> Settings {
    *LIVE_SETTINGS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn revision() -> u64 {
    SETTINGS_REV.load(Ordering::Acquire)
}

pub fn set_live(settings: Settings) {
    *LIVE_SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = settings;
    SETTINGS_REV.fetch_add(1, Ordering::Release);
}

pub fn update_and_save(settings: Settings) {
    set_live(settings);
    if let Some(path) = INI_PATH.read().unwrap_or_else(|e| e.into_inner()).clone()
        && let Err(err) = settings.save(&path)
    {
        tracing::warn!(%err, path = %path.display(), "GyroAim failed to save INI");
    }
}

pub fn reload_from_disk() -> Settings {
    let path = INI_PATH.read().unwrap_or_else(|e| e.into_inner()).clone();
    let next = match path {
        Some(p) => Settings::load(&p),
        None => current(),
    };
    set_live(next);
    next
}

pub fn parse_vk(raw: &str) -> Option<u32> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() || matches!(s.as_str(), "NONE" | "OFF" | "0" | "DISABLED") {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0X") {
        return u32::from_str_radix(hex, 16).ok().filter(|&v| v > 0 && v < 256);
    }
    match s.as_str() {
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PGUP" | "PAGEUP" | "PAGE_UP" => Some(0x21),
        "PGDN" | "PAGEDOWN" | "PAGE_DOWN" => Some(0x22),
        "SCROLLLOCK" | "SCROLL_LOCK" => Some(0x91),
        "PAUSE" => Some(0x13),
        _ => None,
    }
}

pub fn format_vk(vk: Option<u32>) -> String {
    match vk {
        None => "none".into(),
        Some(0x70..=0x7B) => format!("F{}", vk.unwrap() - 0x6F),
        Some(0x2D) => "Insert".into(),
        Some(0x2E) => "Delete".into(),
        Some(0x24) => "Home".into(),
        Some(0x23) => "End".into(),
        Some(0x21) => "PgUp".into(),
        Some(0x22) => "PgDn".into(),
        Some(0x91) => "ScrollLock".into(),
        Some(0x13) => "Pause".into(),
        Some(v) => format!("0x{v:02X}"),
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain_x: 1.0,
            gain_y: 1.0,
            sniper_gain_x: 1.0,
            sniper_gain_y: 1.0,
            smoothing_ms: DEFAULT_SMOOTHING_MS,
            tightening_dps: DEFAULT_TIGHTENING_DPS,
            deadzone_dps: DEFAULT_DEADZONE_DPS,
            accel_max: DEFAULT_ACCEL_MAX,
            accel_min_dps: DEFAULT_ACCEL_MIN_DPS,
            accel_max_dps: DEFAULT_ACCEL_MAX_DPS,
            activation: ActivationMode::L2Hold,
            space: GyroSpace::Player,
            driving: DrivingMode::R3Toggle,
            auto_calibrate: true,
            touch_gate: false,
            steering: false,
            steering_sensitivity: DEFAULT_STEERING_SENS,
            steering_deadzone_deg: DEFAULT_STEERING_DEADZONE_DEG,
            steering_lock_deg: DEFAULT_STEERING_LOCK_DEG,
            menu_vk: Some(DEFAULT_MENU_VK),
            check_updates: true,
            scope_on_rifles: false,
        }
    }
}

impl Settings {
    pub fn load(ini_path: &Path) -> Self {
        *INI_PATH.write().unwrap_or_else(|e| e.into_inner()) = Some(ini_path.to_path_buf());
        if !ini_path.exists() {
            let _ = std::fs::write(ini_path, DEFAULT_INI);
        }
        let text = std::fs::read_to_string(ini_path).unwrap_or_default();
        let loaded = Self::parse_with_env(&text, |k| std::env::var(k).ok());
        set_live(loaded);
        loaded
    }

    /// Saves to `GyroAim.ini`, editing the existing file in place.
    pub fn save(&self, ini_path: &Path) -> std::io::Result<()> {
        let existing = std::fs::read_to_string(ini_path).unwrap_or_else(|_| DEFAULT_INI.to_string());
        std::fs::write(ini_path, self.render_ini(&existing, |k| std::env::var(k).ok()))
    }

    /// Writes these settings into `existing` INI text. Values are replaced in
    /// place, so comments, ordering and unknown keys survive; missing keys are
    /// appended. A setting that only differs from the file because a
    /// `LARP_DS_GYRO_*` environment variable overrides it keeps the file's
    /// value, so a temporary override never gets saved permanently.
    pub fn render_ini(&self, existing: &str, env: impl Fn(&str) -> Option<String>) -> String {
        let file = Self::parse_with_env(existing, |_| None);
        let loaded = Self::parse_with_env(existing, env);
        let mut out = *self;
        macro_rules! keep_file_value {
            ($($field:ident),* $(,)?) => {$(
                if self.$field == loaded.$field && loaded.$field != file.$field {
                    out.$field = file.$field;
                }
            )*};
        }
        keep_file_value!(
            enabled, gain_x, gain_y, sniper_gain_x, sniper_gain_y, smoothing_ms, tightening_dps,
            deadzone_dps, accel_max,
            accel_min_dps, accel_max_dps, activation, space, driving, auto_calibrate, touch_gate,
            steering, steering_sensitivity, steering_deadzone_deg, steering_lock_deg, menu_vk,
            check_updates, scope_on_rifles,
        );

        let values = out.ini_values();
        let mut written = vec![false; values.len()];
        let mut text = String::with_capacity(existing.len() + 256);
        for line in existing.lines() {
            let trimmed = line.trim_start();
            let entry = (!trimmed.starts_with(['#', ';', '['])).then(|| trimmed.split_once('=')).flatten();
            let known = entry.and_then(|(key, rest)| {
                let key = key.trim().to_ascii_lowercase();
                values.iter().position(|(name, _)| *name == key).map(|i| (i, rest))
            });
            match known {
                Some((i, rest)) => {
                    let indent = &line[..line.len() - trimmed.len()];
                    let comment = rest.find('#').map(|at| format!("  {}", &rest[at..])).unwrap_or_default();
                    text.push_str(&format!("{indent}{} = {}{comment}\n", values[i].0, values[i].1));
                    written[i] = true;
                }
                None => {
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
        for ((name, value), done) in values.iter().zip(&written) {
            if !done {
                text.push_str(&format!("{name} = {value}\n"));
            }
        }
        text
    }

    fn ini_values(&self) -> Vec<(&'static str, String)> {
        vec![
            ("enabled", self.enabled.to_string()),
            ("menu_key", format_vk(self.menu_vk)),
            ("check_updates", self.check_updates.to_string()),
            ("scope_on_rifles", self.scope_on_rifles.to_string()),
            ("sensitivity_x", ((self.gain_x.abs() * 100.0).round() as i32).to_string()),
            ("sensitivity_y", ((self.gain_y.abs() * 100.0).round() as i32).to_string()),
            ("sniper_sensitivity_x", ((self.sniper_gain_x * 100.0).round() as i32).to_string()),
            ("sniper_sensitivity_y", ((self.sniper_gain_y * 100.0).round() as i32).to_string()),
            ("invert_x", (self.gain_x < 0.0).to_string()),
            ("invert_y", (self.gain_y < 0.0).to_string()),
            ("activation", self.activation.as_str().to_string()),
            ("driving", self.driving.as_str().to_string()),
            ("space", self.space.as_str().to_string()),
            ("smoothing_ms", format!("{:.1}", self.smoothing_ms)),
            ("tightening_dps", format!("{:.1}", self.tightening_dps)),
            ("deadzone_dps", format!("{:.1}", self.deadzone_dps)),
            ("accel", format!("{:.2}", self.accel_max)),
            ("accel_min_dps", format!("{:.1}", self.accel_min_dps)),
            ("accel_max_dps", format!("{:.1}", self.accel_max_dps)),
            ("auto_calibrate", self.auto_calibrate.to_string()),
            ("touch_gate", self.touch_gate.to_string()),
            ("steering", self.steering.to_string()),
            ("steering_sensitivity", format!("{:.2}", self.steering_sensitivity)),
            ("steering_deadzone_deg", format!("{:.1}", self.steering_deadzone_deg)),
            ("steering_lock_deg", format!("{:.1}", self.steering_lock_deg)),
        ]
    }

    pub fn parse_with_env(ini: &str, env: impl Fn(&str) -> Option<String>) -> Self {
        let map = parse_ini(ini);
        let get = |ini_key: &str, env_key: &str| -> Option<String> {
            env(env_key)
                .filter(|v| !v.trim().is_empty())
                .or_else(|| map.get(ini_key).cloned())
        };
        let get_bool = |ini_key: &str, env_key: &str, default: bool| -> bool {
            get(ini_key, env_key)
                .and_then(|v| parse_bool(&v))
                .unwrap_or(default)
        };
        let get_f32 = |ini_key: &str, env_key: &str, default: f32, min: f32, max: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(default)
                .clamp(min, max)
        };
        let get_gain = |ini_key: &str, env_key: &str, default: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(default, |pct| pct.clamp(1, 300) as f32 / 100.0)
        };

        let enabled = get_bool("enabled", "LARP_DS_GYRO", true);
        let invert_x = get_bool("invert_x", "LARP_DS_GYRO_INVERT_X", false);
        let invert_y = get_bool("invert_y", "LARP_DS_GYRO_INVERT_Y", false);
        let gain_x = get_gain("sensitivity_x", "LARP_DS_GYRO_X", 1.0);
        let gain_y = get_gain("sensitivity_y", "LARP_DS_GYRO_Y", 1.0);
        // Files from before these settings keep aiming snipers as they did.
        let sniper_gain_x = get_gain("sniper_sensitivity_x", "LARP_DS_GYRO_SNIPER_X", gain_x);
        let sniper_gain_y = get_gain("sniper_sensitivity_y", "LARP_DS_GYRO_SNIPER_Y", gain_y);
        let gain_x = if invert_x { -gain_x } else { gain_x };
        let gain_y = if invert_y { -gain_y } else { gain_y };
        let smoothing_ms = parse_smoothing_ms(get("smoothing_ms", "LARP_DS_GYRO_SMOOTHING").as_deref());
        let tightening_dps = get_f32("tightening_dps", "LARP_DS_GYRO_TIGHTENING", DEFAULT_TIGHTENING_DPS, 0.0, 20.0);
        let deadzone_dps = get_f32("deadzone_dps", "LARP_DS_GYRO_DEADZONE", DEFAULT_DEADZONE_DPS, 0.0, 5.0);
        let accel_max = get_f32("accel", "LARP_DS_GYRO_ACCEL", DEFAULT_ACCEL_MAX, 1.0, 4.0);
        let accel_min_dps = get_f32("accel_min_dps", "LARP_DS_GYRO_ACCEL_MIN", DEFAULT_ACCEL_MIN_DPS, 0.0, 100.0);
        let accel_max_dps = get_f32("accel_max_dps", "LARP_DS_GYRO_ACCEL_MAX", DEFAULT_ACCEL_MAX_DPS, 0.0, 300.0);
        let activation = get("activation", "LARP_DS_GYRO_ACTIVATION")
            .map(|v| ActivationMode::parse(&v))
            .unwrap_or_default();
        let space = get("space", "LARP_DS_GYRO_SPACE")
            .map(|v| GyroSpace::parse(&v))
            .unwrap_or_default();
        let driving = get("driving", "LARP_DS_GYRO_DRIVING")
            .map(|v| DrivingMode::parse(&v))
            .unwrap_or_default();
        let auto_calibrate = get_bool("auto_calibrate", "LARP_DS_GYRO_AUTOCAL", true);
        let touch_gate = get_bool("touch_gate", "LARP_DS_GYRO_TOUCH", false);
        let steering = get_bool("steering", "LARP_DS_GYRO_STEERING", false);
        let steering_sensitivity = get_f32("steering_sensitivity", "LARP_DS_GYRO_STEERING_SENS", DEFAULT_STEERING_SENS, 0.2, 5.0);
        let steering_deadzone_deg = get_f32("steering_deadzone_deg", "LARP_DS_GYRO_STEERING_DEADZONE", DEFAULT_STEERING_DEADZONE_DEG, 0.0, 15.0);
        let steering_lock_deg = get_f32("steering_lock_deg", "LARP_DS_GYRO_STEERING_LOCK", DEFAULT_STEERING_LOCK_DEG, 10.0, 90.0);
        let menu_vk = get("menu_key", "LARP_DS_GYRO_MENU_KEY")
            .map(|v| parse_vk(&v))
            .unwrap_or(Some(DEFAULT_MENU_VK));
        let check_updates = get_bool("check_updates", "LARP_DS_GYRO_UPDATES", true);
        let scope_on_rifles = get_bool("scope_on_rifles", "LARP_DS_GYRO_SCOPE_RIFLES", false);

        Self {
            enabled,
            gain_x,
            gain_y,
            sniper_gain_x,
            sniper_gain_y,
            smoothing_ms,
            tightening_dps,
            deadzone_dps,
            accel_max,
            accel_min_dps,
            accel_max_dps,
            activation,
            space,
            driving,
            auto_calibrate,
            touch_gate,
            steering,
            steering_sensitivity,
            steering_deadzone_deg,
            steering_lock_deg,
            menu_vk,
            check_updates,
            scope_on_rifles,
        }
    }

    /// Horizontal and vertical gain, negative where inverted.
    #[inline]
    pub fn gains(self, sniper: bool) -> [f32; 2] {
        if sniper {
            [self.sniper_gain_x.copysign(self.gain_x), self.sniper_gain_y.copysign(self.gain_y)]
        } else {
            [self.gain_x, self.gain_y]
        }
    }

    #[inline]
    pub fn accel_scale(self, speed_dps: f32) -> f32 {
        if !speed_dps.is_finite() || self.accel_max <= 1.0 || speed_dps <= self.accel_min_dps {
            return 1.0;
        }
        let span = self.accel_max_dps - self.accel_min_dps;
        if span <= 1e-3 {
            return self.accel_max;
        }
        let t = ((speed_dps - self.accel_min_dps) / span).clamp(0.0, 1.0);
        1.0 + t * (self.accel_max - 1.0)
    }
}

fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let val = val.split('#').next().unwrap_or(val).trim();
            out.insert(key.trim().to_ascii_lowercase(), val.to_string());
        }
    }
    out
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_smoothing_ms(raw: Option<&str>) -> f32 {
    let Some(val) = raw.map(str::trim) else {
        return DEFAULT_SMOOTHING_MS;
    };
    match val.to_ascii_lowercase().as_str() {
        "" => DEFAULT_SMOOTHING_MS,
        "off" => 0.0,
        "low" => 8.0,
        "medium" => 16.0,
        "high" => 32.0,
        _ => val
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(DEFAULT_SMOOTHING_MS)
            .clamp(0.0, 50.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ini_and_env_overrides() {
        let ini = r#"
            [gyro]
            enabled = true
            sensitivity_x = 150
            sensitivity_y = 120
            invert_y = true
            activation = weapon
            driving = l2_hold
            space = world
            smoothing_ms = high
            tightening_dps = 4.5
            deadzone_dps = 0.8
            accel = 2.0
            auto_calibrate = false
        "#;
        let s = Settings::parse_with_env(ini, |k| match k {
            "LARP_DS_GYRO_X" => Some("200".into()),
            "LARP_DS_GYRO_SPACE" => Some("local".into()),
            _ => None,
        });
        assert!(s.enabled);
        assert_eq!(s.gain_x, 2.0);
        assert!((s.gain_y + 1.2).abs() < 1e-6);
        assert_eq!(s.activation, ActivationMode::WeaponHeld);
        assert_eq!(s.driving, DrivingMode::L2Hold);
        assert_eq!(s.space, GyroSpace::Local);
        assert_eq!(s.smoothing_ms, 32.0);
        assert_eq!(s.tightening_dps, 4.5);
        assert_eq!(s.deadzone_dps, 0.8);
        assert_eq!(s.accel_max, 2.0);
        assert!(!s.auto_calibrate);
    }

    #[test]
    fn sniper_sensitivity_is_separate_and_follows_the_normal_one_until_set() {
        // A file from an older version: snipers keep aiming as before.
        let old = "sensitivity_x = 150\nsensitivity_y = 80\ninvert_y = true\n";
        let s = Settings::parse_with_env(old, |_| None);
        assert_eq!(s.gains(true), [1.5, -0.8]);
        assert_eq!(s.gains(true), s.gains(false));
        // Changing the normal one in the menu then leaves the sniper one alone.
        let saved = Settings { gain_x: 2.0, ..s }.render_ini(old, |_| None);
        let s = Settings::parse_with_env(&saved, |_| None);
        assert_eq!((s.gain_x, s.sniper_gain_x), (2.0, 1.5));

        let own = "sensitivity_x = 150\nsniper_sensitivity_x = 40\nsniper_sensitivity_y = 999\ninvert_y = true\n";
        let s = Settings::parse_with_env(own, |_| None);
        assert_eq!(s.gains(false), [1.5, -1.0]);
        assert_eq!(s.gains(true), [0.4, -3.0]);
        let s = Settings::parse_with_env(own, |k| (k == "LARP_DS_GYRO_SNIPER_X").then(|| "25".into()));
        assert_eq!(s.sniper_gain_x, 0.25);
    }

    #[test]
    fn each_axis_inverts_on_its_own_for_snipers_too() {
        let ini = "sensitivity_x = 150\nsniper_sensitivity_x = 40\ninvert_x = true\n";
        let s = Settings::parse_with_env(ini, |_| None);
        assert_eq!(s.gains(false), [-1.5, 1.0]);
        assert_eq!(s.gains(true), [-0.4, 1.0]);
        // Saving keeps the percentages positive and the inversion separate.
        let saved = s.render_ini(ini, |_| None);
        assert!(saved.contains("sensitivity_x = 150\n") && saved.contains("invert_x = true\n"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), s);
        let s = Settings::parse_with_env(ini, |k| (k == "LARP_DS_GYRO_INVERT_X").then(|| "off".into()));
        assert_eq!(s.gains(false), [1.5, 1.0]);
    }

    #[test]
    fn default_ini_example_is_valid() {
        let s = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn saving_keeps_comments_and_never_persists_env_overrides() {
        let ini = "# my notes\n[gyro]\nsensitivity_x = 150   # tuned for sniping\nsmoothing_ms = 10\ncustom_thing = 1\n";
        let env = |k: &str| (k == "LARP_DS_GYRO_SMOOTHING").then(|| "40".to_string());
        let mut live = Settings::parse_with_env(ini, env);
        assert_eq!(live.smoothing_ms, 40.0);
        // The user changes horizontal sens in the menu; smoothing is untouched.
        live.gain_x = 1.75;
        let saved = live.render_ini(ini, env);
        assert!(saved.starts_with("# my notes\n[gyro]\n"));
        assert!(saved.contains("sensitivity_x = 175  # tuned for sniping\n"));
        assert!(saved.contains("custom_thing = 1\n"));
        // The env override (40) is not written; the file value stays.
        assert!(saved.contains("smoothing_ms = 10.0\n"));
        // Keys missing from the file are appended.
        assert!(saved.contains("check_updates = true\n"));
        let reread = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(reread.gain_x, 1.75);
        assert_eq!(reread.smoothing_ms, 10.0);
        // Changing the overridden setting itself in the menu does save it.
        live.smoothing_ms = 20.0;
        assert!(live.render_ini(ini, env).contains("smoothing_ms = 20.0\n"));
    }

    #[test]
    fn saving_the_default_file_round_trips() {
        let saved = Settings::default().render_ini(DEFAULT_INI, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), Settings::default());
        assert_eq!(saved.lines().filter(|l| l.starts_with('#')).count(), DEFAULT_INI.lines().filter(|l| l.starts_with('#')).count());
    }
}
