# monster_abra kernel driver

A WMI driver for the **Monster Abra A5 V15.5** (Tongfang GK5MP5V / Uniwill EC). It only binds when the DMI vendor is `MONSTER` and the product name is `ABRA A5 V15.5`.

## Features

| Interface | What it gives you |
|---|---|
| hwmon `monster_abra` | CPU and GPU temperature, main and secondary fan RPM. Values are cached (see `sensor_cache_ms`) |
| LED `monster:rgb:kbd_backlight` | Multicolor RGB keyboard backlight (`multi_intensity` + `brightness`, max 200), with `brightness_hw_changed` when the Fn keys change the level |
| `platform_profile` | `low-power` = Office mode, `performance` = Gaming mode. Works with power-profiles-daemon / tuned-ppd, so the KDE battery applet can switch it. Fan-button changes are picked up within about 2 s |
| WMI events | Listens on `ABBC0F72-...` for hotkey OSD events (keyboard backlight levels) |
| `control/` sysfs group | Fan and EC controls, listed below |

### `control/` attributes

Path: `/sys/bus/wmi/devices/ABBC0F6F-8EA1-11D1-00A0-C90629100000-*/control/`

| File | Values |
|---|---|
| `fan_mode` | `auto`, `manual`, `max` |
| `fan1_level`, `fan2_level` | `80`-`200`, used in `manual` mode |
| `odm_profile` | `power_save` (Office, `0xA0`), `gaming` (Gaming, `0x20`), `enthusiast` (`0x00`), `overboost` (`0x10`) |
| `kbd_effect` | `static`, `breathing1`-`breathing4`, `rainbow` |
| `super_key_lock` | `1` = Windows/Super key disabled, `0` = enabled. Only shown if the EC supports it |

The driver always returns fan control to the EC (automatic) when it unloads.

### Module parameter

`sensor_cache_ms` (default `1000`, `0` = no cache): how long a hwmon value is reused before the EC is read again. Every EC read is a ~60 ms WMI/AML round trip, so caching matters. It can be changed at runtime:

```bash
echo 2000 | sudo tee /sys/module/monster_abra/parameters/sensor_cache_ms
```

### EC register dump (debugfs)

`/sys/kernel/debug/monster_abra/ec_regs` prints 20 known Uniwill EC registers (project ID, support flags, mode, PL settings, keyboard, charging) as hex and bits. It is read-only, so it also works with Secure Boot lockdown enabled (writable debugfs files are blocked there).

```bash
sudo ./ec-peek.sh
```

On this laptop it reports `PROJECT_ID = 0x0F` (`PROJECT_ID_CML_GAMING` in the mainline driver).

### No battery charge control

The EC has no charge limit (`0x07B9` reads `0`), and it ignores writes to the charging profile bits (`0x07A6` bits 5:4). The value reads back unchanged even though `0x078E` bit 3 is set. So there is no `charge_control_end_threshold` or charge profile on this model, and other Uniwill tools (e.g. TUXEDO's) cannot add one either.

## Install

You need kernel headers (`kernel-devel` on Fedora; `kernel-devel-matched` keeps them in sync with kernel updates), `make` and `xz`.

```bash
sudo ./install.sh
```

This:

1. copies the sources to `/usr/src/monster-abra/`
2. installs the [`kernel-install`](https://www.freedesktop.org/software/systemd/man/latest/kernel-install.html) plugin `/etc/kernel/install.d/90-monster-abra.install`
3. builds the module for the running kernel, strips it, signs it with the Fedora akmods key when available (or `SIGN_KEY=` / `SIGN_CERT=`), compresses it the way the kernel expects (xz, CRC32) and installs it to `/lib/modules/$(uname -r)/extra/monster-abra/`
4. reloads the driver, and restarts UPower and tuned-ppd so they see the new devices

**Kernel updates:** the plugin runs for every newly installed kernel and repeats step 3 for it, so the driver keeps working after `dnf upgrade`. A failed build only prints a warning and never blocks the kernel update. When a kernel is removed, its copy of the module is removed too.

The first module `install.sh` replaces is kept as `monster_abra.ko.xz.bak`.
