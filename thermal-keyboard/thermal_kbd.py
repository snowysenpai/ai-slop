#!/usr/bin/env python3
"""Termal klavye: Monster Abra klavye RGB'sini CPU sıcaklığına göre boyar.

Soğuk -> mavi, ılık -> yeşil, sıcak -> sarı/turuncu, çok sıcak -> kırmızı,
kritik -> kırmızı yanıp sönme. Çıkarken klavyenin eski rengini geri yükler.

Kullanım:
  sudo ./thermal_kbd.py             # çalıştır
  ./thermal_kbd.py --dry-run        # yazmadan, sadece ekrana bas (root gerekmez)
  sudo ./thermal_kbd.py --demo      # renk skalasını 30°C -> 100°C gez
  ./thermal_kbd.py --source gpu     # CPU yerine GPU sıcaklığını izle
"""

import argparse
import glob
import os
import signal
import sys
import time

LED = "/sys/class/leds/monster:rgb:kbd_backlight"

# (sıcaklık °C, (R, G, B)) — renkler 0..255 ölçeğinde, LED'in max'ına ölçeklenir
STOPS = [
    (45, (0, 60, 255)),     # buz mavisi
    (60, (0, 200, 255)),    # camgöbeği
    (70, (0, 255, 60)),     # yeşil
    (80, (255, 220, 0)),    # sarı
    (88, (255, 90, 0)),     # turuncu
    (93, (255, 0, 0)),      # kırmızı
]
BLINK_AT = 96  # bu sıcaklık ve üstünde kırmızı yanıp söner


def find_hwmon(name):
    for h in glob.glob("/sys/class/hwmon/hwmon*"):
        try:
            with open(os.path.join(h, "name")) as f:
                if f.read().strip() == name:
                    return h
        except OSError:
            pass
    return None


def temp_reader(source):
    """Sıcaklığı °C olarak döndüren bir fonksiyon verir."""
    if source == "cpu":
        h = find_hwmon("coretemp")  # Package id 0: en hızlı tepki veren sensör
        path = h and os.path.join(h, "temp1_input")
        if not h:
            h = find_hwmon("monster_abra")
            path = h and os.path.join(h, "temp1_input")
    else:
        h = find_hwmon("monster_abra")
        path = h and os.path.join(h, "temp2_input")
    if not path or not os.path.exists(path):
        sys.exit(f"Sıcaklık sensörü bulunamadı ({source})")

    def read():
        with open(path) as f:
            return int(f.read()) / 1000.0

    return read


def color_for(t):
    if t <= STOPS[0][0]:
        return STOPS[0][1]
    for (t0, c0), (t1, c1) in zip(STOPS, STOPS[1:]):
        if t <= t1:
            k = (t - t0) / (t1 - t0)
            return tuple(round(a + (b - a) * k) for a, b in zip(c0, c1))
    return STOPS[-1][1]


class Keyboard:
    def __init__(self, dry_run):
        self.dry_run = dry_run
        self.last = None
        self.max = int(self._read("max_brightness"))
        self.saved = (self._read("brightness"), self._read("multi_intensity"))
        # Parlaklığı bir kez ayarla; sonrasında sadece renk yazılır.
        # Her LED yazması sürücüde birkaç yavaş WMI/EC çağrısı demek.
        if not dry_run:
            self._write("brightness", str(self.max))

    def _read(self, attr):
        with open(os.path.join(LED, attr)) as f:
            return f.read().strip()

    def _write(self, attr, value):
        with open(os.path.join(LED, attr), "w") as f:
            f.write(value)

    def set(self, rgb, temp=None):
        scaled = " ".join(str(round(c * self.max / 255)) for c in rgb)
        if scaled == self.last:
            return
        self.last = scaled
        if self.dry_run:
            label = f"{temp:5.1f}°C  " if temp is not None else ""
            swatch = f"\033[48;2;{rgb[0]};{rgb[1]};{rgb[2]}m      \033[0m"
            print(f"{label}{swatch}  multi_intensity = {scaled}", flush=True)
            return
        self._write("multi_intensity", scaled)

    def restore(self):
        if self.dry_run:
            return
        brightness, intensity = self.saved
        self._write("multi_intensity", intensity)
        self._write("brightness", brightness)


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--dry-run", action="store_true", help="LED'e yazma, ekrana bas")
    p.add_argument("--demo", action="store_true", help="renk skalasını gez ve çık")
    p.add_argument("--source", choices=["cpu", "gpu"], default="cpu")
    p.add_argument("--interval", type=float, default=1.0,
                   help="saniye (coretemp zaten saniyede bir güncelleniyor)")
    args = p.parse_args()

    if not os.path.isdir(LED):
        sys.exit(f"Klavye LED'i bulunamadı: {LED}")
    if not args.dry_run and os.geteuid() != 0:
        sys.exit("LED'e yazmak için root gerekiyor (sudo) — ya da --dry-run dene")

    kbd = Keyboard(args.dry_run)

    def stop(*_):
        kbd.restore()
        sys.exit(0)

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)

    if args.demo:
        for t in range(30, 101, 2):
            kbd.set(color_for(t), t)
            time.sleep(0.15)
        time.sleep(1)
        stop()

    read = temp_reader(args.source)
    smooth = read()
    shown = None  # klavyede gösterilen rengin ait olduğu sıcaklık
    blink_on = True
    while True:
        # Hafif yumuşatma: anlık sıçramalarda klavye titremesin
        smooth = smooth * 0.8 + read() * 0.2
        if smooth >= BLINK_AT:
            blink_on = not blink_on
            kbd.set((255, 0, 0) if blink_on else (0, 0, 0), smooth)
            shown = None
        elif shown is None or abs(smooth - shown) >= 2.0:
            # Sadece en az 2°C değişince yaz: EC'yi gereksiz yere meşgul etme
            kbd.set(color_for(smooth), smooth)
            shown = smooth
        time.sleep(args.interval)


if __name__ == "__main__":
    main()
