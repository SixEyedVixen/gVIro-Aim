# gVIro Aim (`GyroAim.dll`)

Standalone pure-Rust 6-DOF gyro aiming & tilt steering mod for [VODKA](https://github.com/skuza-oss/vodka), **Larp More Better** (`v0.6.3`), and **Tequila** (GTA VI Xbox Series build `1.0.2.1`).

Drop `GyroAim.dll` into the layer's `mods\` folder — no custom fork or ViceHook required (uses ViceHook's `getGameBase` / `getGameVersion` as a fast path when installed, otherwise locates the mapped `1.0.2.1` image directly).

https://github.com/user-attachments/assets/f190e0f2-e044-44b1-95f0-b73130ab2c6f

## Screenshots

![GyroAim in-game live settings overlay](screenshots/overlay.jpg)

## Compatibility

Verified against source for build `1.0.2.1` (`b99f876b...`, PE timestamp `1_794_606_036`):

| Layer | Status | Notes |
|---|---|---|
| **VODKA** | Supported | Drop into `mods\`. Disable built-in `LARP_DS_GYRO=1` if your build includes it so turns don't double up. |
| **Larp More Better** (`v0.6.3`) | Supported | Drop into `<larp-root>\mods`, `<exe-dir>\mods`, or `%LOCALAPPDATA%\larp\mods`. Loads after the title image is ready and chains cleanly with `mousehook`. |
| **Tequila** (`main`) | Supported | Drop into `mods\` beside the exe (or `LARP_MODS_DIR`). Chains cleanly with `mouselook`. |
| **PengVIn** (native Linux) | New, not yet tried in game | Uses its own package, `GyroAim-PengVIn-<version>-linux-x86_64.zip`, not `GyroAim.dll`. Same settings, overlay and remapping. See [pengvin/README.md](pengvin/README.md). |

Settings and remap rules below apply to every layer. The rest describes the Windows `GyroAim.dll`; for installing, controllers and differences on PengVIn see its own README.

- **No hotkey conflicts:** `F4` and `RB + D-pad down` (`R1 + D-pad down`) are free on all three `GyroAim.dll` layers.
- **Known caveats:** Tilt steering injects via `XInputGetState` (`xinput1_4.dll` / `xinput9_1_0.dll` / `xinput1_3.dll`), so it requires XInput (Xbox / DS4Windows / Steam Input). While the overlay is open, keyboard keys (`WH_KEYBOARD_LL`) and XInput / SDL3 controller buttons are held back from the game; native PlayStation HID buttons may still pass through.

## Features

- **Controllers:**
  - **GameSir Cyclone 2 (XInput + 2.4 GHz dongle):** reads the vendor HID IMU stream (`VID 3537`, `PID 100B`, usage page `0xFFF0`) alongside XUSB. Gyro samples use report `0x12`; the reader sends the documented `0x0F 0xF2` heartbeat approximately once per second to keep the stream enabled. XInput remains the game's controller path, so button/stick input and rumble remain on XUSB.
  - **DualShock 4** (both revisions + Sony wireless adapter / virtual DS4) over USB & Bluetooth via read-only Windows HID
  - **DualSense & DualSense Edge** over USB & Bluetooth via read-only Windows HID
  - **SDL3 motion pads** (Switch Pro, Steam Deck, 8BitDo, etc.) via non-destructive `SDL_GetGamepadSensorData` when `SDL3.dll` is loaded (skips Sony VID `0x054C` so DualShock 4 / DualSense are never double-counted)
- **Camera fusion:**
  - Complementary gyro + accelerometer gravity fusion (**Player Space**, **World Space**, or **Local Pad**)
  - Factory IMU calibration parsing (including DS4 BT/dongle swapped axis order)
  - Automatic rest-bias calibration while inactive (never learns slow pans as bias)
  - Frame-rate and report-rate independent angular integration (hardware 3 MHz PS5 / 187.5 kHz DS4 timestamps)
  - Separate sensitivity while aiming a sniper rifle, and horizontal / vertical inversion
  - Configurable smoothing window, small-movement tightening, speed deadzone, and fast-turn acceleration
- **Context-aware activation (read-only ECS checks, build `1.0.2.1`):**
  - On foot & passenger seats (including wheelchairs): `l2_hold` (default), `weapon`, `l2_or_weapon`, or `always`
  - Driver / pilot seats: `r3_toggle` (default), `l2_hold`, or `off`
  - Automatically pauses during frontend, pause/shop menus, modals, and the radial weapon wheel
- **In-game live settings overlay (`F4` / **RB + D-pad down** / `Shift+F4`):**
  - Press **`F4`** (configurable via `menu_key`) or **RB + D-pad down** on a controller (R1 + D-pad down on PlayStation pads) to open the settings overlay. It is drawn over the game itself — no separate window, taskbar button or focus change, so fullscreen games are not minimised.
  - Keyboard: `↑`/`↓` select, `←`/`→`/`Enter` change, `R` reload, `Esc`/`F4` close. Controller: D-pad select/change, `A` change, `B` close. Mouse click/scroll also work. While it is open these inputs are held back from the game. Every change applies immediately and saves to `GyroAim.ini`.
  - The last row, **Button Remapping**, adds and edits remap rules in the game: see [Remapping](#remapping-gyroremapini).
  - Press **`Shift+F4`** to reload `GyroAim.ini` without restarting.
- **Update notice:** once per session GyroAim asks GitHub for the latest release. If a newer one is out, a notice pops up at the top of the game for a few seconds and the overlay header shows it; press `U` / `Y` in the overlay to open the download page. Turn it off with `check_updates = false`.
- **Advanced DualSense / DS4 features (ported from `joisful/vodka-dualsense`):**
  - **Touchpad-touch gating / ratcheting (`touch_gate`):** Only turn the camera while at least one finger touches the DualSense or DualShock 4 touchpad — lift your thumb to reposition cleanly
  - **Gravity-based gyro steering (`steering`):** Pitch-invariant tilt steering wheel while driving, with configurable sensitivity, deadzone, and lock angle; auto-recenters on vehicle entry and on a quick **two-finger touchpad tap**, and pauses gyro aiming while steering is live (injected via `XInputGetState` in `xinput1_4.dll` / `xinput9_1_0.dll` / `xinput1_3.dll` without patching game memory)

- **Steam Controller & extra-button remapping (experimental, new in v0.3.0):**
  - Maps inputs XInput can't carry (2026 Steam Controller grips and trackpads, plus extra buttons on other non-Sony SDL3 gyro pads) to Xbox buttons, keyboard keys or mouse buttons
  - Different actions on foot, driving, in the weapon or radio wheel, and in menus, with an optional hold-to-shift layer and tap / toggle rules
  - Trackpads as a mouse, stick, WASD or arrow keys, with jitter filtering and haptics
  - Off until you add rules: see [Remapping](#remapping-gyroremapini)

## Installation

1. Copy `GyroAim.dll` into your compatibility layer's `mods\` folder (see [Compatibility](#compatibility) above).
2. Optional: copy `GyroAim.ini.example` to `mods\GyroAim.ini` and customize your settings (on first run, `GyroAim.dll` creates a default `GyroAim.ini` automatically if missing).
3. Launch the game normally and press **`F4`** or **RB + D-pad down** (`R1 + D-pad down`) to open the overlay. Check `mods\GyroAim.log` for connection and hook diagnostics.

> **Note:** If you are running a VODKA build with built-in gyro aiming (`LARP_DS_GYRO=1`), turn one of them off so gyro turns are not applied twice.

## Configuration (`GyroAim.ini`)

Environment variables `LARP_DS_GYRO_*` override values from `GyroAim.ini` when set:

| Key | Env override | Default | Description |
|---|---|---|---|
| `enabled` | `LARP_DS_GYRO` | `true` | Enable or disable gyro aiming |
| `menu_key` | `LARP_DS_GYRO_MENU_KEY` | `F4` | Hotkey to toggle live settings menu (`Shift+<key>` reloads INI; `F1`–`F12`, `Insert`, `Home`, `End`, `PgUp`, `PgDn`, `ScrollLock`, `Pause`, `0x..`, `none`). RB + D-pad down always works on a controller |
| `check_updates` | `LARP_DS_GYRO_UPDATES` | `true` | Check GitHub once per session for a newer GyroAim release |
| `sensitivity_x` | `LARP_DS_GYRO_X` | `100` | Horizontal sensitivity (`1`–`300`%) |
| `sensitivity_y` | `LARP_DS_GYRO_Y` | `100` | Vertical sensitivity (`1`–`300`%) |
| `sniper_sensitivity_x` | `LARP_DS_GYRO_SNIPER_X` | `100` | Horizontal sensitivity while aiming a sniper rifle with L2 / LT (`1`–`300`%). If the line is missing, `sensitivity_x` is used |
| `sniper_sensitivity_y` | `LARP_DS_GYRO_SNIPER_Y` | `100` | The same for vertical. If the line is missing, `sensitivity_y` is used |
| `invert_x` | `LARP_DS_GYRO_INVERT_X` | `false` | Invert horizontal gyro axis (also for sniper rifles) |
| `invert_y` | `LARP_DS_GYRO_INVERT_Y` | `false` | Invert vertical gyro axis (also for sniper rifles) |
| `activation` | `LARP_DS_GYRO_ACTIVATION` | `l2_hold` | On-foot/passenger activation: `l2_hold`, `weapon`, `l2_or_weapon`, `always` |
| `driving` | `LARP_DS_GYRO_DRIVING` | `r3_toggle` | Driver/pilot activation: `r3_toggle`, `l2_hold`, `off` |
| `space` | `LARP_DS_GYRO_SPACE` | `player` | Projection space: `player`, `world`, `local` |
| `smoothing_ms` | `LARP_DS_GYRO_SMOOTHING` | `10` | Smoothing window in ms (`0`–`50`, or `off`/`low`/`medium`/`high`) |
| `tightening_dps` | `LARP_DS_GYRO_TIGHTENING` | `3.0` | Small-movement stabilization threshold in deg/s (`0`–`20`) |
| `deadzone_dps` | `LARP_DS_GYRO_DEADZONE` | `0.5` | Speed deadzone in deg/s (`0`–`5`) |
| `accel` | `LARP_DS_GYRO_ACCEL` | `1.0` | Fast-turn acceleration multiplier (`1.0`–`4.0`) |
| `accel_min_dps` | `LARP_DS_GYRO_ACCEL_MIN` | `5.0` | Speed where acceleration begins (deg/s) |
| `accel_max_dps` | `LARP_DS_GYRO_ACCEL_MAX` | `75.0` | Speed where acceleration peaks (deg/s) |
| `auto_calibrate` | `LARP_DS_GYRO_AUTOCAL` | `true` | Learn rest gyro bias automatically while inactive |
| `touch_gate` | `LARP_DS_GYRO_TOUCH` | `false` | Only aim while a finger touches the DualSense/DS4 touchpad (ratcheting) |
| `steering` | `LARP_DS_GYRO_STEERING` | `false` | Tilt-based gyro steering while driving (via `XInputGetState`; requires XInput / DS4Windows / Steam Input) |
| `steering_sensitivity` | `LARP_DS_GYRO_STEERING_SENS` | `1.0` | Steering sensitivity multiplier (`0.2`–`5.0`) |
| `steering_deadzone_deg` | `LARP_DS_GYRO_STEERING_DEADZONE` | `1.5` | Steering tilt deadzone in degrees (`0.0`–`15.0`) |
| `steering_lock_deg` | `LARP_DS_GYRO_STEERING_LOCK` | `45.0` | Tilt angle in degrees for full steering lock (`10.0`–`90.0`) |

## Remapping (`GyroRemap.ini`)

Experimental. Works with SDL3 gyro pads such as the 2026 Steam Controller while Steam Input is not running. DualShock 4 and DualSense are not supported here by `GyroAim.dll`; on PengVIn they are.

### In the game

Open the overlay (`F4` or RB + D-pad down) and choose **Button Remapping** at the bottom. **Add a rule** waits for you to press the button, grip or trackpad you want to remap: click a trackpad to pick its click, or rest a finger on it to pick its touch. Then choose what it does and where it is active. Changes apply and save to `GyroRemap.ini` right away; your comments stay, and the previous file is kept as `GyroRemap.ini.bak`. Trackpad, mouse and haptic settings are in there too.

The grips are listed as L4, L5, R4 and R5. The first time a Steam Controller connects and there is no `GyroRemap.ini`, one is created with a single rule: the left trackpad does nothing (its click would otherwise open the map). Delete that rule in the menu to get the map back.

### By hand

1. Open `mods\GyroRemap.ini`. If it isn't there, copy `GyroRemap.ini.example` to it, beside `GyroAim.dll`.
2. Press each grip and trackpad in-game, then look in `mods\GyroAim.log` for `SDL input changed` lines. They show the numbers to use (`buttons=16` is `btn16`, `touch=1` is `touch1`).
3. Add rules as `<context>.<source> = <target>`. Edits are picked up within about two seconds.

```ini
# Right trackpad moves the mouse; clicking it is a left click
any.touch1 = MOUSE
any.btn21 = NONE+LMB

