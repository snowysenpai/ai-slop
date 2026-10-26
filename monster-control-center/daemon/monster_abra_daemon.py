#!/usr/bin/env python3

import asyncio
import glob
import json
import os
import select
import threading
import signal

from dbus_next import Message
from dbus_next.aio import MessageBus
from dbus_next.constants import BusType, MessageType
from dbus_next.errors import DBusError
from dbus_next.service import ServiceInterface, method


BUS_NAME = "com.snowy.MonsterControlCenter"
OBJECT_PATH = "/com/snowy/MonsterControlCenter"
INTERFACE = "com.snowy.MonsterControlCenter"

CONTROL = (
    "/sys/bus/wmi/devices/"
    "ABBC0F6F-8EA1-11D1-00A0-C90629100000-10/control"
)

LED = "/sys/class/leds/monster:rgb:kbd_backlight"

STATE_DIR = "/var/lib/monster-control-center"
STATE_FILE = os.path.join(STATE_DIR, "state.json")

HARDWARE_EFFECTS = {
    "static",
    "rainbow",
    "breathing1",
    "breathing2",
    "breathing3",
    "breathing4",
}

# Userspace effects run as a task in this daemon (the keyboard has one owner)
ALL_EFFECTS = HARDWARE_EFFECTS | {"manual_cycle", "thermal"}

# "thermal" effect: keyboard color follows the CPU package temperature.
# (temperature °C, 0..255 RGB); linear in between, blinking red from BLINK_AT.
THERMAL_STOPS = (
    (45, (0, 60, 255)),
    (60, (0, 200, 255)),
    (70, (0, 255, 60)),
    (80, (255, 220, 0)),
    (88, (255, 90, 0)),
    (93, (255, 0, 0)),
)
THERMAL_BLINK_AT = 96
# Every LED write costs several slow EC calls; rewriting on every tick caused
# an EC interrupt storm. Only write when the smoothed temperature moved this much.
THERMAL_MIN_DELTA = 2.0

# Fans are owned by the fan-curve service; this daemon only edits its
# presets and curves (see ../fan-curve).
FANCURVE_STATE_DIR = "/var/lib/monster-fancurve"
FANCURVE_CONFIG = "/etc/monster-fancurve.json"
OFFICE_FAN_PRESETS = ("otomatik", "sessiz", "dengeli", "yuksek")
GAMING_FAN_PRESETS = ("otomatik", "max")
# Keep in sync with DEFAULT_CURVES in fan-curve/monster_fancurve.py
DEFAULT_FAN_CURVES = {
    "sessiz":  [[45, 40], [60, 40], [70, 45], [75, 60], [80, 80], [85, 100]],
    "dengeli": [[45, 40], [60, 60], [70, 70], [75, 80], [80, 90], [85, 100]],
    "yuksek":  [[45, 70], [70, 70], [75, 85], [80, 100], [85, 100]],
}

ODM_PROFILES = ("power_save", "gaming", "enthusiast", "overboost")

# OEM Project 15 default manual anchors, in the EC's stored 0..50 range.
MANUAL_PALETTE = (
    (50, 0, 0),
    (40, 10, 0),
    (50, 40, 0),
    (0, 50, 0),
    (0, 0, 50),
    (50, 0, 50),
)

# Our userspace approximation of the OEM manual effect.  The OEM's 10 means
# a 10-second timer; the exact interpolation routine was intentionally not
# cloned because the remaining Wine/Mono probing was not worth the risk.
MANUAL_INTERVAL_SECONDS = 10.0
MANUAL_TRANSITION_STEPS = 5
MANUAL_TRANSITION_STEP_SECONDS = 0.30


def read_text(path, default=""):
    try:
        with open(path, "r") as f:
            return f.read().strip()
    except Exception:
        return default


