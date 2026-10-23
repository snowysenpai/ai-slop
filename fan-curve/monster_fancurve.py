#!/usr/bin/env python3
"""Fan presets for the Monster Abra, like the Windows Control Center.

Office mode (odm_profile power_save, platform_profile low-power):
    otomatik  EC decides (default)
    sessiz / dengeli / yuksek
              multi-point curves (temperature -> fan %), linear in between,
              like the Windows Control Center. Defaults below; override them
              in /etc/monster-fancurve.json.
Gaming mode (any other odm_profile, platform_profile performance):
    otomatik  EC decides (default)
    max       fans at full speed

Presets live in /var/lib/monster-fancurve/{office,gaming}, writable by the
wheel group so the panel widget can change them without root.

Safety: whenever a curve ends (or at 85 °C at the latest) control goes back
to the EC; on exit the fans are returned to automatic (the systemd unit does
this too, even after a crash); and the driver itself returns them to the EC at
88 °C if this service ever hangs in manual mode.
"""

import glob
import grp
import json
import os
import signal
import sys
import time

STATE_DIR = "/var/lib/monster-fancurve"
CONTROL_GLOB = "/sys/bus/wmi/devices/ABBC0F6F-*/control"
# The mode is read from the driver's own attribute, NOT from
# /sys/firmware/acpi/platform_profile: tuned-ppd ignores fan-button changes
# that arrive while anyone has that file open, so polling it causes desyncs.
ODM_PROFILE = "odm_profile"

LEVEL_MIN, LEVEL_MAX = 80, 200   # driver's safe manual range (200 ~ 100 %)
HARD_LIMIT = 85.0                # never run manual curves above this
HYSTERESIS = 5.0                 # °C below a curve's end before taking over again
MIN_LEVEL_STEP = 10              # ignore smaller changes...
MIN_CHANGE_INTERVAL = 10.0       # ...and change at most this often (EC writes are slow)
INTERVAL = 2.0

OFFICE_PRESETS = ("otomatik", "sessiz", "dengeli", "yuksek")
GAMING_PRESETS = ("otomatik", "max")


CONFIG = "/etc/monster-fancurve.json"

# [temperature °C, fan %] points; linear in between. Below the first point the
# first speed is used; past the last point (and at HARD_LIMIT at the latest)
# the EC takes over. The driver's minimum is 40 %.
DEFAULT_CURVES = {
    "sessiz":  [[45, 40], [60, 40], [70, 45], [75, 60], [80, 80], [85, 100]],
    "dengeli": [[45, 40], [60, 60], [70, 70], [75, 80], [80, 90], [85, 100]],
    "yuksek":  [[45, 70], [70, 70], [75, 85], [80, 100], [85, 100]],
}


def percent_to_level(percent):
    return max(LEVEL_MIN, min(LEVEL_MAX, round(percent * LEVEL_MAX / 100)))


def curve_level(points, temp):
    if temp <= points[0][0]:
        return percent_to_level(points[0][1])
    for (t0, p0), (t1, p1) in zip(points, points[1:]):
        if temp <= t1:
            return percent_to_level(p0 + (p1 - p0) * (temp - t0) / (t1 - t0))
    return percent_to_level(points[-1][1])


def load_curves():
    """Defaults, overridden per preset by /etc/monster-fancurve.json if valid."""
    curves = {name: sorted(points) for name, points in DEFAULT_CURVES.items()}
    try:
        with open(CONFIG) as f:
            user = json.load(f)
    except FileNotFoundError:
        return curves
    except (OSError, ValueError) as e:
        log(f"{CONFIG} ignored: {e}")
        return curves
    for name, points in user.items():
        if name not in curves:
            log(f"{CONFIG}: unknown preset {name!r} ignored")
            continue
        try:
            points = sorted([float(t), float(p)] for t, p in points)
            if len(points) < 2 or len({t for t, _ in points}) != len(points):
                raise ValueError("need 2+ points with distinct temperatures")
        except (TypeError, ValueError) as e:
            log(f"{CONFIG}: preset {name!r} ignored: {e}")
            continue
        curves[name] = points
    return curves


def read(path, default=""):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


def write(path, value):
    with open(path, "w") as f:
        f.write(str(value))


def control_dir():
    dirs = glob.glob(CONTROL_GLOB)
    return dirs[0] if dirs else None


