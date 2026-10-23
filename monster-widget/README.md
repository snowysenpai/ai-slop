# monster-widget

A KDE Plasma 6 panel widget for the Monster Abra A5 V15.5:

- **Panel:** mode icon (🍃 Office / 🎮 Gaming) and CPU temperature. The temperature turns orange at 80 °C and red at 90 °C.
- **Popup:** CPU and GPU temperature, both fan speeds, and **Ofis / Oyun** buttons.
- **Middle click** on the panel icon toggles the mode without opening the popup.
- **Tooltip:** everything at a glance.

Data comes from the [`monster_abra` driver](../monster-abra-driver)'s hwmon sensors. The driver caches them, so polling every 1-3 s costs nothing. Modes are switched through power-profiles (`net.hadess.PowerProfiles`, provided by tuned-ppd or power-profiles-daemon). That needs no root and keeps KDE's own power profile selector and the fan button in sync.

## Install

```bash
kpackagetool6 -t Plasma/Applet -i package
```

Then right-click the panel → *Add Widgets…* → search for **Monster Abra**.

Update after changes:

```bash
kpackagetool6 -t Plasma/Applet -u package
```

Try it in a window without touching the panel:

```bash
plasmawindowed io.github.snowysenpai.monsterabra
```
