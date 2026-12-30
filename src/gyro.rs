// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure-Rust 6-DOF gyro aiming integrated per HID/SDL report, independent of
//! gamepad polls. Supports DualSense, DualSense Edge, DualShock 4 (USB, BT,
//! dongle / virtual DS4), and SDL3 motion controllers with gravity-space
//! projection, automatic rest calibration, configurable smoothing/tightening/
//! deadzone/acceleration, L2 hold / weapon-held / always-on activation on foot
//! & in passenger seats, and R3 toggle / L2 hold / off while driving.
//!
//! Calibration and report layouts reference libsdl-org/SDL release-3.4.20
//! (`SDL_hidapi_ps5.c` and `SDL_hidapi_ps4.c`).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::config::{ActivationMode, DrivingMode, GyroSpace, Settings};
use crate::remap::GameCtx;

pub const RIGHT_STICK_BUTTON: u32 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sony {
    DualShock4,
    DualSense,
    /// GameSir Cyclone 2 vendor HID stream available alongside XInput in Xbox mode.
    GameSirCyclone2,
}

impl Sony {
    pub fn of(vendor: u16, product: u16) -> Option<Self> {
        match (vendor, product) {
            (0x054C, 0x05C4 | 0x09CC | 0x0BA0) => Some(Self::DualShock4),
            (0x054C, 0x0CE6 | 0x0DF2) => Some(Self::DualSense),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DualShock4 => "DualShock 4",
            Self::DualSense => "DualSense",
            Self::GameSirCyclone2 => "GameSir Cyclone 2 (XInput HID gyro)",
        }
    }

    pub fn full_reports_feature(self) -> u8 {
        match self {
            Self::DualShock4 => 0x02,
            Self::DualSense => 0x05,
            Self::GameSirCyclone2 => 0x00,
        }
    }
}

const MAX_AGE: Duration = Duration::from_millis(50);
const START_L2: f32 = 0.15;
const STOP_L2: f32 = 0.10;
const COUNTS_PER_DPS: f32 = 16.0;
const ACCEL_COUNTS_PER_G: f32 = 8192.0;
const PS5_SENSOR_HZ: f32 = 3_000_000.0;
const DS4_SENSOR_HZ: f32 = 187_500.0;
const MAX_STEP: Duration = Duration::from_millis(12);
const STANDARD_GRAVITY: f32 = 9.80665;
const AUTO_CAL_MAX_BIAS_DPS: f32 = 15.0;

static DRIVING_SEAT: AtomicBool = AtomicBool::new(false);
static WEAPON_HELD: AtomicBool = AtomicBool::new(false);
static SNIPER_HELD: AtomicBool = AtomicBool::new(false);
static WEAPON_DETECTION_READY: AtomicBool = AtomicBool::new(false);
static WORLD_PAUSED: AtomicBool = AtomicBool::new(false);
static VEHICLE_AIM: AtomicBool = AtomicBool::new(false);
/// The remap layer's game context, packed so readers never see a half-updated mix.
/// Stays "unknown" until `game.rs` has read the game for the first time.
static GAME_CTX: AtomicU8 = AtomicU8::new(GameCtx::UNKNOWN.to_bits());

pub fn set_driving_seat(driving: bool) {
    DRIVING_SEAT.store(driving, Ordering::Release);
}

pub fn set_weapon_held(held: bool) {
    WEAPON_HELD.store(held, Ordering::Release);
}

pub fn set_sniper_held(held: bool) {
    SNIPER_HELD.store(held, Ordering::Release);
}

/// Whether the player holds a sniper rifle (as last refreshed).
pub fn sniper_held() -> bool {
    SNIPER_HELD.load(Ordering::Acquire)
}

pub fn set_weapon_detection_ready(ready: bool) {
    WEAPON_DETECTION_READY.store(ready, Ordering::Release);
}

pub fn set_world_paused(paused: bool) {
    WORLD_PAUSED.store(paused, Ordering::Release);
}

/// The game itself reports weapon aiming from a vehicle (PengVIn only, through natives).
pub fn set_vehicle_aim(aiming: bool) {
    VEHICLE_AIM.store(aiming, Ordering::Release);
}

/// Publishes everything the remap layer needs to know about the game, in one store.
pub fn set_game_ctx(ctx: GameCtx) {
    GAME_CTX.store(ctx.to_bits(), Ordering::Release);
}

/// What the game is doing right now, for the remap layer.
pub fn game_ctx() -> GameCtx {
    GameCtx::from_bits(GAME_CTX.load(Ordering::Acquire))
}

/// Whether the local player is in a driver / pilot seat (as last refreshed).
pub fn driving_seat() -> bool {
    DRIVING_SEAT.load(Ordering::Acquire)
}

