# monster-widget

A KDE Plasma 6 panel widget for the Monster Abra A5 V15.5:

- **Panel:** mode icon (🍃 Office / 🎮 Gaming) and CPU temperature. The temperature turns orange at 80 °C and red at 90 °C.
- **Popup:** CPU and GPU temperature, both fan speeds, **Ofis / Oyun** buttons, and the [fan presets](../fan-curve) for the current mode (shown when the fan-curve service is installed).
- **Middle click** on the panel icon toggles the mode without opening the popup.
- **Tooltip:** everything at a glance.

Data comes from the [`monster_abra` driver](../monster-abra-driver)'s hwmon sensors. Every sensor read is a slow EC round trip (~60 ms, a fan speed takes two) and each one raises EC interrupts, so the widget only reads what it shows: **in the panel just the CPU temperature, every 5 s**. The GPU temperature and the fan speeds are read only **while the popup is open (every 2 s)**, and the tooltip shows the CPU temperature only. (An earlier version read all four sensors every 3 s and was the biggest source of EC interrupts on the machine, about 90 per second.) Modes are switched through power-profiles (`net.hadess.PowerProfiles`, provided by tuned-ppd or power-profiles-daemon). That needs no root and keeps KDE's own power profile selector and the fan button in sync.

## Install

```bash
kpackagetool6 -t Plasma/Applet -i package
```

Then right-click the panel → *Add Widgets…* → drag **Monster Abra** onto the panel. If you drop it on the desktop it becomes a big desktop widget instead.

Or add it from the command line (panel IDs are in `~/.config/plasma-org.kde.plasma.desktop-appletsrc`; this picks the first panel):

```bash
gdbus call --session --dest org.kde.plasmashell --object-path /PlasmaShell \
  --method org.kde.PlasmaShell.evaluateScript \
  "panels()[0].addWidget('io.github.snowysenpai.monsterabra')"
```

Update after changes:

```bash
kpackagetool6 -t Plasma/Applet -u package
systemctl --user restart plasma-plasmashell
```

The restart matters: Plasma keeps the old QML of an already loaded widget in memory, so without it the panel keeps running the previous version (the files on disk are updated, the widget is not). It only reloads the panel, open windows stay.

Try it in a window without touching the panel:

```bash
plasmawindowed io.github.snowysenpai.monsterabra
```
