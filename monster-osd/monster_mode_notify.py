#!/usr/bin/env python3
"""Monster OSD'leri: fan tuşu modu ve Fn klavye ışığı göstergesi.

- Modu EC kendisi değiştiriyor (0xA0 ofis <-> 0x20 oyun); odm_profile
  saniyede bir okunur, değişince ortada OSD gösterilir.
- Fn ile klavye ışığı değişince sürücü brightness_hw_changed'i günceller;
  poll() ile anında yakalanıp KDE'nin klavye parlaklığı OSD'si gösterilir.
Root gerekmez.
"""

import glob
import os
import select
import subprocess
import time

PATTERN = "/sys/bus/wmi/devices/ABBC0F6F-*/control/odm_profile"
KBD_LED = "/sys/class/leds/monster:rgb:kbd_backlight"

MODES = {
    "power_save": ("Ofis modu", "🤫 Sessiz ve serin", "battery-profile-powersave"),
    "gaming": ("Oyun modu", "🔥 Tam performans", "input-gaming"),
    "enthusiast": ("Enthusiast", "Performans profili", "battery-profile-performance"),
    "overboost": ("Overboost", "En yüksek performans", "battery-profile-performance"),
}


def read_profile():
    for path in glob.glob(PATTERN):
        try:
            with open(path) as f:
                return f.read().strip()
        except OSError:
            pass
    return None  # sürücü yüklü değil ya da yeniden yükleniyor


def osd(profile):
    """Ekranın ortasında, ses göstergesi gibi KDE OSD'si göster."""
    title, _, icon = MODES.get(profile, ("Bilinmeyen mod", profile, "dialog-question"))
    cmd = ["gdbus", "call", "--session", "--dest", "org.kde.plasmashell",
           "--object-path", "/org/kde/osdService",
           "--method", "org.kde.osdService.showText", icon, title]
    try:
        return subprocess.run(cmd, capture_output=True, timeout=5).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def notify(profile, replace_id):
    if osd(profile):
        return replace_id
    # Plasma yoksa (ya da OSD servisi cevap vermezse) normal bildirime düş
    title, body, icon = MODES.get(profile, ("Bilinmeyen mod", profile, "dialog-question"))
    cmd = ["notify-send", "-a", "Monster", "-i", icon, "-t", "2500", "-p",
           title, body]
    if replace_id:
        cmd[1:1] = ["-r", replace_id]  # önceki bildirimin üstüne yaz, üst üste yığılmasın
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=5)
        return out.stdout.strip() or replace_id
    except (OSError, subprocess.TimeoutExpired):
        return replace_id


def kbd_osd(percent):
    cmd = ["gdbus", "call", "--session", "--dest", "org.kde.plasmashell",
           "--object-path", "/org/kde/osdService",
           "--method", "org.kde.osdService.keyboardBrightnessChanged", str(percent)]
    try:
        subprocess.run(cmd, capture_output=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        pass


class KbdWatch:
    """brightness_hw_changed'i poll() ile izler; sürücü yeniden yüklenince yeniden açar."""

    def __init__(self):
        self.fd = None
        self.max = 0
        self.poller = select.poll()

    def _read(self):
        os.lseek(self.fd, 0, os.SEEK_SET)
        return int(os.read(self.fd, 16).strip() or 0)

    def ensure_open(self):
        if self.fd is not None:
            return True
        try:
            with open(os.path.join(KBD_LED, "max_brightness")) as f:
                self.max = int(f.read()) or 1
            self.fd = os.open(os.path.join(KBD_LED, "brightness_hw_changed"), os.O_RDONLY)
            try:
                self._read()  # sysfs poll: önce bir kez okumak gerekiyor
            except OSError:
                pass  # henüz hiç değişmediyse ENODATA döner, sorun değil
            self.poller.register(self.fd, select.POLLPRI | select.POLLERR)
            return True
        except OSError:
            self.close()
            return False

    def close(self):
        if self.fd is not None:
            try:
                self.poller.unregister(self.fd)
            except (KeyError, ValueError):
                pass
            os.close(self.fd)
        self.fd = None

    def wait(self, timeout_ms):
        """timeout_ms kadar bekle; parlaklık donanımda değiştiyse yüzdesini döndür."""
        if not self.ensure_open():
            time.sleep(timeout_ms / 1000)
            return None
        if not self.poller.poll(timeout_ms):
            return None
        try:
            return round(self._read() * 100 / self.max)
        except OSError:
            self.close()  # sürücü kaldırıldı, sonra yeniden aç
            return None


def main():
    last = read_profile()
    replace_id = None
    kbd = KbdWatch()
    next_profile_check = time.monotonic() + 1
    while True:
        percent = kbd.wait(max(0, int((next_profile_check - time.monotonic()) * 1000)))
        if percent is not None:
            kbd_osd(percent)
        if time.monotonic() < next_profile_check:
            continue
        next_profile_check = time.monotonic() + 1
        current = read_profile()
        if current and last and current != last:
            replace_id = notify(current, replace_id)
        if current:
            last = current


if __name__ == "__main__":
    main()
