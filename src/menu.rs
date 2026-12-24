// SPDX-License-Identifier: GPL-3.0-or-later
//! In-game live settings overlay.
//!
//! Open / close with `F4` (configurable) or **RB + D-pad down** on a
//! controller; `Shift+F4` reloads `GyroAim.ini`. Every change applies
//! immediately and saves to `GyroAim.ini`.
//!
//! The overlay is a translucent, topmost tool window drawn over the game's
//! client area. It never takes focus (no taskbar button, no Alt-Tab entry, so
//! a fullscreen game is not minimised), and is hidden whenever the game is not
//! the foreground window. While it is open, its navigation keys are held back
//! from the game by a low-level keyboard hook and controller input is held back
//! through the `XInputGetState` hook (see `steering.rs`).
//!
//! The last row opens the remapping pages (`remap/pages.rs`), which edit
//! `GyroRemap.ini`; this file only draws their rows and passes the input on.
//!
//! The same window also shows a short notice when a GyroAim update is out.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreateSolidBrush, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, HDC, InvalidateRect, PAINTSTRUCT,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION, HHOOK, HWND_TOPMOST,
    IDC_ARROW, IsIconic, IsWindow, KBDLLHOOKSTRUCT, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MSG,
    PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEWHEEL, WM_PAINT, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_sys::w;

use crate::config::{self, Settings};
use crate::remap::pages::{Act, Kind, Pages, Row};
use crate::{input, remap, update};

static OPEN: AtomicBool = AtomicBool::new(false);
static SELECTED: AtomicUsize = AtomicUsize::new(0);
static MENU_HWND: AtomicIsize = AtomicIsize::new(0);
/// Notice waiting to be shown (e.g. "update available").
static NOTICE: Mutex<Option<String>> = Mutex::new(None);

const ITEM_COUNT: usize = 18;
/// The row that opens the remapping pages.
const REMAP_ITEM: usize = 17;
const TICK_MS: u32 = 16;
const NOTICE_FOR: Duration = Duration::from_secs(9);
const STATUS_REFRESH: Duration = Duration::from_millis(500);
const ALPHA: u8 = 240;

/// Posted by the keyboard hook: `wparam` is the virtual key.
const WM_APP_KEY: u32 = WM_APP + 1;
/// Posted from other threads to re-evaluate what to show right away.
const WM_APP_REFRESH: u32 = WM_APP + 2;
const WM_APP_TOGGLE: u32 = WM_APP + 3;

// Layout at 1080p; scaled with the game's height.
const WIN_W: i32 = 480;
const HEADER_H: i32 = 46;
const STATUS_H: i32 = 26;
const ROW_H: i32 = 27;
const FOOTER_H: i32 = 50;
const VALUE_W: i32 = 170;
/// The remapping pages have longer names and values.
const REMAP_WIN_W: i32 = 640;
const REMAP_VALUE_W: i32 = 270;
const PAD_X: i32 = 18;
const NOTICE_W: i32 = 600;
const NOTICE_H: i32 = 64;
const NOTICE_TOP: i32 = 36;

const RGB_BG: COLORREF = 0x001E1916; // #16191E
const RGB_ROW_ALT: COLORREF = 0x00241F1B; // #1B1F24
const RGB_SEL: COLORREF = 0x00573A22; // #223A57
const RGB_HEADER: COLORREF = 0x00171310; // #101317
const RGB_BORDER: COLORREF = 0x00463A30; // #303A46
const RGB_TEXT: COLORREF = 0x00F0EAE4; // #E4EAF0
const RGB_DIM: COLORREF = 0x00ACA096; // #96A0AC
const RGB_ACCENT: COLORREF = 0x00FFBE7A; // #7ABEFF
const RGB_GOOD: COLORREF = 0x0078DC8C; // #8CDC78
const RGB_WARN: COLORREF = 0x0060BEFF; // #FFBE60

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// Queues a short notice shown at the top of the game window the next time
/// the game is in the foreground (used for "update available").
pub fn notify(text: String) {
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
    post(WM_APP_REFRESH, 0);
}

/// Opens or closes the settings overlay from any thread.
pub fn toggle() {
    post(WM_APP_TOGGLE, 0);
}