def write_text(path, value):
    if not os.path.exists(path):
        raise DBusError(
            f"{INTERFACE}.HardwareUnavailable",
            f"Sysfs path not available: {path}",
        )

    try:
        with open(path, "w") as f:
            f.write(str(value))
            f.write("\n")
    except OSError as exc:
        raise DBusError(
            f"{INTERFACE}.WriteFailed",
            f"{path}: {exc}",
        )


def clamp(value, low, high):
    return max(low, min(high, value))


def invalid(message):
    return DBusError(f"{INTERFACE}.InvalidArgument", message)


def cpu_package_temp():
    for hwmon in glob.glob("/sys/class/hwmon/hwmon*"):
        if read_text(f"{hwmon}/name") == "coretemp":
            value = read_text(f"{hwmon}/temp1_input")
            if value:
                return int(value) / 1000
    return None


def thermal_color(temp):
    if temp <= THERMAL_STOPS[0][0]:
        return THERMAL_STOPS[0][1]
    for (t0, c0), (t1, c1) in zip(THERMAL_STOPS, THERMAL_STOPS[1:]):
        if temp <= t1:
            k = (temp - t0) / (t1 - t0)
            return tuple(round(a + (b - a) * k) for a, b in zip(c0, c1))
    return THERMAL_STOPS[-1][1]


def validate_fan_curves(curves):
    """Return a cleaned {preset: [[temp, percent], ...]} or raise."""
    if not isinstance(curves, dict):
        raise invalid("curves must be an object")
    cleaned = {}
    for name, points in curves.items():
        if name not in DEFAULT_FAN_CURVES:
            raise invalid(f"unknown preset: {name}")
        try:
            points = sorted([float(t), float(p)] for t, p in points)
        except (TypeError, ValueError):
            raise invalid(f"{name}: points must be [temperature, percent] pairs")
        temps = [t for t, _ in points]
        if len(points) < 2 or len(set(temps)) != len(temps):
            raise invalid(f"{name}: need 2+ points with distinct temperatures")
        if not all(30 <= t <= 95 and 0 <= p <= 100 for t, p in points):
            raise invalid(f"{name}: temperatures 30..95 °C, speeds 0..100 %")
        cleaned[name] = points
    return cleaned


