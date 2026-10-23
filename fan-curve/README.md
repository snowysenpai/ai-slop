# fan-curve

Fan presets for the Monster Abra A5 V15.5, modelled on the Windows Monster Control Center:

| Mode | Preset | Behaviour |
|---|---|---|
| Office (`low-power`) | **otomatik** | EC decides (default) |
| | **sessiz** / **dengeli** / **yuksek** | multi-point curves: fixed fan speeds at fixed temperatures, linear in between |
| Gaming (`performance`) | **otomatik** | EC decides (default) |
| | **max** | fans at full speed |

Default curves (fan % at each temperature):

| Preset | 45 °C | 60 °C | 70 °C | 75 °C | 80 °C | 85 °C |
|---|---|---|---|---|---|---|
| sessiz | 40 | 40 | 45 | 60 | 80 | 100 |
| dengeli | 40 | 60 | 70 | 80 | 90 | 100 |
| yuksek | 70 | 70 | 70 | 85 | 100 | 100 |

Past a curve's last point (85 °C at the latest) the EC takes over again.

### Custom curves

Copy [`monster-fancurve.example.json`](monster-fancurve.example.json) to `/etc/monster-fancurve.json` and edit the `[temperature, percent]` points. You can override only some presets. The service reloads the file on change, no restart needed. Speeds below 40 % are raised to 40 % (the driver's tested minimum). An invalid file is logged and ignored.

Pick presets from the [panel widget](../monster-widget), or write them directly:

```bash
echo sessiz > /var/lib/monster-fancurve/office
echo max > /var/lib/monster-fancurve/gaming
```

The files are writable by the `wheel` group, so no root is needed for that.

## Safety

Running fans slowly on a laptop that already hits 95 °C under load needs some care:

- **Curves hand control back to the EC** after their last point, and at 85 °C at the latest. They only take over again once the CPU has cooled 5 °C below that, so the fans don't flap at the edge.
- **Stopping or crashing** the service returns the fans to automatic (the script does it on exit, and the unit's `ExecStopPost` does it even after a crash).
- **The driver has its own failsafe:** in manual mode it returns the fans to the EC at 88 °C, even if this service hangs.
- Manual speed never goes below the driver's tested minimum (raw `80`, ~40 %). Raw `0xff` stops the fans on this EC, so the driver refuses anything outside `80`-`200`.
- Fan level changes are rate-limited (at least 10 raw steps and 10 s apart), because each change costs about 20 slow EC writes.

Temperature comes from `coretemp` (CPU package), smoothed. Requires the [`monster_abra` driver](../monster-abra-driver) with the failsafe (this repo's version).

## Install

```bash
sudo install -m755 monster_fancurve.py /usr/local/bin/monster_fancurve.py
sudo install -m644 monster-fancurve.service /etc/systemd/system/monster-fancurve.service
sudo systemctl daemon-reload && sudo systemctl enable --now monster-fancurve
```

Watch what it does:

```bash
journalctl -u monster-fancurve -f
```