fn post(msg: u32, wparam: WPARAM) {
    let hwnd = MENU_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, msg, wparam, 0) };
    }
}

/// Starts the overlay thread (hotkeys, controller shortcut, drawing).
pub fn start() {
    let _ = std::thread::Builder::new().name("gyro-aim-menu".into()).spawn(run_window);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hidden,
    Menu,
    Remap,
    Notice,
}

impl Mode {
    fn is_menu(self) -> bool {
        matches!(self, Mode::Menu | Mode::Remap)
    }

    /// `(window width, value column width)`.
    fn widths(self) -> (i32, i32) {
        if self == Mode::Remap { (REMAP_WIN_W, REMAP_VALUE_W) } else { (WIN_W, VALUE_W) }
    }
}

struct Ui {
    hwnd: HWND,
    mode: Mode,
    placed: Option<(RECT, Mode)>,
    scale: f32,
    game: HWND,
    prev_hotkey: bool,
    prev_combo: bool,
    /// After the controller shortcut fires, ignore the pad until it is released.
    pad_quiet: bool,
    repeater: input::Repeater,
    hook: HHOOK,
    notice: Option<(String, Option<Instant>)>,
    last_status: Instant,
}

thread_local! {
    /// The remapping pages while they are open, and the first row shown.
    static PAGES: RefCell<Option<(Pages, usize)>> = const { RefCell::new(None) };
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|ui| ui.borrow_mut().as_mut().map(f))
}

/// Runs `f` on the remapping pages; `None` when they aren't open.
fn with_pages<R>(f: impl FnOnce(&mut Pages) -> R) -> Option<R> {
    PAGES.with(|p| p.borrow_mut().as_mut().map(|(pages, _)| f(pages)))
}

fn run_window() {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());
        let class_name = w!("GyroAimOverlay");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name,
        };
        let _ = RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_name,
            w!("GyroAim"),
            WS_POPUP,
            0,
            0,
            WIN_W,
            200,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null::<c_void>(),
        );
        if hwnd.is_null() {
            tracing::warn!("GyroAim could not create the settings overlay window");
            return;
        }
        SetLayeredWindowAttributes(hwnd, 0, ALPHA, LWA_ALPHA);
        UI.with(|ui| {
            *ui.borrow_mut() = Some(Ui {
                hwnd,
                mode: Mode::Hidden,
                placed: None,
                scale: 1.0,
                game: std::ptr::null_mut(),
                prev_hotkey: false,
                prev_combo: false,
                pad_quiet: false,
                repeater: input::Repeater::default(),
                hook: std::ptr::null_mut(),
                notice: None,
                last_status: Instant::now(),
            })
        });
        MENU_HWND.store(hwnd as isize, Ordering::Release);
        SetTimer(hwnd, 1, TICK_MS, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The game's window when it (not some other app) is in the foreground.
fn game_foreground(ours: HWND) -> Option<HWND> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == ours || IsIconic(fg) != 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        (pid == std::process::id()).then_some(fg)
    }
}

fn key_down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