# One grip, two jobs
foot.btn16 = X
driving.btn16 = LB

# Aim with a grip (also turns gyro on with l2_hold)
foot.btn17 = LT

# Press once to hold the throttle, again to let go
driving+radio.btn18 = toggle:RT
```

`GyroRemap.ini.example` documents every context, target and setting.

## Building from source

Requires Rust (stable MSVC toolchain on Windows):

```powershell
cargo test
cargo build --release
```

The built DLL is written to `target\release\GyroAim.dll`.

The PengVIn version is built on Linux: see [pengvin/README.md](pengvin/README.md#build-and-test).

## License

GPL-3.0-or-later. Calibration and report layouts reference [libsdl-org/SDL](https://github.com/libsdl-org/SDL) (`SDL_hidapi_ps5.c`, `SDL_hidapi_ps4.c`). Player/World-Space gyro projection formulas reference [GamepadMotionHelpers](https://github.com/JibbSmart/GamepadMotionHelpers) (MIT). Touchpad-touch gating, two-finger tap recentering, and gravity-tilt steering reference [joisful/vodka-dualsense](https://github.com/joisful/vodka-dualsense) (GPL-3.0). Steam Controller and context-aware remapping by [Sandhu-Saabji](https://github.com/Sandhu-Saabji/gVIro-Aim). Extracted from the pure-Rust gyro aiming PR for [skuza-oss/vodka](https://github.com/skuza-oss/vodka).