/// Whether a pause / frontend / modal / radial-wheel overlay is up.
pub fn world_paused() -> bool {
    WORLD_PAUSED.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SampleContext {
    pub in_driving_seat: bool,
    pub weapon_held: bool,
    pub sniper_held: bool,
    pub weapon_detection_ready: bool,
    pub paused: bool,
    pub touched: bool,
    pub steering_live: bool,
    /// The player is aiming a weapon from a vehicle, in any seat.
    pub vehicle_aim: bool,
}

impl SampleContext {
    pub(crate) fn from_globals(touched: bool) -> Self {
        Self {
            in_driving_seat: DRIVING_SEAT.load(Ordering::Acquire),
            weapon_held: WEAPON_HELD.load(Ordering::Acquire),
            sniper_held: sniper_held(),
            weapon_detection_ready: WEAPON_DETECTION_READY.load(Ordering::Acquire),
            paused: WORLD_PAUSED.load(Ordering::Acquire),
            touched,
            steering_live: crate::steering::is_live(),
            vehicle_aim: VEHICLE_AIM.load(Ordering::Acquire),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Axis {
    bias: f32,
    scale: f32,
}

#[inline]
fn signed(bytes: &[u8], at: usize) -> f32 {
    f32::from(i16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

impl Axis {
    fn gyro_default() -> Self {
        Self { bias: 0.0, scale: 1.0 / COUNTS_PER_DPS }
    }

    fn accel_default() -> Self {
        Self { bias: 0.0, scale: 1.0 / ACCEL_COUNTS_PER_G }
    }

    fn parse_gyro(bias: f32, plus: f32, minus: f32, speed: f32) -> Self {
        let span = (plus - bias).abs() + (minus - bias).abs();
        if span > 0.0 && bias.abs() <= 1024.0 {
            let scale = speed / span;
            if (0.5 / COUNTS_PER_DPS..=1.5 / COUNTS_PER_DPS).contains(&scale) {
                return Self { bias, scale };
            }
        }
        Self::gyro_default()
    }

    fn parse_accel(plus: f32, minus: f32) -> Self {
        let range_2g = plus - minus;
        if range_2g > 0.0 {
            let bias = plus - range_2g * 0.5;
            let scale = 2.0 / range_2g;
            if bias.abs() <= 2048.0
                && (0.5 / ACCEL_COUNTS_PER_G..=1.5 / ACCEL_COUNTS_PER_G).contains(&scale)
            {
                return Self { bias, scale };
            }
        }
        Self::accel_default()
    }

    fn rate(self, raw: f32) -> f32 {
        (raw - self.bias) * self.scale
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ImuCalibration {
    gyro: [Axis; 3],
    accel: [Axis; 3],
}

impl Default for ImuCalibration {
    fn default() -> Self {
        Self {
            gyro: [Axis::gyro_default(); 3],
            accel: [Axis::accel_default(); 3],
        }
    }
}

impl ImuCalibration {
    /// Factory scale from the Cyclone 2 vendor HID report: gyro ±2000 deg/s,
    /// accelerometer ±4 g. This interface does not expose a Sony-style calibration report.
    pub fn gamesir_cyclone2() -> Self {
        Self {
            gyro: [Axis { bias: 0.0, scale: 1.0 / 16.3835 }; 3],
            accel: [Axis { bias: 0.0, scale: 1.0 / 8191.75 }; 3],
        }
    }

    pub fn from_feature(pad: Sony, data: &[u8], bluetooth: bool, dongle: bool) -> Self {
        let valid_header = match pad {
            Sony::DualSense => data.len() >= 35 && data[0] == 0x05,
            Sony::DualShock4 => data.len() >= 35 && matches!(data[0], 0x02 | 0x05),
            Sony::GameSirCyclone2 => false,
        };
        if !valid_header {
            return Self::default();
        }
        let pitch_bias = signed(data, 1);
        let yaw_bias = signed(data, 3);
        let roll_bias = signed(data, 5);
        let (p_plus, p_minus, y_plus, y_minus, r_plus, r_minus) =
            if pad == Sony::DualShock4 && (bluetooth || dongle) {
                (
                    signed(data, 7),
                    signed(data, 13),
                    signed(data, 9),
                    signed(data, 15),
                    signed(data, 11),
                    signed(data, 17),
                )
            } else {
                (
                    signed(data, 7),
                    signed(data, 9),
                    signed(data, 11),
                    signed(data, 13),
                    signed(data, 15),
                    signed(data, 17),
                )
            };
        let speed = signed(data, 19) + signed(data, 21);
        Self {
            gyro: [
                Axis::parse_gyro(pitch_bias, p_plus, p_minus, speed),
                Axis::parse_gyro(yaw_bias, y_plus, y_minus, speed),
                Axis::parse_gyro(roll_bias, r_plus, r_minus, speed),
            ],
            accel: [
                Axis::parse_accel(signed(data, 23), signed(data, 25)),
                Axis::parse_accel(signed(data, 27), signed(data, 29)),
                Axis::parse_accel(signed(data, 31), signed(data, 33)),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct GravityFusion {
    grav: [f32; 3],
    ready: bool,
}

impl GravityFusion {
    fn update(&mut self, gyro_dps: [f32; 3], accel_g: [f32; 3], dt_s: f32) {
        let a_mag = (accel_g[0] * accel_g[0] + accel_g[1] * accel_g[1] + accel_g[2] * accel_g[2]).sqrt();
        if !a_mag.is_finite() || a_mag < 0.05 {
            self.ready = false;
            return;
        }
        let target = [-accel_g[0] / a_mag, -accel_g[1] / a_mag, -accel_g[2] / a_mag];
        if !self.ready || dt_s <= 0.0 || dt_s > 0.1 {
            self.grav = target;
            self.ready = true;
            return;
        }
        let to_rad = std::f32::consts::PI / 180.0 * dt_s;
        let wx = gyro_dps[0] * to_rad;
        let wy = gyro_dps[1] * to_rad;
        let wz = gyro_dps[2] * to_rad;
        let [gx, gy, gz] = self.grav;
        let rx = gx - (wy * gz - wz * gy);
        let ry = gy - (wz * gx - wx * gz);
        let rz = gz - (wx * gy - wy * gx);
        let accel_dev = (a_mag - 1.0).abs();
        let gain = if accel_dev < 0.15 { 1.0 - (-dt_s * 4.0).exp() } else { 1.0 - (-dt_s * 0.5).exp() };
        let bx = rx + gain * (target[0] - rx);
        let by = ry + gain * (target[1] - ry);
        let bz = rz + gain * (target[2] - rz);
        let len = (bx * bx + by * by + bz * bz).sqrt();
        if len > 1e-5 {
            self.grav = [bx / len, by / len, bz / len];
            self.ready = true;
        } else {
            self.grav = target;
        }
    }

    fn project(&self, space: GyroSpace, gyro_dps: [f32; 3]) -> (f32, f32) {
        let [gx, gy, gz] = gyro_dps;
        if !self.ready || space == GyroSpace::Local {
            return (-gy, gx);
        }
        let [vx, vy, vz] = self.grav;
        match space {
            GyroSpace::Local => (-gy, gx),
            GyroSpace::Player => {
                let world_yaw = -(vy * gy + vz * gz);
                let yz = gy.hypot(gz);
                let yaw = (world_yaw.abs() * 1.41).min(yz).copysign(world_yaw);
                (-yaw, gx)
            }
            GyroSpace::World => {
                let world_yaw = -(vx * gx + vy * gy + vz * gz);
                let px = 1.0 - vx * vx;
                let py = -vy * vx;
                let pz = -vz * vx;
                let p_len2 = px * px + py * py + pz * pz;
                let pitch = if p_len2 > 1e-6 {
                    let inv = p_len2.sqrt().recip();
                    let dot = (px * gx + py * gy + pz * gz) * inv;
                    let side_reduce = ((vy.abs().max(vz.abs()) - 0.125) / 0.125).clamp(0.0, 1.0);
                    side_reduce * dot
                } else {
                    0.0
                };
                (-world_yaw, pitch)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct StillnessBias {
    bias: [f32; 3],
    elapsed: f32,
    samples: u32,
    mean_g: [f32; 3],
    var_g: [f32; 3],
    mean_a: [f32; 3],
    var_a: [f32; 3],
    has_accel: bool,
}

impl StillnessBias {
    fn reset_window(&mut self) {
        self.elapsed = 0.0;
        self.samples = 0;
        self.mean_g = [0.0; 3];
        self.var_g = [0.0; 3];
        self.mean_a = [0.0; 3];
        self.var_a = [0.0; 3];
        self.has_accel = false;
    }

    fn update(&mut self, gyro_dps: [f32; 3], accel_g: Option<[f32; 3]>, dt_s: f32) {
        if dt_s <= 0.0 || dt_s > 0.1 {
            self.reset_window();
            return;
        }
        let res = (gyro_dps[0] - self.bias[0])
            .hypot(gyro_dps[1] - self.bias[1])
            .hypot(gyro_dps[2] - self.bias[2]);
        let accel_bad = accel_g.is_some_and(|a| {
            let mag = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            !mag.is_finite() || (mag - 1.0).abs() > 0.20
        });
        if res > 6.0 || accel_bad {
            self.reset_window();
            return;
        }
        self.elapsed += dt_s;
        self.samples += 1;
        for i in 0..3 {
            let dg = gyro_dps[i] - self.mean_g[i];
            self.mean_g[i] += dg * dt_s / self.elapsed;
            self.var_g[i] += dt_s * dg * (gyro_dps[i] - self.mean_g[i]);
        }
        if let Some(a) = accel_g {
            self.has_accel = true;
            for i in 0..3 {
                let da = a[i] - self.mean_a[i];
                self.mean_a[i] += da * dt_s / self.elapsed;
                self.var_a[i] += dt_s * da * (a[i] - self.mean_a[i]);
            }
        }
        if self.elapsed < 0.25 {
            return;
        }
        let g_var = (self.var_g[0] + self.var_g[1] + self.var_g[2]) / self.elapsed;
        let a_var = (self.var_a[0] + self.var_a[1] + self.var_a[2]) / self.elapsed;
        let a_norm = (self.mean_a[0] * self.mean_a[0]
            + self.mean_a[1] * self.mean_a[1]
            + self.mean_a[2] * self.mean_a[2])
            .sqrt();
        let mean_res = (self.mean_g[0] - self.bias[0])
            .hypot(self.mean_g[1] - self.bias[1])
            .hypot(self.mean_g[2] - self.bias[2]);
        let accel_steady = !self.has_accel || ((a_norm - 1.0).abs() < 0.08 && a_var < 0.025 * 0.025);
        if self.samples >= 10 && g_var < 0.9 && mean_res < 3.0 && accel_steady {
            let alpha = 1.0 - (-self.elapsed / 1.5).exp();
            for i in 0..3 {
                let next = self.bias[i] + alpha * (self.mean_g[i] - self.bias[i]);
                self.bias[i] = next.clamp(-AUTO_CAL_MAX_BIAS_DPS, AUTO_CAL_MAX_BIAS_DPS);
            }
        }
        self.reset_window();
    }
}

#[derive(Clone, Copy)]
pub struct Motion {
    at: Instant,
    radians: [f32; 2],
}

impl Motion {
    pub fn record(slot: &mut Option<Self>, next: Option<Self>) {
        *slot = next.map(|mut current| {
            if let Some(previous) = slot.as_ref()
                && current.at.saturating_duration_since(previous.at) < MAX_AGE
            {
                current.radians[0] += previous.radians[0];
                current.radians[1] += previous.radians[1];
            }
            current
        });
    }

    pub fn drain(&mut self, now: Instant) -> [f32; 2] {
        let angle = std::mem::take(&mut self.radians);
        if now.saturating_duration_since(self.at) < MAX_AGE {
            angle
        } else {
            [0.0; 2]
        }
    }
}

#[derive(Clone, Copy)]
enum TimestampKind {
    DualSense3Mhz,
    Ds4Tick,
}

pub struct Tracker {
    cal: ImuCalibration,
    settings: Settings,
    last_sample: Option<Instant>,
    last_active: Option<Instant>,
    sensor_tick: u32,
    tick_initialized: bool,
    last_sdl_ns: u64,
    sdl_ts_initialized: bool,
    filtered: (f32, f32),
    fusion: GravityFusion,
    stillness: StillnessBias,
    driving_toggle_on: bool,
    prev_r3_down: bool,
}

impl Tracker {
    pub fn new(cal: ImuCalibration, settings: Settings) -> Self {
        Self {
            cal,
            settings,
            last_sample: None,
            last_active: None,
            sensor_tick: 0,
            tick_initialized: false,
            last_sdl_ns: 0,
            sdl_ts_initialized: false,
            filtered: (0.0, 0.0),
            fusion: GravityFusion::default(),
            stillness: StillnessBias::default(),
            driving_toggle_on: false,
            prev_r3_down: false,
        }
    }

    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
    }

    /// `gyro_dps` without the resting drift measured so far (for tilt steering).
    pub fn without_drift(&self, gyro_dps: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|i| gyro_dps[i] - self.stillness.bias[i])
    }

    pub fn sample_sony(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sony_touched(pad, data, bluetooth, l2, r3_down, false, now)
    }

    /// Samples a Sony HID report with capacitive touchpad state (for touch-gated ratcheting)
    /// and returns `(motion, cal_gyro_dps, accel_g, dt_s)` so gyro steering can reuse the
    /// exact calibrated sensor reading without double-parsing.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_sony_full(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        touched: bool,
        now: Instant,
    ) -> (Option<Motion>, Option<([f32; 3], [f32; 3], f32)>) {
        let Some((gyro_off, accel_off, tick, ts_kind)) = sony_sensor_layout(pad, data, bluetooth) else {
            self.reset_active();
            self.tick_initialized = false;
            self.last_sample = None;
            return (None, None);
        };
        let dt_step = self.compute_tick_dt(tick, ts_kind, now);
        let raw_gyro = [
            self.cal.gyro[0].rate(signed(data, gyro_off)),
            self.cal.gyro[1].rate(signed(data, gyro_off + 2)),
            self.cal.gyro[2].rate(signed(data, gyro_off + 4)),
        ];
        let raw_accel = [
            self.cal.accel[0].rate(signed(data, accel_off)),
            self.cal.accel[1].rate(signed(data, accel_off + 2)),
            self.cal.accel[2].rate(signed(data, accel_off + 4)),
        ];
        let ctx = SampleContext::from_globals(touched);
        let dt_s = dt_step.unwrap_or_default().as_secs_f32();
        let motion = self.process_sample(raw_gyro, Some(raw_accel), dt_step, l2, r3_down, ctx, now);
        let cal_gyro = [
            raw_gyro[0] - self.stillness.bias[0],
            raw_gyro[1] - self.stillness.bias[1],
            raw_gyro[2] - self.stillness.bias[2],
        ];
        (motion, Some((cal_gyro, raw_accel, dt_s)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sample_sony_touched(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        touched: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sony_with_context(pad, data, bluetooth, l2, r3_down, SampleContext::from_globals(touched), now)
    }

    pub fn sample_sony_with_context(
        &mut self,
        pad: Sony,
        data: &[u8],
        bluetooth: bool,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let Some((gyro_off, accel_off, tick, ts_kind)) = sony_sensor_layout(pad, data, bluetooth) else {
            self.reset_active();
            self.tick_initialized = false;
            self.last_sample = None;
            return None;
        };
        let dt_step = self.compute_tick_dt(tick, ts_kind, now);
        let raw_gyro = [
            self.cal.gyro[0].rate(signed(data, gyro_off)),
            self.cal.gyro[1].rate(signed(data, gyro_off + 2)),
            self.cal.gyro[2].rate(signed(data, gyro_off + 4)),
        ];
        let raw_accel = [
            self.cal.accel[0].rate(signed(data, accel_off)),
            self.cal.accel[1].rate(signed(data, accel_off + 2)),
            self.cal.accel[2].rate(signed(data, accel_off + 4)),
        ];
        self.process_sample(raw_gyro, Some(raw_accel), dt_step, l2, r3_down, ctx, now)
    }

    pub fn sample_sdl_ts(
        &mut self,
        gyro_rad_s: [f32; 3],
        accel_mps2: Option<[f32; 3]>,
        sensor_ns: u64,
        l2: f32,
        r3_down: bool,
        now: Instant,
    ) -> Option<Motion> {
        self.sample_sdl_with_context(
            gyro_rad_s,
            accel_mps2,
            sensor_ns,
            l2,
            r3_down,
            SampleContext::from_globals(true),
            now,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sample_sdl_with_context(
        &mut self,
        gyro_rad_s: [f32; 3],
        accel_mps2: Option<[f32; 3]>,
        sensor_ns: u64,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let host_dt = self
            .last_sample
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE)
            .map(|dt| dt.min(MAX_STEP));
        self.last_sample = Some(now);
        let dt_step = if sensor_ns != 0 {
            let prev = self.last_sdl_ns;
            let was_init = self.sdl_ts_initialized;
            self.last_sdl_ns = sensor_ns;
            self.sdl_ts_initialized = true;
            if was_init {
                if sensor_ns <= prev {
                    Some(Duration::ZERO)
                } else {
                    let delta = Duration::from_nanos(sensor_ns - prev);
                    if delta < MAX_AGE { Some(delta.min(MAX_STEP)) } else { host_dt }
                }
            } else {
                host_dt
            }
        } else {
            host_dt
        };
        let rad_to_deg = 180.0 / std::f32::consts::PI;
        let gyro_dps = [
            gyro_rad_s[0] * rad_to_deg,
            gyro_rad_s[1] * rad_to_deg,
            gyro_rad_s[2] * rad_to_deg,
        ];
        let accel_g = accel_mps2.map(|a| {
            [
                a[0] / STANDARD_GRAVITY,
                a[1] / STANDARD_GRAVITY,
                a[2] / STANDARD_GRAVITY,
            ]
        });
        self.process_sample(gyro_dps, accel_g, dt_step, l2, r3_down, ctx, now)
    }

    fn reset_active(&mut self) {
        self.last_active = None;
        self.filtered = (0.0, 0.0);
    }

    fn compute_tick_dt(&mut self, tick: u32, kind: TimestampKind, now: Instant) -> Option<Duration> {
        let host_dt = self
            .last_sample
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE);
        self.last_sample = Some(now);

        let dt = if self.tick_initialized {
            match kind {
                TimestampKind::DualSense3Mhz => {
                    let ticks = tick.wrapping_sub(self.sensor_tick);
                    if ticks == 0 && tick != 0 {
                        Some(Duration::ZERO)
                    } else if (1..=36_000).contains(&ticks) {
                        Some(Duration::from_secs_f32(ticks as f32 / PS5_SENSOR_HZ))
                    } else {
                        host_dt.map(|d| d.min(MAX_STEP))
                    }
                }
                TimestampKind::Ds4Tick => {
                    let ticks = (tick as u16).wrapping_sub(self.sensor_tick as u16);
                    if ticks == 0 && tick != 0 {
                        Some(Duration::ZERO)
                    } else if (1..=3_000).contains(&ticks) {
                        Some(Duration::from_secs_f32(ticks as f32 / DS4_SENSOR_HZ))
                    } else {
                        host_dt.map(|d| d.min(MAX_STEP))
                    }
                }
            }
        } else {
            host_dt.map(|d| d.min(MAX_STEP))
        };
        self.sensor_tick = tick;
        self.tick_initialized = true;
        dt
    }

    fn l2_held(&self, l2: f32, now: Instant) -> bool {
        let was_active = self
            .last_active
            .is_some_and(|t| now.saturating_duration_since(t) < MAX_AGE);
        let threshold = if was_active { STOP_L2 } else { START_L2 };
        l2 >= threshold
    }

    fn update_activation(&mut self, l2: f32, r3_down: bool, ctx: SampleContext, now: Instant) -> bool {
        let r3_rising = r3_down && !self.prev_r3_down;
        self.prev_r3_down = r3_down;

        if !ctx.in_driving_seat {
            self.driving_toggle_on = false;
        }
        if ctx.paused || !self.settings.enabled || (self.settings.touch_gate && !ctx.touched) {
            return false;
        }
        if ctx.in_driving_seat && ctx.steering_live {
            self.driving_toggle_on = false;
            return false;
        }
        if ctx.vehicle_aim && !(ctx.in_driving_seat && self.settings.driving == DrivingMode::Off) {
            return true;
        }

        if matches!(self.settings.activation, ActivationMode::WeaponHeld | ActivationMode::L2OrWeapon)
            && ctx.weapon_detection_ready
            && ctx.weapon_held
        {
            return true;
        }

        if !ctx.in_driving_seat {
            // Known to be holding nothing: L2 alone must not turn the gyro on.
            let empty_handed = ctx.weapon_detection_ready && !ctx.weapon_held;
            return match self.settings.activation {
                ActivationMode::L2Hold => !empty_handed && self.l2_held(l2, now),
                ActivationMode::WeaponHeld => {
                    if ctx.weapon_detection_ready {
                        ctx.weapon_held
                    } else {
                        self.l2_held(l2, now)
                    }
                }
                ActivationMode::L2OrWeapon => {
                    (ctx.weapon_detection_ready && ctx.weapon_held)
                        || (!empty_handed && self.l2_held(l2, now))
                }
                ActivationMode::AlwaysOn => true,
            };
        }

        match self.settings.driving {
            DrivingMode::Off => {
                self.driving_toggle_on = false;
                false
            }
            DrivingMode::L2Hold => {
                self.driving_toggle_on = false;
                self.l2_held(l2, now)
            }
            DrivingMode::R3Toggle => {
                if r3_rising {
                    self.driving_toggle_on = !self.driving_toggle_on;
                }
                self.driving_toggle_on
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn process_sample(
        &mut self,
        raw_gyro_dps: [f32; 3],
        accel_g: Option<[f32; 3]>,
        step_dt: Option<Duration>,
        l2: f32,
        r3_down: bool,
        ctx: SampleContext,
        now: Instant,
    ) -> Option<Motion> {
        let sensor_dt_s = step_dt.unwrap_or_default().as_secs_f32();
        let active = self.update_activation(l2, r3_down, ctx, now);
        if self.settings.auto_calibrate && !active && sensor_dt_s > 0.0 {
            self.stillness.update(raw_gyro_dps, accel_g, sensor_dt_s);
        } else {
            self.stillness.reset_window();
        }
        let cal_gyro = [
            raw_gyro_dps[0] - self.stillness.bias[0],
            raw_gyro_dps[1] - self.stillness.bias[1],
            raw_gyro_dps[2] - self.stillness.bias[2],
        ];
        if let Some(accel) = accel_g {
            self.fusion.update(cal_gyro, accel, sensor_dt_s);
        }

        if !active {
            self.reset_active();
            return None;
        }

        // Only while aiming: with `weapon` or `always` activation, walking around
        // with a sniper rifle keeps the normal sensitivity.
        let sniper = ctx.sniper_held && (ctx.vehicle_aim || self.l2_held(l2, now));
        let active_dt = self
            .last_active
            .map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE)
            .and(step_dt);
        self.last_active = Some(now);

        let (mut x, mut y) = self.fusion.project(self.settings.space, cal_gyro);
        let fraction = ((x.hypot(y) * COUNTS_PER_DPS - 1.125) / 0.875).clamp(0.0, 1.0);
        let weight = fraction * fraction * (3.0 - 2.0 * fraction);
        x *= weight;
        y *= weight;

        if active_dt.is_none() {
            self.filtered = (0.0, 0.0);
        } else if let Some(dt) = active_dt.filter(|_| self.settings.smoothing_ms > 0.0) {
            let alpha = 1.0 - (-dt.as_secs_f32() * 1000.0 / self.settings.smoothing_ms).exp();
            self.filtered.0 += alpha * (x - self.filtered.0);
            self.filtered.1 += alpha * (y - self.filtered.1);
            if x == 0.0 && y == 0.0 && self.filtered.0.abs().max(self.filtered.1.abs()) < 1e-6 {
                self.filtered = (0.0, 0.0);
            }
        } else {
            self.filtered = (x, y);
        }

        let (mut x, mut y) = self.filtered;
        let speed = x.hypot(y);
        if self.settings.deadzone_dps > 0.0 && speed <= self.settings.deadzone_dps {
            return Some(Motion { at: now, radians: [0.0; 2] });
        }
        if self.settings.tightening_dps > 0.0 && speed < self.settings.tightening_dps {
            let s = speed / self.settings.tightening_dps;
            x *= s;
            y *= s;
        }
        let accel = self.settings.accel_scale(x.hypot(y));
        let scale = active_dt.unwrap_or_default().as_secs_f32()
            * (std::f32::consts::PI / 180.0)
            * accel;
        let [gain_x, gain_y] = self.settings.gains(sniper);
        Some(Motion {
            at: now,
            radians: [x * gain_x * scale, y * gain_y * scale],
        })
    }
}

fn sony_sensor_layout(
    pad: Sony,
    data: &[u8],
    bluetooth: bool,
) -> Option<(usize, usize, u32, TimestampKind)> {
    let report_id = *data.first()?;
    match (pad, bluetooth, report_id, data.len()) {
        (Sony::DualSense, false, 0x01, 64..) => {
            let tick = u32::from_le_bytes([data[28], data[29], data[30], data[31]]);
            Some((16, 22, tick, TimestampKind::DualSense3Mhz))
        }
        (Sony::DualSense, true, 0x31, 78..) => {
            let tick = u32::from_le_bytes([data[29], data[30], data[31], data[32]]);
            Some((17, 23, tick, TimestampKind::DualSense3Mhz))
        }
        (Sony::DualShock4, false, 0x01, 25..) => {
            let tick = u32::from(u16::from_le_bytes([data[10], data[11]]));
            Some((13, 19, tick, TimestampKind::Ds4Tick))
        }
        (Sony::DualShock4, true, 0x11, 27..) => {
            let tick = u32::from(u16::from_le_bytes([data[12], data[13]]));
            Some((15, 21, tick, TimestampKind::Ds4Tick))
        }
        // GameSir Cyclone 2 XInput mode exposes a vendor HID report (ID 0x12)
        // in parallel with XUSB. Offsets below include the report ID byte.
        (Sony::GameSirCyclone2, false, 0x12, 25..) => {
            let tick = u32::from(u16::from_le_bytes([data[10], data[11]]));
            Some((13, 19, tick, TimestampKind::Ds4Tick))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dualsense_usb(pitch: i16, yaw: i16) -> [u8; 64] {
        let mut data = [0; 64];
        data[0] = 1;
        data[16..18].copy_from_slice(&pitch.to_le_bytes());
        data[18..20].copy_from_slice(&yaw.to_le_bytes());
        data[24..26].copy_from_slice(&8192_i16.to_le_bytes());
        data
    }

    fn ds4_usb(pitch: i16, yaw: i16, roll: i16, tick: u16) -> [u8; 64] {
        let mut data = [0; 64];
        data[0] = 0x01;
        data[10..12].copy_from_slice(&tick.to_le_bytes());
        data[13..15].copy_from_slice(&pitch.to_le_bytes());
        data[15..17].copy_from_slice(&yaw.to_le_bytes());
        data[17..19].copy_from_slice(&roll.to_le_bytes());
        data[21..23].copy_from_slice(&8192_i16.to_le_bytes());
        data
    }

    fn raw_settings() -> Settings {
        Settings {
            smoothing_ms: 0.0,
            tightening_dps: 0.0,
            deadzone_dps: 0.0,
            space: GyroSpace::Local,
            driving: DrivingMode::R3Toggle,
            auto_calibrate: false,
            ..Settings::default()
        }
    }

    #[test]
    fn angle_is_independent_of_report_rate() {
        for step in [1_u32, 4, 8] {
            let mut pad = Tracker::new(
                ImuCalibration::default(),
                Settings { gain_x: 2.5, gain_y: 1.0, ..raw_settings() },
            );
            let mut pending = None;
            let start = Instant::now();
            let mut degrees = 0.0_f32;
            for ms in (0_u32..=320).step_by(step as usize) {
                let mut data = dualsense_usb(0, -160);
                let tick = (u32::MAX - 6000).wrapping_add(ms * 3000);
                data[28..32].copy_from_slice(&tick.to_le_bytes());
                let now = start + Duration::from_millis(u64::from(ms));
                Motion::record(&mut pending, pad.sample_sony(Sony::DualSense, &data, false, 1.0, false, now));
                if ms % 16 == 0 {
                    degrees += pending.as_mut().unwrap().drain(now)[0].to_degrees();
                }
            }
            assert!((degrees - 8.0).abs() < 0.0001);
        }
    }

    #[test]
    fn sniper_sensitivity_applies_only_while_aiming_a_sniper() {
        let settings = Settings {
            gain_x: 2.0,
            sniper_gain_x: 0.5,
            activation: ActivationMode::AlwaysOn,
            ..raw_settings()
        };
        let turn = |sniper_held: bool, l2: f32| {
            let mut pad = Tracker::new(ImuCalibration::default(), settings);
            let ctx = SampleContext { weapon_held: true, sniper_held, ..Default::default() };
            let t0 = Instant::now();
            let t1 = t0 + Duration::from_millis(4);
            pad.sample_sony_with_context(Sony::DualShock4, &ds4_usb(0, -160, 0, 0), false, l2, false, ctx, t0);
            let mut m = pad
                .sample_sony_with_context(Sony::DualShock4, &ds4_usb(0, -160, 0, 750), false, l2, false, ctx, t1)
                .unwrap();
            m.drain(t1)[0].to_degrees()
        };
        assert!((turn(true, 1.0) - 0.02).abs() < 1e-5);
        assert!((turn(false, 1.0) - 0.08).abs() < 1e-5);
        assert!((turn(true, 0.0) - 0.08).abs() < 1e-5);
    }

    #[test]
    fn ds4_usb_and_bt_report_layouts_match() {
        let mut pad = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        assert!(pad.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, 0), false, 1.0, false, t0).is_some());
        let t1 = t0 + Duration::from_millis(4);
        let mut m = pad.sample_sony(Sony::DualShock4, &ds4_usb(0, -160, 0, 750), false, 1.0, false, t1).unwrap();
        assert!((m.drain(t1)[0].to_degrees() - 0.04).abs() < 1e-5);

        let usb = ds4_usb(0, -160, 0, 1500);
        let mut bt = vec![0x11, 0xC0, 0x00];
        bt.extend(&usb[1..]);
        let t2 = t1 + Duration::from_millis(4);
        let mut m_bt = pad.sample_sony(Sony::DualShock4, &bt, true, 1.0, false, t2).unwrap();
        assert!((m_bt.drain(t2)[0].to_degrees() - 0.04).abs() < 1e-5);
    }

    #[test]
    fn driving_r3_toggle_and_passenger_l2_hold() {
        let mut pad = Tracker::new(ImuCalibration::default(), raw_settings());
        let t0 = Instant::now();
        let r = dualsense_usb(0, -160);
        let drive = SampleContext { in_driving_seat: true, ..Default::default() };
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, drive, t0).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, true, drive, t0 + Duration::from_millis(4)).is_some());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, false, drive, t0 + Duration::from_millis(8)).is_some());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, true, drive, t0 + Duration::from_millis(12)).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 0.0, false, SampleContext::default(), t0 + Duration::from_millis(16)).is_none());
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext::default(), t0 + Duration::from_millis(20)).is_some());
    }

    #[test]
    fn player_space_auto_cal_and_accel() {
        let mut pad = Tracker::new(
            ImuCalibration::default(),
            Settings {
                smoothing_ms: 0.0,
                tightening_dps: 0.0,
                deadzone_dps: 0.0,
                accel_max: 3.0,
                accel_min_dps: 10.0,
                accel_max_dps: 50.0,
                space: GyroSpace::Player,
                auto_calibrate: true,
                ..Settings::default()
            },
        );
        let t0 = Instant::now();
        for step in 0..320 {
            let now = t0 + Duration::from_millis(step * 4);
            assert!(pad.sample_sdl_ts([0.0, 2.0_f32.to_radians(), 0.0], Some([0.0, STANDARD_GRAVITY, 0.0]), (step + 1) * 4_000_000, 0.0, false, now).is_none());
        }
        assert!(pad.stillness.bias[1] > 0.8);
    }

    #[test]
    fn touch_gate_and_steering_suspend_gyro_aiming() {
        let mut pad = Tracker::new(
            ImuCalibration::default(),
            Settings { touch_gate: true, ..raw_settings() },
        );
        let t0 = Instant::now();
        let r = dualsense_usb(0, -160);
        // Without touch: paused (ratcheting).
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext { touched: false, ..Default::default() }, t0).is_none());
        // With touch: active.
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, false, SampleContext { touched: true, ..Default::default() }, t0 + Duration::from_millis(4)).is_some());
        // While driving with gyro steering live: gyro aiming pauses cleanly.
        assert!(pad.sample_sony_with_context(Sony::DualSense, &r, false, 1.0, true, SampleContext { in_driving_seat: true, touched: true, steering_live: true, ..Default::default() }, t0 + Duration::from_millis(8)).is_none());
    }

    #[test]
    fn gamesir_cyclone2_vendor_report_is_parsed() {
        let mut data = [0u8; 64];
        data[0] = 0x12;
        data[10..12].copy_from_slice(&0_u16.to_le_bytes());
        data[13..15].copy_from_slice(&0_i16.to_le_bytes());
        data[15..17].copy_from_slice(&(-160_i16).to_le_bytes());
        data[17..19].copy_from_slice(&0_i16.to_le_bytes());
        data[19..21].copy_from_slice(&0_i16.to_le_bytes());
        data[21..23].copy_from_slice(&0_i16.to_le_bytes());
        data[23..25].copy_from_slice(&8192_i16.to_le_bytes());
        let mut tracker = Tracker::new(
            ImuCalibration::gamesir_cyclone2(),
            Settings {
                smoothing_ms: 0.0,
                tightening_dps: 0.0,
                deadzone_dps: 0.0,
                space: GyroSpace::Local,
                driving: DrivingMode::Off,
                auto_calibrate: false,
                ..Settings::default()
            },
        );
        let now = Instant::now();
        // The first sample only starts the clock: no time has passed yet.
        let mut first = tracker.sample_sony(Sony::GameSirCyclone2, &data, false, 1.0, false, now).unwrap();
        assert_eq!(first.drain(now), [0.0; 2]);
        let next = now + Duration::from_millis(4);
        data[10..12].copy_from_slice(&750_u16.to_le_bytes());
        let mut motion = tracker
            .sample_sony(Sony::GameSirCyclone2, &data, false, 1.0, false, next)
            .expect("second Cyclone 2 sample should produce motion");
        assert!((motion.drain(next)[0].to_degrees() - 0.04).abs() < 0.01);
    }

    #[test]
    fn gamesir_cyclone2_layout_and_calibration() {
        let cal = ImuCalibration::gamesir_cyclone2();
        for axis in cal.gyro {
            assert!((axis.rate(32767.0) - 2000.0).abs() < 0.01);
            assert!((axis.rate(-32767.0) + 2000.0).abs() < 0.01);
        }
        for axis in cal.accel {
            assert!((axis.rate(32767.0) - 4.0).abs() < 0.001);
        }
        let mut data = [0u8; 64];
        data[0] = 0x12;
        data[10..12].copy_from_slice(&0x1234_u16.to_le_bytes());
        let (gyro, accel, tick, _) = sony_sensor_layout(Sony::GameSirCyclone2, &data, false).unwrap();
        assert_eq!((gyro, accel, tick), (13, 19, 0x1234));
        assert!(sony_sensor_layout(Sony::GameSirCyclone2, &data[..24], false).is_none());
        data[0] = 0x01;
        assert!(sony_sensor_layout(Sony::GameSirCyclone2, &data, false).is_none());
    }

    #[test]
    fn cyclone2_sniper_gains_scale_both_axes() {
        let turn = |sniper_held: bool| {
            let settings = Settings {
                sniper_gain_x: 0.25,
                sniper_gain_y: 0.5,
                space: GyroSpace::Local,
                smoothing_ms: 0.0,
                tightening_dps: 0.0,
                deadzone_dps: 0.0,
                auto_calibrate: false,
                ..Settings::default()
            };
            let mut pad = Tracker::new(ImuCalibration::gamesir_cyclone2(), settings);
            let ctx = SampleContext { weapon_held: true, sniper_held, ..Default::default() };
            let mut data = [0u8; 64];
            data[0] = 0x12;
            data[13..15].copy_from_slice(&800_i16.to_le_bytes());
            data[15..17].copy_from_slice(&800_i16.to_le_bytes());
            data[23..25].copy_from_slice(&8192_i16.to_le_bytes());
            let t0 = Instant::now();
            let t1 = t0 + Duration::from_millis(4);
            pad.sample_sony_with_context(Sony::GameSirCyclone2, &data, false, 1.0, false, ctx, t0);
            data[10..12].copy_from_slice(&750_u16.to_le_bytes());
            let mut motion = pad.sample_sony_with_context(Sony::GameSirCyclone2, &data, false, 1.0, false, ctx, t1).unwrap();
            motion.drain(t1)
        };
        let (normal, scoped) = (turn(false), turn(true));
        assert!(normal[0] != 0.0 && normal[1] != 0.0);
        assert!((scoped[0] / normal[0] - 0.25).abs() < 1e-3);
        assert!((scoped[1] / normal[1] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn l2_does_nothing_when_empty_handed() {
        for activation in [ActivationMode::L2Hold, ActivationMode::L2OrWeapon] {
            let mut pad = Tracker::new(ImuCalibration::default(), Settings { activation, ..raw_settings() });
            let mut on = |ready: bool, held: bool| {
                let ctx = SampleContext { weapon_detection_ready: ready, weapon_held: held, ..Default::default() };
                pad.update_activation(1.0, false, ctx, Instant::now())
            };
            assert!(!on(true, false), "empty hands");
            assert!(on(true, true), "weapon in hand");
            // Without weapon detection L2 keeps working as before.
            assert!(on(false, false));
        }
    }
}
