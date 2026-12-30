# GameSir Cyclone 2 XInput gyro support (v0.5.0 port)

This source tree is based on the upstream gVIro-Aim v0.5.0 source archive. It adds the GameSir Cyclone 2 vendor-HID gyro reader while retaining the v0.5.0 code and configuration, including the F4 overlay's separate horizontal and vertical sniper sensitivities.

## Device and protocol

- Connection tested by the original contributor: GameSir Cyclone 2 2.4 GHz dongle in XInput mode.
- VID/PID: `3537:100B`.
- Vendor usage page: `0xFFF0`.
- Vendor input report: `0x12`.
- Stream activation heartbeat: output report `0x0F 0xF2`, sent approximately every 900 ms.
- The vendor HID stream is read separately; XUSB remains the game's controller input and rumble path.

## Changes

- `src/gyro.rs`
  - Adds `Sony::GameSirCyclone2` as an internal sensor kind. It is intentionally not added to `Sony::of`, so the Linux/PengVIn Sony-device discovery path is not changed.
  - Adds the factory IMU scaling for ±2000 deg/s gyro and ±4 g accelerometer data.
  - Parses the Cyclone 2 report `0x12` and its timestamp.
  - Adds a parser/tracker unit test.
- `src/hid.rs`
  - Scans vendor HID paths containing VID `3537`, verifies PID `100B` and usage page `0xFFF0`.
  - Opens a separate writable handle for the heartbeat while keeping the overlapped input handle for report reads.
  - Sends the heartbeat while waiting for input reports.
  - Reads gyro/activation data without publishing duplicate controller buttons; XInput remains the game input path.
- `README.md`
  - Documents the supported Cyclone 2 XInput + 2.4 GHz path.

## Preserved v0.5.0 functionality

The upstream v0.5.0 files were used as the base. Its sniper sensitivity implementation and F4 overlay were retained; this port does not replace or roll back those changes.

## Validation status

This is a source-code port. It has not been compiled or hardware-tested in this environment. Run on Windows:

```powershell
cargo test
cargo build --release
```

The Windows x64 DLL should be produced under `target\\release\\GyroAim.dll` if the build succeeds. Keep a backup of the existing DLL before replacing it.

The controller-specific code is based on the reverse-engineering notes at:
https://github.com/NaokoAF/InFract/blob/main/InFract/Drivers/GameSir/Cyclone2Notes.md