fn set_open(open: bool) {
    OPEN.store(open, Ordering::Release);
    if open {
        // The menu shows any pending notice itself.
        with_ui(|ui| ui.notice = None);
        NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
    PAGES.with(|p| p.borrow_mut().take());
    tracing::debug!(open, "GyroAim settings menu toggled");
}

fn tick() {
    let Some(ours) = with_ui(|ui| ui.hwnd) else {
        return;
    };
    let now = Instant::now();
    let game = game_foreground(ours);
    let settings = config::current();

    // Keyboard hotkey (F4 by default; Shift+F4 reloads the INI).
    let hotkey = settings.menu_vk.is_some_and(key_down);
    let hotkey_rising = with_ui(|ui| std::mem::replace(&mut ui.prev_hotkey, hotkey)) == Some(false) && hotkey;
    if hotkey_rising && game.is_some() {
        if key_down(u32::from(VK_SHIFT)) {
            let reloaded = config::reload_from_disk();
            tracing::info!(
                enabled = reloaded.enabled,
                activation = ?reloaded.activation,
                driving = ?reloaded.driving,
                space = ?reloaded.space,
                touch_gate = reloaded.touch_gate,
                steering = reloaded.steering,
                "GyroAim reloaded settings from GyroAim.ini"
            );
            repaint();
        } else {
            set_open(!is_open());
        }
    }

    // Controller: RB + D-pad down toggles; D-pad / A / B / Y drive the menu.
    let buttons = if game.is_some() { input::poll() } else { 0 };
    let combo = buttons & input::MENU_COMBO == input::MENU_COMBO;
    let (pressed, repeated, quiet) = with_ui(|ui| {
        let (pressed, repeated) = ui.repeater.update(buttons, now);
        if combo && !ui.prev_combo {
            ui.pad_quiet = true;
        }
        ui.prev_combo = combo;
        let quiet = ui.pad_quiet;
        if ui.pad_quiet && buttons & !input::RB == 0 {
            ui.pad_quiet = false;
        }
        (pressed, repeated, quiet)
    })
    .unwrap_or_default();
    if with_pages(|p| p.capturing()) == Some(true) {
        // The next press picks an input, so it must not steer the menu.
        let (raw, touch) = if game.is_some() { remap::raw_inputs() } else { (0, 0) };
        let ended = with_pages(|p| p.poll_capture(raw, touch, now)) == Some(true);
        with_ui(|ui| ui.pad_quiet = true);
        if ended {
            repaint();
        }
    } else if combo && pressed & input::MENU_COMBO != 0 {
        set_open(!is_open());
    } else if is_open() && !quiet && buttons & input::RB == 0 {
        let nav = pressed | repeated;
        if nav & input::UP != 0 {
            move_selection(-1);
        }
        if nav & input::DOWN != 0 {
            move_selection(1);
        }
        if nav & input::LEFT != 0 {
            act(Act::Left);
        }
        if nav & input::RIGHT != 0 {
            act(Act::Right);
        }
        if pressed & input::A != 0 {
            act(Act::Go);
        }
        if pressed & input::B != 0 {
            back();
        }
        if pressed & input::Y != 0 && with_pages(|_| ()).is_none() {
            update::open_release_page();
        }
    }

    // Pick up a queued notice.
    if let Some(text) = NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take() {
        with_ui(|ui| ui.notice = Some((text, None)));
    }

    let mode = if game.is_none() {
        Mode::Hidden
    } else if is_open() {
        if with_pages(|_| ()).is_some() { Mode::Remap } else { Mode::Menu }
    } else {
        with_ui(|ui| match &mut ui.notice {
            Some((_, shown)) => {
                let since = *shown.get_or_insert(now);
                if now.saturating_duration_since(since) < NOTICE_FOR {
                    Mode::Notice
                } else {
                    ui.notice = None;
                    Mode::Hidden
                }
            }
            None => Mode::Hidden,
        })
        .unwrap_or(Mode::Hidden)
    };
    apply_mode(mode, game);

    // Keep the hook / pad status line live.
    let status_due = mode.is_menu()
        && with_ui(|ui| {
            let due = now.saturating_duration_since(ui.last_status) >= STATUS_REFRESH;
            if due {
                ui.last_status = now;
            }
            due
        })
        .unwrap_or(false);
    if status_due {
        with_pages(|p| {
            if !p.capturing() {
                p.refresh();
            }
        });
        repaint();
    }
}

fn apply_mode(mode: Mode, game: Option<HWND>) {
    with_ui(|ui| {
        if let Some(g) = game {
            ui.game = g;
        }
        let target = match (mode, game_client_rect(ui.game)) {
            (Mode::Hidden, _) | (_, None) => None,
            (mode, Some(client)) => Some((client, mode)),
        };
        if target.map(|(r, m)| (rect_key(r), m)) == ui.placed.map(|(r, m)| (rect_key(r), m)) {
            return;
        }
        ui.placed = target;
        ui.mode = target.map_or(Mode::Hidden, |(_, m)| m);
        update_kbd_hook(ui);
        let Some((client, mode)) = target else {
            unsafe { ShowWindow(ui.hwnd, SW_HIDE) };
            return;
        };
        let game_h = (client.bottom - client.top).max(1);
        ui.scale = (game_h as f32 / 1080.0).clamp(1.0, 2.5);
        let s = |v: i32| (v as f32 * ui.scale).round() as i32;
        let (w, h, x, y) = match mode {
            Mode::Notice => {
                let (w, h) = (s(NOTICE_W), s(NOTICE_H));
                (w, h, client.left + (client.right - client.left - w) / 2, client.top + s(NOTICE_TOP))
            }
            _ => {
                let w = s(mode.widths().0);
                let h = s(HEADER_H + STATUS_H + ITEM_COUNT as i32 * ROW_H + FOOTER_H);
                (
                    w,
                    h,
                    client.left + (client.right - client.left - w) / 2,
                    client.top + ((client.bottom - client.top - h) / 2).max(0),
                )
            }
        };
        unsafe {
            SetWindowPos(ui.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            ShowWindow(ui.hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(ui.hwnd, std::ptr::null(), 0);
        }
    });
}

fn rect_key(r: RECT) -> (i32, i32, i32, i32) {
    (r.left, r.top, r.right, r.bottom)
}

/// The game's client area in screen coordinates.
fn game_client_rect(game: HWND) -> Option<RECT> {
    unsafe {
        if game.is_null() || IsWindow(game) == 0 {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetClientRect(game, &mut rc) == 0 || rc.right <= 0 || rc.bottom <= 0 {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        ClientToScreen(game, &mut origin);
        Some(RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x + rc.right,
            bottom: origin.y + rc.bottom,
        })
    }
}

/// Keeps the low-level keyboard hook installed exactly while the menu shows.
fn update_kbd_hook(ui: &mut Ui) {
    let want = ui.mode.is_menu();
    unsafe {
        if want && ui.hook.is_null() {
            ui.hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_hook), GetModuleHandleW(std::ptr::null()), 0);
        } else if !want && !ui.hook.is_null() {
            UnhookWindowsHookEx(ui.hook);
            ui.hook = std::ptr::null_mut();
        }
    }
}

const NAV_KEYS: [u16; 9] = [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_SPACE, VK_ESCAPE, b'R' as u16, b'U' as u16];

/// The navigation key held down right now, to tell a press from its auto-repeat.
static HELD_KEY: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn kbd_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && is_open() && lparam != 0 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = info.vkCode as u16;
            let ours = MENU_HWND.load(Ordering::Acquire) as HWND;
            if NAV_KEYS.contains(&vk) && game_foreground(ours).is_some() {
                if matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                    let repeat = HELD_KEY.swap(info.vkCode, Ordering::AcqRel) == info.vkCode;
                    // Holding an arrow repeats; holding Enter must not press through several pages.
                    if !repeat || matches!(vk, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT) {
                        post(WM_APP_KEY, usize::from(vk));
                    }
                } else {
                    HELD_KEY.store(0, Ordering::Release);
                }
                return 1; // keep it from the game
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

fn on_key(vk: u16) {
    if with_pages(|p| p.capturing()) == Some(true) && vk != VK_ESCAPE {
        return;
    }
    match vk {
        VK_ESCAPE => back(),
        VK_UP => move_selection(-1),
        VK_DOWN => move_selection(1),
        VK_LEFT => act(Act::Left),
        VK_RIGHT => act(Act::Right),
        VK_RETURN | VK_SPACE => act(Act::Go),
        v if v == u16::from(b'R') => {
            if with_pages(Pages::refresh).is_none() {
                let _ = config::reload_from_disk();
            }
            repaint();
        }
        v if v == u16::from(b'U') => update::open_release_page(),
        _ => {}
    }
}

fn move_selection(delta: i32) {
    if with_pages(|p| p.move_selection(delta)).is_none() {
        let sel = SELECTED.load(Ordering::Acquire) as i32;
        SELECTED.store((sel + delta).rem_euclid(ITEM_COUNT as i32) as usize, Ordering::Release);
    }
    repaint();
}

/// Changes or opens the selected row.
fn act(act: Act) {
    if with_pages(|p| p.act(act)).is_none() {
        let sel = SELECTED.load(Ordering::Acquire);
        if sel != REMAP_ITEM {
            let mut next = config::current();
            adjust_item(&mut next, sel, if act == Act::Left { -1 } else { 1 });
            config::update_and_save(next);
        } else if act == Act::Go {
            PAGES.with(|p| *p.borrow_mut() = Pages::open().map(|pages| (pages, 0)));
        }
    }
    repaint();
}

/// B / Esc: one page back, or closes the menu.
fn back() {
    match with_pages(Pages::back) {
        Some(true) => {}
        Some(false) => {
            PAGES.with(|p| p.borrow_mut().take());
        }
        None => set_open(false),
    }
    repaint();
}

fn repaint() {
    let hwnd = MENU_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe { InvalidateRect(hwnd as HWND, std::ptr::null(), 0) };
    }
}

pub fn item_row(settings: &Settings, index: usize) -> (&'static str, String) {
    let on_off = |b: bool| if b { "On".to_string() } else { "Off".to_string() };
    match index {
        0 => ("Gyro Aiming", on_off(settings.enabled)),
        1 => ("Horizontal Sens", format!("{}%", (settings.gain_x * 100.0).round() as i32)),
        2 => ("Vertical Sens", format!("{}%", (settings.gain_y.abs() * 100.0).round() as i32)),
        3 => ("Invert Vertical", on_off(settings.gain_y < 0.0)),
        4 => ("Activation", settings.activation.label().to_string()),
        5 => ("Driving Gyro", settings.driving.label().to_string()),
        6 => ("Gyro Space", settings.space.label().to_string()),
        7 => ("Smoothing", format!("{:.0} ms", settings.smoothing_ms)),
        8 => ("Stabilization", format!("{:.1} deg/s", settings.tightening_dps)),
        9 => ("Deadzone", format!("{:.1} deg/s", settings.deadzone_dps)),
        10 => ("Acceleration", format!("{:.2}x", settings.accel_max)),
        11 => ("Auto Calibrate", on_off(settings.auto_calibrate)),
        12 => ("Touchpad Gate", on_off(settings.touch_gate)),
        13 => ("Gyro Steering", on_off(settings.steering)),
        14 => ("Steering Sens", format!("{:.2}x", settings.steering_sensitivity)),
        15 => ("Steering Deadzone", format!("{:.1} deg", settings.steering_deadzone_deg)),
        16 => ("Check for Updates", on_off(settings.check_updates)),
        REMAP_ITEM => ("Button Remapping", match remap::rule_count() {
            0 => "Off".to_string(),
            1 => "1 rule".to_string(),
            n => format!("{n} rules"),
        }),
        _ => ("", String::new()),
    }
}

pub fn adjust_item(settings: &mut Settings, index: usize, dir: i32) {
    let step_f = |v: f32, delta: f32, min: f32, max: f32| (v + delta * dir as f32).clamp(min, max);
    match index {
        0 => settings.enabled = !settings.enabled,
        1 => {
            let pct = ((settings.gain_x * 100.0).round() as i32 + dir * 5).clamp(1, 300);
            settings.gain_x = pct as f32 / 100.0;
        }
        2 => {
            let sign = if settings.gain_y < 0.0 { -1.0 } else { 1.0 };
            let pct = ((settings.gain_y.abs() * 100.0).round() as i32 + dir * 5).clamp(1, 300);
            settings.gain_y = sign * pct as f32 / 100.0;
        }
        3 => settings.gain_y = -settings.gain_y,
        4 => settings.activation = settings.activation.cycle(dir),
        5 => settings.driving = settings.driving.cycle(dir),
        6 => settings.space = settings.space.cycle(dir),
        7 => settings.smoothing_ms = step_f(settings.smoothing_ms, 2.0, 0.0, 50.0),
        8 => settings.tightening_dps = step_f(settings.tightening_dps, 0.5, 0.0, 20.0),
        9 => settings.deadzone_dps = step_f(settings.deadzone_dps, 0.1, 0.0, 5.0),
        10 => settings.accel_max = step_f(settings.accel_max, 0.1, 1.0, 4.0),
        11 => settings.auto_calibrate = !settings.auto_calibrate,
        12 => settings.touch_gate = !settings.touch_gate,
        13 => settings.steering = !settings.steering,
        14 => settings.steering_sensitivity = step_f(settings.steering_sensitivity, 0.1, 0.2, 5.0),
        15 => settings.steering_deadzone_deg = step_f(settings.steering_deadzone_deg, 0.5, 0.0, 15.0),
        16 => settings.check_updates = !settings.check_updates,
        _ => {}
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Painter {
    hdc: HDC,
    scale: f32,
}

impl Painter {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    unsafe fn fill(&self, rc: RECT, color: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(self.hdc, &rc, brush);
            DeleteObject(brush);
        }
    }

    unsafe fn text(&self, s: &str, mut rc: RECT, color: COLORREF, align: u32) {
        if s.is_empty() {
            return; // DrawTextW faults on an empty Vec's pointer
        }
        unsafe {
            SetTextColor(self.hdc, color);
            let wide = to_wide(s);
            DrawTextW(
                self.hdc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut rc,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
    }

    unsafe fn font(&self, px: i32, weight: i32) -> *mut c_void {
        unsafe { CreateFontW(-self.s(px), 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI")) }
    }
}

/// What the open page shows.
struct View {
    remap: bool,
    title: String,
    status: String,
    warn: bool,
    rows: Vec<Row>,
    sel: usize,
    /// First row on screen.
    top: usize,
}

/// First row to show so that `sel` stays on screen, moving as little as possible.
fn scroll(top: usize, sel: usize, count: usize) -> usize {
    top.clamp((sel + 1).saturating_sub(ITEM_COUNT), sel).min(count.saturating_sub(ITEM_COUNT))
}

fn view(settings: &Settings) -> View {
    let remap = PAGES.with(|p| {
        p.borrow_mut().as_mut().map(|(pages, top)| {
            let (rows, sel, (status, warn)) = (pages.rows(), pages.selected(), pages.status());
            *top = scroll(*top, sel, rows.len());
            View { remap: true, title: pages.title(), status, warn, rows, sel, top: *top }
        })
    });
    remap.unwrap_or_else(|| View {
        remap: false,
        title: "GyroAim  Live Settings".into(),
        status: format!("Hook: {}   ·   Pad: {}", crate::hook::status_label(), crate::hid::connected_summary()),
        warn: false,
        rows: (0..ITEM_COUNT)
            .map(|i| {
                let (label, value) = item_row(settings, i);
                Row { label: label.into(), value, kind: if i == REMAP_ITEM { Kind::Link } else { Kind::Value } }
            })
            .collect(),
        sel: SELECTED.load(Ordering::Acquire),
        top: 0,
    })
}

unsafe fn paint_menu(p: &Painter, rc: RECT) {
    unsafe {
        let settings = config::current();
        let s = |v| p.s(v);
        let body = p.font(15, 500);
        let title_font = p.font(18, 600);
        let small = p.font(13, 400);

        p.fill(rc, RGB_BG);

        let view = view(&settings);

        // Header: title, version / update badge.
        p.fill(RECT { bottom: s(HEADER_H), ..rc }, RGB_HEADER);
        let header = RECT { left: s(PAD_X), top: 0, right: rc.right - s(PAD_X), bottom: s(HEADER_H) };
        let old = SelectObject(p.hdc, title_font);
        p.text(&view.title, header, RGB_ACCENT, DT_LEFT);
        SelectObject(p.hdc, small);
        match update::available() {
            _ if view.remap => {
                if view.rows.len() > ITEM_COUNT {
                    p.text(&format!("{} / {}", view.sel + 1, view.rows.len()), header, RGB_DIM, DT_RIGHT);
                }
            }
            Some(tag) => p.text(&format!("Update {tag} out  ·  U / Y"), header, RGB_GOOD, DT_RIGHT),
            None => p.text(&format!("v{}", update::CURRENT), header, RGB_DIM, DT_RIGHT),
        }

        // Status line.
        let status = RECT { top: s(HEADER_H), bottom: s(HEADER_H + STATUS_H), ..rc };
        p.fill(status, RGB_ROW_ALT);
        p.text(
            &view.status,
            RECT { left: s(PAD_X), right: rc.right - s(PAD_X), ..status },
            if view.warn { RGB_WARN } else { RGB_DIM },
            DT_LEFT,
        );

        // Rows.
        SelectObject(p.hdc, body);
        let list_top = s(HEADER_H + STATUS_H);
        let value_w = if view.remap { REMAP_VALUE_W } else { VALUE_W };
        for (line, (i, item)) in view.rows.iter().enumerate().skip(view.top).take(ITEM_COUNT).enumerate() {
            let top = list_top + p.s(line as i32 * ROW_H);
            let bottom = list_top + p.s((line as i32 + 1) * ROW_H);
            let row = RECT { left: 0, top, right: rc.right, bottom };
            let selected = i == view.sel;
            if selected {
                p.fill(row, RGB_SEL);
                p.fill(RECT { right: s(4), ..row }, RGB_ACCENT);
            } else if i % 2 == 1 {
                p.fill(row, RGB_ROW_ALT);
            }
            let color = match (item.kind, selected) {
                (Kind::Danger, _) => RGB_WARN,
                (_, true) => RGB_ACCENT,
                _ => RGB_TEXT,
            };
            p.text(&item.label, RECT { left: s(PAD_X), right: rc.right - s(value_w), ..row }, color, DT_LEFT);
            let value = match item.kind {
                Kind::Link => format!("{}  ›", item.value),
                Kind::Value if selected => format!("‹  {}  ›", item.value),
                _ => item.value.clone(),
            };
            p.text(&value, RECT { left: rc.right - s(value_w), right: rc.right - s(PAD_X), ..row }, RGB_TEXT, DT_RIGHT);
        }

        // Footer: keyboard and controller hints.
        let footer_top = list_top + p.s(ITEM_COUNT as i32 * ROW_H);
        p.fill(RECT { top: footer_top, ..rc }, RGB_HEADER);
        SelectObject(p.hdc, small);
        let key = config::format_vk(settings.menu_vk);
        let half = (rc.bottom - footer_top) / 2;
        let line = |n: i32| RECT {
            left: s(PAD_X),
            right: rc.right - s(PAD_X),
            top: footer_top + n * half,
            bottom: footer_top + (n + 1) * half,
        };
        let (keys, pad) = if view.remap {
            (
                format!("Keys   ↑↓ select   ←→ change / clear   Enter open   Esc back   {key} close"),
                "Pad    D-pad select / change   A open / change   B back   RB + ↓ close",
            )
        } else {
            (
                format!("Keys   ↑↓ select   ←→ change   Enter open   R reload   Esc / {key} close"),
                "Pad    D-pad select / change   A change / open   B close   RB + ↓ toggle",
            )
        };
        p.text(&keys, line(0), RGB_DIM, DT_LEFT);
        p.text(pad, line(1), RGB_DIM, DT_LEFT);

        SelectObject(p.hdc, old);
        DeleteObject(body);
        DeleteObject(title_font);
        DeleteObject(small);
    }
}

unsafe fn paint_notice(p: &Painter, rc: RECT, text: &str) {
    unsafe {
        let title_font = p.font(16, 600);
        let small = p.font(13, 400);
        p.fill(rc, RGB_HEADER);
        p.fill(RECT { right: p.s(5), ..rc }, RGB_GOOD);
        let mid = (rc.top + rc.bottom) / 2;
        let inner = RECT { left: p.s(PAD_X), right: rc.right - p.s(PAD_X), ..rc };
        let old = SelectObject(p.hdc, title_font);
        p.text(text, RECT { top: rc.top + p.s(6), bottom: mid, ..inner }, RGB_GOOD, DT_LEFT);
        SelectObject(p.hdc, small);
        let key = config::format_vk(config::current().menu_vk);
        p.text(
            &format!("Open GyroAim with {key} or RB + D-pad down, then press U / Y for the download page"),
            RECT { top: mid, bottom: rc.bottom - p.s(6), ..inner },
            RGB_DIM,
            DT_LEFT,
        );
        SelectObject(p.hdc, old);
        DeleteObject(title_font);
        DeleteObject(small);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        // Draw off-screen first so live status refreshes never flicker.
        let hdc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, rc.right.max(1), rc.bottom.max(1));
        let old_bmp = SelectObject(hdc, bmp);
        SetBkMode(hdc, TRANSPARENT as i32);

        let (mode, scale, notice) =
            with_ui(|ui| (ui.mode, ui.scale, ui.notice.as_ref().map(|n| n.0.clone()))).unwrap_or((Mode::Hidden, 1.0, None));
        let p = Painter { hdc, scale };
        match mode {
            Mode::Menu | Mode::Remap => paint_menu(&p, rc),
            Mode::Notice => paint_notice(&p, rc, notice.as_deref().unwrap_or_default()),
            Mode::Hidden => p.fill(rc, RGB_BG),
        }
        let border = CreateSolidBrush(RGB_BORDER);
        FrameRect(hdc, &rc, border);
        DeleteObject(border);

        BitBlt(screen, 0, 0, rc.right, rc.bottom, hdc, 0, 0, SRCCOPY);
        SelectObject(hdc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(hdc);
        EndPaint(hwnd, &ps);
    }
}

fn on_click(x: i32, y: i32) {
    let Some((scale, mode)) = with_ui(|ui| (ui.scale, ui.mode)) else {
        return;
    };
    if !mode.is_menu() || with_pages(|p| p.capturing()) == Some(true) {
        return;
    }
    let s = |v: i32| (v as f32 * scale).round() as i32;
    let list_top = s(HEADER_H + STATUS_H);
    let list_bottom = list_top + s(ITEM_COUNT as i32 * ROW_H);
    if y < list_top || y >= list_bottom {
        return;
    }
    let view = view(&config::current());
    let idx = view.top + (((y - list_top) as f32 / (ROW_H as f32 * scale)) as usize).min(ITEM_COUNT - 1);
    let Some(kind) = view.rows.get(idx).map(|r| r.kind) else {
        return;
    };
    if with_pages(|p| p.select(idx)).is_none() {
        SELECTED.store(idx, Ordering::Release);
    }
    let (width, value_w) = mode.widths();
    if kind != Kind::Value {
        act(Act::Go);
    } else if view.sel == idx || x >= s(width) - s(value_w) {
        // Left half of the value column steps down, right half steps up.
        act(if x < s(width) - s(value_w) / 2 { Act::Left } else { Act::Right });
    }
    repaint();
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            unsafe { paint(hwnd) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER | WM_APP_REFRESH => {
            tick();
            0
        }
        WM_APP_KEY => {
            on_key(wparam as u16);
            0
        }
        WM_APP_TOGGLE => {
            set_open(!is_open());
            tick();
            0
        }
        // Clicking the overlay must never pull focus away from the game.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xffff) as i16 as i32;
            let y = ((lparam >> 16) & 0xffff) as i16 as i32;
            on_click(x, y);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xffff) as i16;
            if is_open() {
                if with_pages(|p| p.capturing()).is_some_and(|c| !c) {
                    move_selection(if delta > 0 { -1 } else { 1 });
                } else if with_pages(|_| ()).is_none() {
                    act(if delta > 0 { Act::Right } else { Act::Left });
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_adjusts_and_formats_all_items() {
        let mut s = Settings::default();
        for i in 0..ITEM_COUNT {
            let (label, value) = item_row(&s, i);
            assert!(!label.is_empty());
            assert!(!value.is_empty());
        }
        adjust_item(&mut s, 0, 1);
        assert!(!s.enabled);
        adjust_item(&mut s, 1, 2);
        assert!((s.gain_x - 1.10).abs() < 1e-5);
        adjust_item(&mut s, 4, 1);
        assert_eq!(s.activation, config::ActivationMode::WeaponHeld);
        adjust_item(&mut s, 12, 1);
        assert!(s.touch_gate);
        adjust_item(&mut s, 13, 1);
        assert!(s.steering);
        adjust_item(&mut s, 16, 1);
        assert!(!s.check_updates);
    }

    #[test]
    fn long_pages_scroll_just_enough() {
        assert_eq!(scroll(0, 5, 10), 0);
        assert_eq!(scroll(0, ITEM_COUNT - 1, 70), 0);
        assert_eq!(scroll(0, ITEM_COUNT, 70), 1);
        assert_eq!(scroll(20, 19, 70), 19);
        assert_eq!(scroll(0, 69, 70), 70 - ITEM_COUNT);
        assert_eq!(scroll(52, 0, 70), 0);
        assert_eq!(scroll(30, 2, 5), 0);
    }
}
