## Fork differences

This fork is based on the original **gVIro-Aim v0.5.0** and includes additional features and fixes.

### Added features and changes

#### GameSir Cyclone 2 support
- Added native gyro support for the GameSir Cyclone 2 while using **XInput mode**.
- Reads gyro data directly from the controller's HID interface.
- Keeps normal XInput input handling, including buttons, sticks and vibration.

#### Expanded sniper weapon detection

Added missing weapon hashes to the sniper detection list.

**Base-game weapon hashes:**
- `0xFE6C6C73` — `weapon_sniper_hunter` *(tested)*
- `0x681AF4EE` — `weapon_sniper_service` *(tested)*
- `0x785B75A9` — `weapon_sniper_country` *(not tested)*
- `0xA1AF081F` — `weapon_sniper_heavy` *(not tested)*

**Additional weapon variants from the Kerosene weapon catalog:**

The following hashes have been added but have not yet been individually tested in-game:

- `0x811509A3` — Island Poacher FF-50
- `0xE96513DC` — Internal Affairs FF-SR
- `0x0369E5C7` — Fincredible Laird 350
- `0x50B817D4` — Hunter's Laird 350
- `0x639CA278` — Kingfishers Laird 350
- `0x9D587F85` — Mister Mangrove Laird 350
- `0xB042CA80` — Twin's Laird 350
- `0x1D0118BB` — Firebreak SM-69
- `0xD1F59B29` — Cruel Huntsman's SM-69
- `0x73196453` — FIB SM-69
- `0xF2ABAE5D` — Killtelligence SM-69
- `0x9BA43839` — Gun Nut SMS-01
- `0xF80BFC1E` — IAA SMS-01

These additional variants are included in the sniper detection list, but their behavior has not been independently verified in-game.

#### Scope on Rifles setting
- Added a **Scope on Rifles** toggle to the F4 configuration menu.
- When enabled, supported rifles that can use high-magnification scopes use the sniper gyro sensitivity settings while aiming.
- When disabled, those weapons use the normal gyro sensitivity.
- Dedicated sniper rifles always use sniper sensitivity, regardless of this setting.

#### Binocular support
- Added `weapon_tool_binoculars` (`0x39E0C0CD`) to the sniper category.
- Binoculars use sniper gyro sensitivity regardless of the Scope on Rifles setting.

#### Empty-hands gyro blocking
- Gyro aiming is disabled when the player has no weapon or tool equipped and holds L2.
- Applies to the **Hold L2** and **L2 or Weapon** activation modes.
- Always On and vehicle gyro behavior remain unchanged.

### Notes
- These changes are specific to this fork and are not necessarily part of the original upstream project.
- The fork retains the original project's features and configuration options.
- Weapon detection is based on weapon hashes, not on the currently equipped optic or scope attachment.

## Controller compatibility
This fork is designed to work with the same controllers supported by the original gVIro-Aim project.

- **Existing supported controllers:** Compatibility from the original project is retained.
- **GameSir Cyclone 2:** Includes additional native gyro support in XInput mode, while preserving normal XInput controls and rumble.
- **Other XInput controllers with built-in gyro:** May work if their gyro data can be accessed through a supported HID protocol, but compatibility is not guaranteed.

**A GameSir Cyclone 2 is not required to use this fork.**

See [Fork differences](#fork-differences) for a full list of changes.