def cpu_temp():
    for h in glob.glob("/sys/class/hwmon/hwmon*"):
        if read(os.path.join(h, "name")) == "coretemp":
            value = read(os.path.join(h, "temp1_input"))  # Package id 0
            if value:
                return int(value) / 1000
    return None


def setup_state():
    os.makedirs(STATE_DIR, exist_ok=True)
    try:
        wheel = grp.getgrnam("wheel").gr_gid
    except KeyError:
        wheel = 0
    os.chown(STATE_DIR, 0, wheel)
    os.chmod(STATE_DIR, 0o775)
    for name in ("office", "gaming"):
        path = os.path.join(STATE_DIR, name)
        if not os.path.exists(path):
            write(path, "otomatik\n")
        os.chown(path, 0, wheel)
        os.chmod(path, 0o664)


def preset(name, allowed):
    value = read(os.path.join(STATE_DIR, name), "otomatik")
    return value if value in allowed else "otomatik"


class FanControl:
    def __init__(self):
        self.curves = load_curves()
        self.config_mtime = self._config_mtime()
        self.manual_since = None   # curve currently in charge?
        self.level = None
        self.last_change = 0.0

    def set_mode(self, ctrl, mode):
        if read(os.path.join(ctrl, "fan_mode")) != mode:
            write(os.path.join(ctrl, "fan_mode"), mode)
            log(f"fan_mode -> {mode}")
        if mode != "manual":
            self.manual_since = None
            self.level = None

    def set_level(self, ctrl, level):
        now = time.monotonic()
        in_manual = read(os.path.join(ctrl, "fan_mode")) == "manual"
        if in_manual and self.level is not None:
            if abs(level - self.level) < MIN_LEVEL_STEP:
                return
            if now - self.last_change < MIN_CHANGE_INTERVAL:
                return
        # Levels first, then switch mode: the driver applies them once.
        write(os.path.join(ctrl, "fan1_level"), level)
        write(os.path.join(ctrl, "fan2_level"), level)
        if not in_manual:
            write(os.path.join(ctrl, "fan_mode"), "manual")
        if level != self.level:
            log(f"fan level -> {level} ({round(level / 2)} %)")
        self.level = level
        self.last_change = now
        self.manual_since = self.manual_since or now

    @staticmethod
    def _config_mtime():
        try:
            return os.stat(CONFIG).st_mtime
        except OSError:
            return None

    def tick(self, temp):
        # Pick up edits to the config file without a restart
        mtime = self._config_mtime()
        if mtime != self.config_mtime:
            self.config_mtime = mtime
            self.curves = load_curves()
            self.level = None  # re-apply with the new curve
            log("curves reloaded")

        ctrl = control_dir()
        if not ctrl or temp is None:
            return

        if read(os.path.join(ctrl, ODM_PROFILE)) != "power_save":
            mode = "max" if preset("gaming", GAMING_PRESETS) == "max" else "auto"
            self.set_mode(ctrl, mode)
            return

        name = preset("office", OFFICE_PRESETS)
        if name not in self.curves:
            self.set_mode(ctrl, "auto")
            return

        points = self.curves[name]
        end = min(points[-1][0], HARD_LIMIT)
        # Past the end of the curve the EC takes over; only take control back
        # once the CPU has cooled a bit, so the fans don't flap at the edge.
        resume_below = end if self.manual_since else end - HYSTERESIS
        if temp >= end or temp >= resume_below:
            self.set_mode(ctrl, "auto")
            return

        self.set_level(ctrl, curve_level(points, temp))


def log(msg):
    print(msg, flush=True)


def main():
    if os.geteuid() != 0:
        sys.exit("run as root (writes fan controls)")
    setup_state()
    fans = FanControl()

    def stop(*_):
        ctrl = control_dir()
        if ctrl:
            try:
                write(os.path.join(ctrl, "fan_mode"), "auto")
            except OSError:
                pass
        sys.exit(0)

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)

    smooth = None
    while True:
        temp = cpu_temp()
        if temp is not None:
            smooth = temp if smooth is None else smooth * 0.7 + temp * 0.3
        try:
            fans.tick(smooth)
        except OSError as e:
            log(f"error: {e}")  # driver reloading etc.; try again next tick
        time.sleep(INTERVAL)


if __name__ == "__main__":
    main()
