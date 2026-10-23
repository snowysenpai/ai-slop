#!/usr/bin/env python3
"""Touchpad LED'i: KDE touchpad'i kapatınca touchpad'in kendi LED'ini yakar.

KWin'in touchpad "enabled" özelliğini D-Bus'tan dinler. Kapatılınca PTP
"Selective Reporting" feature raporunu (ID 7) 0x00 yapar: touchpad donanımda
kapanır ve sol üst köşedeki LED yanar. Açılınca 0x03'e döner.

hidraw erişimi için 70-monster-touchpad-led.rules (uaccess) gerekir.
"""

import fcntl
import glob
import os
import signal

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

VIDPID = "093A:0255"
REPORT_ID = 7
ON, OFF = 0x03, 0x00  # bit0 Surface Switch, bit1 Button Switch

KWIN = "org.kde.KWin"
DEVICE_ROOT = "/org/kde/KWin/InputDevice"
DEVICE_IFACE = "org.kde.KWin.InputDevice"


def hidiocsfeature(size):
    return (3 << 30) | (size << 16) | (ord("H") << 8) | 0x06


def find_hidraw():
    for d in glob.glob("/sys/class/hidraw/hidraw*"):
        try:
            with open(os.path.join(d, "device", "uevent")) as f:
                if VIDPID in f.read().upper():
                    return "/dev/" + os.path.basename(d)
        except OSError:
            pass
    return None


def write_switch(value):
    dev = find_hidraw()
    if not dev:
        print("touchpad hidraw bulunamadı", flush=True)
        return False
    try:
        fd = os.open(dev, os.O_RDWR)
        try:
            fcntl.ioctl(fd, hidiocsfeature(2), bytearray([REPORT_ID, value]))
        finally:
            os.close(fd)
    except OSError as e:
        print(f"{dev} yazılamadı: {e} (udev kuralı kurulu mu?)", flush=True)
        return False
    return True


class TouchpadLed:
    def __init__(self):
        self.session = Gio.bus_get_sync(Gio.BusType.SESSION)
        self.system = Gio.bus_get_sync(Gio.BusType.SYSTEM)
        self.targets = {}  # KWin cihaz yolu -> bizim touchpad mi?
        self.enabled = None

        self.session.signal_subscribe(
            KWIN, "org.freedesktop.DBus.Properties", "PropertiesChanged",
            None, DEVICE_IFACE, Gio.DBusSignalFlags.NONE, self.on_props)
        # Fn tuşu kded_touchpad'i çağırır; KWin bunu PropertiesChanged ile
        # duyurmuyor. Ama Plasma her seferinde OSD sinyali yayınlıyor ve simge
        # adı (input-touchpad-on/off) dilden bağımsız olarak durumu söylüyor.
        self.session.signal_subscribe(
            None, "org.kde.osdService", "osdText", "/org/kde/osdService",
            None, Gio.DBusSignalFlags.NONE, self.on_osd)
        # Uykudan uyanınca touchpad ayarı sıfırlanabilir: durumu tekrar uygula
        self.system.signal_subscribe(
            "org.freedesktop.login1", "org.freedesktop.login1.Manager",
            "PrepareForSleep", "/org/freedesktop/login1", None,
            Gio.DBusSignalFlags.NONE, self.on_sleep)

        self.sync()

    def prop(self, path, name):
        reply = self.session.call_sync(
            KWIN, path, "org.freedesktop.DBus.Properties", "Get",
            GLib.Variant("(ss)", (DEVICE_IFACE, name)),
            GLib.VariantType("(v)"), Gio.DBusCallFlags.NONE, 2000, None)
        return reply.unpack()[0]

    def is_target(self, path):
        if path not in self.targets:
            try:
                self.targets[path] = (self.prop(path, "touchpad")
                                      and VIDPID in self.prop(path, "name").upper())
            except GLib.Error:
                return False
        return self.targets[path]

    def apply(self, enabled):
        if enabled == self.enabled:
            return
        self.enabled = enabled
        if write_switch(ON if enabled else OFF):
            print(f"touchpad {'açık' if enabled else 'kapalı (LED yanık)'}", flush=True)

    def sync(self):
        """Başlangıçta ve uyanınca KWin'deki gerçek durumu uygula."""
        try:
            xml = self.session.call_sync(
                KWIN, DEVICE_ROOT, "org.freedesktop.DBus.Introspectable",
                "Introspect", None, GLib.VariantType("(s)"),
                Gio.DBusCallFlags.NONE, 2000, None).unpack()[0]
        except GLib.Error as e:
            print(f"KWin'e ulaşılamadı: {e.message}", flush=True)
            return
        info = Gio.DBusNodeInfo.new_for_xml(xml)
        for node in info.nodes:
            path = f"{DEVICE_ROOT}/{node.path}"
            if self.is_target(path):
                self.enabled = None  # uyanınca aynı değeri de yeniden yaz
                self.apply(bool(self.prop(path, "enabled")))
                return

    def on_props(self, _conn, _sender, path, _iface, _signal, params):
        _, changed, _ = params.unpack()
        if "enabled" in changed and self.is_target(path):
            self.apply(bool(changed["enabled"]))

    def on_osd(self, _conn, _sender, _path, _iface, _signal, params):
        icon = params.unpack()[0]
        if icon == "input-touchpad-off":
            self.apply(False)
        elif icon == "input-touchpad-on":
            self.apply(True)

    def on_sleep(self, _conn, _sender, _path, _iface, _signal, params):
        going_to_sleep = params.unpack()[0]
        if not going_to_sleep:
            GLib.timeout_add_seconds(2, lambda: self.sync() and False)


def main():
    loop = GLib.MainLoop()

    def stop(*_):
        write_switch(ON)  # servis dururken touchpad'i asla kapalı bırakma
        loop.quit()

    try:
        gi.require_version("GLibUnix", "2.0")
        from gi.repository import GLibUnix
        signal_add = GLibUnix.signal_add
    except (ValueError, ImportError):
        signal_add = GLib.unix_signal_add  # eski PyGObject
    signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, stop)
    signal_add(GLib.PRIORITY_DEFAULT, signal.SIGINT, stop)
    TouchpadLed()
    loop.run()


if __name__ == "__main__":
    main()
