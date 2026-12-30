# gVIro-Aim v0.5.0 – Cyclone 2 Fork

This is a personal fork of [gVIro-Aim](https://github.com/SixEyedVixen/gVIro-Aim), adding native gyroscope support for the **GameSir Cyclone 2 in XInput mode**, along with additional gyro and weapon-detection improvements.

## Controller compatibility

- Existing supported controllers retain their original compatibility.
- **GameSir Cyclone 2:** adds native gyro support in 2.4 GHz XInput mode, while preserving XInput functionality for buttons, sticks, and rumble.
- Other XInput controllers may work if their gyro data can be accessed through a compatible HID protocol, but this is not guaranteed.
- The GameSir Cyclone 2 is not required to use this fork.

## Fork differences

### GameSir Cyclone 2 support
- Native gyro support in XInput mode.
- Reads gyro data separately through HID.
- Preserves XInput controls and rumble functionality.

### Expanded sniper detection
- Added additional sniper weapon hashes.
- Added binocular detection (`weapon_tool_binoculars`, hash `0x39E0C0CD`), treated as a sniper weapon.
- Some additional weapon variants were identified through the Kerosene weapon catalog and have not all been individually tested in-game.

### Scope on Rifles (F4 setting)
Adds a new **Scope on Rifles** toggle in the F4 settings.

Certain rifles can use either a high-magnification scope or a red dot sight. Since the game does not automatically identify the equipped optic, this setting lets the user choose the gyro sensitivity behavior:

- **Off:** supported rifles use normal gyro sensitivity.
- **On:** supported rifles use sniper gyro sensitivity while aiming.
- Dedicated sniper rifles always use sniper gyro sensitivity, regardless of this setting.

### Empty-hands gyro blocking
- Prevents gyro activation when no weapon or tool is equipped.
- Applies to **Hold L2** and **L2 or Weapon** activation modes.
- Does not change **Always On** behavior or vehicle gyro behavior.

## Additional rifle candidates

The following rifles were identified as possible candidates for the **Scope on Rifles** setting through the Kerosene catalog. Their behavior has not necessarily been confirmed in-game:

- Hawk & Little Mediator
- Hawk & Little Morgan
- Hillinger M306
- Hillinger M306 TMR
- Wortham W-14
- Wortham W-22

## Sniper weapon hashes

**Tested in-game:**
- `0xFE6C6C73` — `weapon_sniper_hunter`
- `0x681AF4EE` — `weapon_sniper_service`

**Not tested in-game:**
- `0x785B75A9` — `weapon_sniper_country`
- `0xA1AF081F` — `weapon_sniper_heavy`

**Additional variants identified through the Kerosene catalog (not individually tested):**

| Hash | Weapon |
|---|---|
| `0x811509A3` | Island Poacher FF-50 |
| `0xE96513DC` | Internal Affairs FF-SR |
| `0x0369E5C7` | Fincredible Laird 350 |
| `0x50B817D4` | Hunter's Laird 350 |
| `0x639CA278` | Kingfishers Laird 350 |
| `0x9D587F85` | Mister Mangrove Laird 350 |
| `0xB042CA80` | Twin's Laird 350 |
| `0x1D0118BB` | Firebreak SM-69 |
| `0xD1F59B29` | Cruel Huntsman's SM-69 |
| `0x73196453` | FIB SM-69 |
| `0xF2ABAE5D` | Killtelligence SM-69 |
| `0x9BA43839` | Gun Nut SMS-01 |
| `0xF80BFC1E` | IAA SMS-01 |

## Notes

- This fork is maintained independently from the original project.
- Weapon hash identification and compatibility may require further in-game testing.
- The original project and its author retain credit for the original gVIro-Aim implementation.

## Credits

Original project: [SixEyedVixen/gVIro-Aim](https://github.com/SixEyedVixen/gVIro-Aim)

Fork and additional changes: [jucaTHOR/gVIro-Aim-Cyclone2](https://github.com/jucaTHOR/gVIro-Aim-Cyclone2)
