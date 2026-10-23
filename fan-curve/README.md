# fan-curve

Fan presets for the Monster Abra A5 V15.5, modelled on the Windows Monster Control Center:

| Mode | Preset | Behaviour |
|---|---|---|
| Office (`low-power`) | **otomatik** | EC decides (default) |
| | **sessiz** | slowest allowed speed (~40 %) until 70 °C, then the EC takes over |
| | **dengeli** | linear from ~40 % at 45 °C to 100 % at 85 °C |
| | **yuksek** | ~70 % up to 70 °C, 100 % at 80 °C, then the EC |
| Gaming (`performance`) | **otomatik** | EC decides (default) |
| | **max** | fans at full speed |

Pick presets from the [panel widget](../monster-widget), or write them directly:

```bash
echo sessiz > /var/lib/monster-fancurve/office
echo max > /var/lib/monster-fancurve/gaming
```

The files are writable by the `wheel` group, so no root is needed for that.

## Safety

Running fans slowly on a laptop that already hits 95 °C under load needs some care:

- **Curves hand control back to the EC** at their end temperature, and at 85 °C at the latest. They only take over again once the CPU has cooled 5 °C below that, so the fans don't flap at the edge.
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