class MonsterControl(ServiceInterface):

    def __init__(self):
        super().__init__(INTERFACE)

        self.loop = asyncio.get_running_loop()
        self.effect_task = None
        self.has_persisted_state = False
        self.save_handle = None

        self.state = self._detect_state()
        self._load_state()

        # Important: if state.json does not exist, do not modify keyboard
        # lighting on startup.  The current firmware/EC state remains intact.
        if self.has_persisted_state:
            try:
                self._restore_keyboard_state()
            except Exception as exc:
                print(
                    f"WARNING: keyboard state restore failed: {exc}",
                    flush=True,
                )

    # ------------------------------------------------------------------
    # State / keyboard helpers
    # ------------------------------------------------------------------

    def _detect_state(self):
        try:
            brightness = int(read_text(f"{LED}/brightness", "200"))
        except ValueError:
            brightness = 200

        try:
            raw = read_text(f"{LED}/multi_intensity", "0 200 200").split()
            intensity = [int(x) for x in raw[:3]]
            while len(intensity) < 3:
                intensity.append(0)
        except (ValueError, TypeError):
            intensity = [0, 200, 200]

        color = [
            clamp(round(channel * 255 / 200), 0, 255)
            for channel in intensity
        ]

        effect = read_text(f"{CONTROL}/kbd_effect", "static")
        if effect not in HARDWARE_EFFECTS:
            effect = "static"

        return {
            "keyboard": {
                "brightness": clamp(brightness, 0, 200),
                "color": color,
                "effect": effect,
            }
        }

    def _load_state(self):
        try:
            with open(STATE_FILE, "r") as f:
                loaded = json.load(f)

            keyboard = loaded.get("keyboard", {})

            brightness = int(
                keyboard.get(
                    "brightness",
                    self.state["keyboard"]["brightness"],
                )
            )

            color = keyboard.get(
                "color",
                self.state["keyboard"]["color"],
            )

            effect = keyboard.get(
                "effect",
                self.state["keyboard"]["effect"],
            )

            if not isinstance(color, list) or len(color) != 3:
                raise ValueError("keyboard.color must contain 3 channels")

            color = [clamp(int(v), 0, 255) for v in color]

            if effect not in ALL_EFFECTS:
                raise ValueError(f"unsupported keyboard effect: {effect}")

            self.state = {
                "keyboard": {
                    "brightness": clamp(brightness, 0, 200),
                    "color": color,
                    "effect": effect,
                }
            }

            self.has_persisted_state = True

        except FileNotFoundError:
            self.has_persisted_state = False
        except Exception as exc:
            self.has_persisted_state = False
            print(
                f"WARNING: ignoring invalid state file: {exc}",
                flush=True,
            )

    def _save_state(self):
        try:
            os.makedirs(STATE_DIR, mode=0o755, exist_ok=True)

            tmp = f"{STATE_FILE}.tmp"
            with open(tmp, "w") as f:
                json.dump(self.state, f, indent=2)
                f.write("\n")

            os.replace(tmp, STATE_FILE)
            self.has_persisted_state = True

        except OSError as exc:
            raise DBusError(
                f"{INTERFACE}.StateWriteFailed",
                f"Could not save {STATE_FILE}: {exc}",
            )

    def _write_keyboard_color(self, red, green, blue):
        red = clamp(int(red), 0, 255)
        green = clamp(int(green), 0, 255)
        blue = clamp(int(blue), 0, 255)

        # D-Bus API is conventional 0..255 RGB.  Linux multicolor intensity
        # on this driver is 0..200.
        hw_red = round(red * 200 / 255)
        hw_green = round(green * 200 / 255)
        hw_blue = round(blue * 200 / 255)

        write_text(
            f"{LED}/multi_intensity",
            f"{hw_red} {hw_green} {hw_blue}",
        )

    def _write_keyboard_level_color(self, red, green, blue):
        # Manual palette uses the OEM stored 0..50 level directly.  Multiplying
        # by 4 maps it exactly to the LED driver's 0..200 intensity range.
        red = clamp(int(red), 0, 50)
        green = clamp(int(green), 0, 50)
        blue = clamp(int(blue), 0, 50)

        write_text(
            f"{LED}/multi_intensity",
            f"{red * 4} {green * 4} {blue * 4}",
        )

    def _cancel_effect_task(self):
        task = self.effect_task
        self.effect_task = None

        if task is not None and not task.done():
            task.cancel()

    def _set_hardware_effect(self, effect):
        if effect not in HARDWARE_EFFECTS:
            raise DBusError(
                f"{INTERFACE}.InvalidArgument",
                f"Unsupported hardware effect: {effect}",
            )

        write_text(f"{CONTROL}/kbd_effect", effect)

    def _start_manual_cycle(self):
        self._cancel_effect_task()
        self._set_hardware_effect("static")
        self.effect_task = self.loop.create_task(self._manual_cycle())

    async def _manual_cycle(self):
        try:
            index = 0
            self._write_keyboard_level_color(*MANUAL_PALETTE[index])

            while True:
                source = MANUAL_PALETTE[index]
                index = (index + 1) % len(MANUAL_PALETTE)
                target = MANUAL_PALETTE[index]

                for step in range(1, MANUAL_TRANSITION_STEPS + 1):
                    ratio = step / MANUAL_TRANSITION_STEPS
                    frame = tuple(
                        round(a + (b - a) * ratio)
                        for a, b in zip(source, target)
                    )
                    self._write_keyboard_level_color(*frame)
                    await asyncio.sleep(MANUAL_TRANSITION_STEP_SECONDS)

                transition_time = (
                    MANUAL_TRANSITION_STEPS
                    * MANUAL_TRANSITION_STEP_SECONDS
                )

                await asyncio.sleep(
                    max(0.0, MANUAL_INTERVAL_SECONDS - transition_time)
                )

        except asyncio.CancelledError:
            raise
        except Exception as exc:
            print(f"manual_cycle stopped: {exc}", flush=True)
            self.effect_task = None

    def _start_thermal(self):
        self._cancel_effect_task()
        self._set_hardware_effect("static")
        self.effect_task = self.loop.create_task(self._thermal())

    async def _thermal(self):
        try:
            smooth = None
            shown = None
            blink_on = True
            while True:
                temp = cpu_package_temp()
                if temp is not None:
                    smooth = temp if smooth is None else smooth * 0.8 + temp * 0.2
                    if smooth >= THERMAL_BLINK_AT:
                        blink_on = not blink_on
                        self._write_keyboard_color(*((255, 0, 0) if blink_on else (0, 0, 0)))
                        shown = None
                    elif shown is None or abs(smooth - shown) >= THERMAL_MIN_DELTA:
                        self._write_keyboard_color(*thermal_color(smooth))
                        shown = smooth
                await asyncio.sleep(1.0)

        except asyncio.CancelledError:
            raise
        except Exception as exc:
            print(f"thermal effect stopped: {exc}", flush=True)
            self.effect_task = None

    def _start_effect(self, effect):
        if effect == "manual_cycle":
            self._start_manual_cycle()
        elif effect == "thermal":
            self._start_thermal()
        else:
            self._set_hardware_effect(effect)

    def _restore_keyboard_state(self):
        keyboard = self.state["keyboard"]

        write_text(
            f"{LED}/brightness",
            keyboard["brightness"],
        )

        self._write_keyboard_color(*keyboard["color"])

        self._start_effect(keyboard["effect"])

    # ------------------------------------------------------------------
    # Fn keyboard backlight keys
    # ------------------------------------------------------------------
    #
    # The EC forgets the keyboard settings at every power-on (a fresh OS
    # install starts at 0), so this daemon's state file is the source of
    # truth, like the Windows Control Center. The Fn keys change the level in
    # the EC directly; the driver reports that in brightness_hw_changed, and
    # we copy it into the saved state so it survives a reboot.

    def start_fn_watch(self):
        thread = threading.Thread(target=self._fn_watch, daemon=True)
        thread.start()

    def _fn_watch(self):
        path = f"{LED}/brightness_hw_changed"
        while True:
            try:
                fd = os.open(path, os.O_RDONLY)
            except OSError:
                # driver not loaded (yet) or reloading
                threading.Event().wait(5)
                continue
            try:
                poller = select.poll()
                poller.register(fd, select.POLLPRI | select.POLLERR)
                try:
                    os.read(fd, 16)  # sysfs poll: read once before waiting
                except OSError:
                    pass             # ENODATA until the first Fn press
                while True:
                    poller.poll()
                    os.lseek(fd, 0, os.SEEK_SET)
                    value = int(os.read(fd, 16).strip() or 0)
                    self.loop.call_soon_threadsafe(self._fn_brightness_changed, value)
            except (OSError, ValueError):
                pass                 # driver went away; reopen
            finally:
                os.close(fd)

    def _fn_brightness_changed(self, value):
        self.state["keyboard"]["brightness"] = clamp(value, 0, 200)
        # Several presses in a row: save once, 2 s after the last one
        if self.save_handle is not None:
            self.save_handle.cancel()
        self.save_handle = self.loop.call_later(2.0, self._save_state_quietly)

    def _save_state_quietly(self):
        self.save_handle = None
        try:
            self._save_state()
        except DBusError as exc:
            print(f"WARNING: {exc.text}", flush=True)

    # ------------------------------------------------------------------
    # Lid open / resume
    # ------------------------------------------------------------------
    #
    # KDE turns the keyboard backlight off (through UPower) when the lid
    # closes or the machine sleeps, but doesn't always bring it back. Once the
    # lid is open again, restore the saved brightness if it was left at 0.

    async def watch_login1(self, bus):
        await bus.call(Message(
            destination="org.freedesktop.DBus",
            path="/org/freedesktop/DBus",
            interface="org.freedesktop.DBus",
            member="AddMatch",
            signature="s",
            body=["type='signal',sender='org.freedesktop.login1',"
                  "path='/org/freedesktop/login1'"],
        ))
        bus.add_message_handler(self._on_login1)

    def _on_login1(self, msg):
        if msg.message_type != MessageType.SIGNAL:
            return
        woke = msg.member == "PrepareForSleep" and msg.body == [False]
        lid_opened = (
            msg.member == "PropertiesChanged"
            and len(msg.body) >= 2
            and "LidClosed" in msg.body[1]
            and msg.body[1]["LidClosed"].value is False
        )
        if woke or lid_opened:
            # give KDE time to do (or not do) its own restore first
            self.loop.call_later(3.0, self._restore_brightness_if_dark)

    def _restore_brightness_if_dark(self):
        try:
            current = int(read_text(f"{LED}/brightness", "0"))
        except ValueError:
            return
        saved = self.state["keyboard"]["brightness"]
        if current == 0 and saved > 0:
            try:
                write_text(f"{LED}/brightness", saved)
                print(f"keyboard brightness restored to {saved} after wake/lid open", flush=True)
            except DBusError as exc:
                print(f"WARNING: {exc.text}", flush=True)

    def shutdown(self):
        self._cancel_effect_task()

    # ------------------------------------------------------------------
    # D-Bus API
    # ------------------------------------------------------------------

    @method()
    def Ping(self) -> "s":
        return "monster-abra-daemon/0.3"

    @method()
    def GetFanMode(self) -> "s":
        return read_text(f"{CONTROL}/fan_mode", "offline")

    @method()
    def GetProfile(self) -> "s":
        return read_text(f"{CONTROL}/odm_profile", "offline")

    @method()
    def GetFanLevels(self) -> "au":
        try:
            fan1 = int(read_text(f"{CONTROL}/fan1_level", "80"))
            fan2 = int(read_text(f"{CONTROL}/fan2_level", "80"))
            return [fan1, fan2]
        except ValueError:
            return [80, 80]

    @method()
    def GetFanPresets(self) -> "as":
        """[office preset, gaming preset] of the fan-curve service."""
        office = read_text(f"{FANCURVE_STATE_DIR}/office", "otomatik")
        gaming = read_text(f"{FANCURVE_STATE_DIR}/gaming", "otomatik")
        return [
            office if office in OFFICE_FAN_PRESETS else "otomatik",
            gaming if gaming in GAMING_FAN_PRESETS else "otomatik",
        ]

    @method()
    def SetFanPreset(self, mode: "s", preset: "s") -> "b":
        allowed = {"office": OFFICE_FAN_PRESETS, "gaming": GAMING_FAN_PRESETS}
        if mode not in allowed or preset not in allowed[mode]:
            raise invalid(f"unknown {mode} fan preset: {preset}")
        if not os.path.isdir(FANCURVE_STATE_DIR):
            raise DBusError(f"{INTERFACE}.HardwareUnavailable",
                            "fan-curve service is not installed")
        with open(f"{FANCURVE_STATE_DIR}/{mode}", "w") as f:
            f.write(preset + "\n")
        return True

    @method()
    def GetFanCurves(self) -> "s":
        """Effective curves as JSON: defaults overridden by the config file."""
        curves = {name: list(points) for name, points in DEFAULT_FAN_CURVES.items()}
        try:
            with open(FANCURVE_CONFIG) as f:
                curves.update(validate_fan_curves(json.load(f)))
        except FileNotFoundError:
            pass
        except (OSError, ValueError, DBusError) as exc:
            print(f"WARNING: ignoring {FANCURVE_CONFIG}: {exc}", flush=True)
        return json.dumps(curves)

    @method()
    def SetFanCurves(self, curves_json: "s") -> "b":
        try:
            curves = validate_fan_curves(json.loads(curves_json))
        except ValueError as exc:
            raise invalid(f"invalid JSON: {exc}")
        tmp = f"{FANCURVE_CONFIG}.tmp"
        with open(tmp, "w") as f:
            json.dump(curves, f, indent=2)
            f.write("\n")
        os.replace(tmp, FANCURVE_CONFIG)  # fan-curve reloads it on change
        return True

    @method()
    def ResetFanCurves(self) -> "b":
        try:
            os.remove(FANCURVE_CONFIG)
        except FileNotFoundError:
            pass
        return True

    @method()
    def SetProfile(self, profile: "s") -> "b":
        if profile not in ODM_PROFILES:
            raise invalid("Unknown ODM profile")

        write_text(
            f"{CONTROL}/odm_profile",
            profile,
        )

        return True

    @method()
    def GetSuperKeyLock(self) -> "i":
        """1 = Windows key locked, 0 = unlocked, -1 = not supported."""
        value = read_text(f"{CONTROL}/super_key_lock", "")
        return int(value) if value in ("0", "1") else -1

    @method()
    def SetSuperKeyLock(self, locked: "b") -> "b":
        write_text(f"{CONTROL}/super_key_lock", 1 if locked else 0)
        return True

    @method()
    def GetKeyboardBrightness(self) -> "u":
        return int(self.state["keyboard"]["brightness"])

    @method()
    def GetKeyboardColor(self) -> "au":
        return list(self.state["keyboard"]["color"])

    @method()
    def GetKeyboardEffect(self) -> "s":
        return str(self.state["keyboard"]["effect"])

    @method()
    def SetKeyboardBrightness(self, value: "u") -> "b":
        if value > 200:
            raise DBusError(
                f"{INTERFACE}.InvalidArgument",
                "Brightness must be 0..200",
            )

        write_text(
            f"{LED}/brightness",
            value,
        )

        self.state["keyboard"]["brightness"] = int(value)
        self._save_state()
        return True

    @method()
    def SetKeyboardColor(
        self,
        red: "u",
        green: "u",
        blue: "u",
    ) -> "b":

        if red > 255 or green > 255 or blue > 255:
            raise DBusError(
                f"{INTERFACE}.InvalidArgument",
                "RGB channels must be 0..255",
            )

        self._write_keyboard_color(red, green, blue)

        self.state["keyboard"]["color"] = [
            int(red),
            int(green),
            int(blue),
        ]
        self._save_state()
        return True

    @method()
    def SetKeyboardEffect(self, effect: "s") -> "b":
        if effect not in ALL_EFFECTS:
            raise DBusError(
                f"{INTERFACE}.InvalidArgument",
                "Effect must be static, rainbow, breathing1..4, manual_cycle or thermal",
            )

        self._cancel_effect_task()

        if effect in ("manual_cycle", "thermal"):
            self._start_effect(effect)
        else:
            self._set_hardware_effect(effect)

            # Rainbow clears the EC's stored/base RGB as the OEM does.  When
            # returning to static, restore the remembered user color.
            if effect == "static":
                self._write_keyboard_color(
                    *self.state["keyboard"]["color"]
                )

        self.state["keyboard"]["effect"] = effect
        self._save_state()
        return True


async def main():

    if not os.path.exists(CONTROL):
        print(
            "WARNING: monster_abra control sysfs not available",
            flush=True,
        )

    bus = await MessageBus(
        bus_type=BusType.SYSTEM
    ).connect()

    interface = MonsterControl()
    interface.start_fn_watch()

    bus.export(
        OBJECT_PATH,
        interface,
    )

    await bus.request_name(BUS_NAME)
    await interface.watch_login1(bus)

    print(
        "monster-abra-daemon ready",
        flush=True,
    )

    stop = asyncio.Event()

    loop = asyncio.get_running_loop()

    def shutdown():
        # Fans belong to the fan-curve service, which handles its own safety.
        interface.shutdown()
        stop.set()

    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, shutdown)

    await stop.wait()


if __name__ == "__main__":
    asyncio.run(main())
