# Monster Control Center

A GTK4 control center for the Monster Abra A5 V15.5, in the spirit of the Windows Control Center. **Unofficial: not made by, affiliated with or endorsed by Monster Notebook.**

| Page | What it does |
|---|---|
| **Dashboard** | Live CPU/GPU temperature, utilisation and clocks, both fan speeds, current mode |
| **Performance** | **Office** / **Gaming** (the fan button's two modes) through power-profiles, so KDE and tuned stay in sync. Enthusiast and overboost firmware profiles under *Advanced*. Shows turbo and tuned state live |
| **Cooling** | Fan presets per mode (Office: automatic/quiet/balanced/high, Gaming: automatic/max) and a **curve editor**: drag the points, see the live CPU temperature on the curve |
| **Keyboard** | RGB colour, brightness, firmware effects (static, rainbow, breathing), a smooth colour cycle, **Thermal** (colour follows CPU temperature), and the **Windows key lock** |

## How it fits together

A small root daemon (`com.snowy.MonsterControlCenter` on the system bus) does everything that needs root. Every piece of hardware has exactly one owner, so nothing fights:

- **Keyboard LED:** the daemon (including the Thermal effect, which replaces [`thermal-keyboard`](../thermal-keyboard))
- **Fans:** the [`fan-curve`](../fan-curve) service. The app only edits its presets and `/etc/monster-fancurve.json`
- **Mode:** power-profiles / tuned-ppd. The app never reads `/sys/firmware/acpi/platform_profile` (see [MONSTER.md](../MONSTER.md#things-we-learned-about-this-laptop) for why)

The daemon starts at boot and restores the saved keyboard brightness, colour and effect. KDE turns the keyboard off when the lid closes or the laptop sleeps but doesn't always turn it back on, so the daemon restores the saved brightness after waking up or opening the lid if it was left at 0. A freshly loaded driver starts the keyboard at brightness 0, so the driver's `install.sh` restarts the daemon after reloading the module. Only members of the `wheel` group may talk to the daemon.

Requires the [`monster_abra` driver](../monster-abra-driver), the [`fan-curve`](../fan-curve) service, `python3-gobject`, GTK 4 and `python3-dbus-next`.

## Install

```bash
sudo ./install.sh
```

Everything goes under `/usr/local` (plus the systemd unit and D-Bus files). Start it from the app menu, or run `monster-control-center`.

The repo ships its own fan icon. If you have the Monster logo yourself, you can use it for the titlebar and the menu icon:

```bash
sudo ./install.sh --logo /path/to/monster-logo.png
```
