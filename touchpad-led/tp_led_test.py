#!/usr/bin/env python3
"""Touchpad LED testi: PTP "Selective Reporting" özelliğini kapatıp açar.

Windows touchpad'i kapatırken bu HID feature raporunu (ID 7: Surface Switch +
Button Switch) sıfırlar. PixArt touchpad'ler LED'i genelde buna bağlar.
Touchpad 4 saniye kapalı kalır, sonra eski haline döner.

Kullanım (root): ./tp_led_test.py
"""

import fcntl
import glob
import os
import sys
import time

VIDPID = "093A:0255"
REPORT_ID = 7  # Surface Switch (bit0) + Button Switch (bit1)


def ioc(direction, nr, size):
    return (direction << 30) | (size << 16) | (ord("H") << 8) | nr


def hidiocsfeature(size):
    return ioc(3, 0x06, size)


def hidiocgfeature(size):
    return ioc(3, 0x07, size)


def find_hidraw():
    for d in glob.glob("/sys/class/hidraw/hidraw*"):
        uevent = open(os.path.join(d, "device", "uevent")).read()
        if VIDPID in uevent.upper():
            return "/dev/" + os.path.basename(d)
    return None


def get_feature(fd):
    buf = bytearray([REPORT_ID, 0])
    fcntl.ioctl(fd, hidiocgfeature(len(buf)), buf)
    return buf[1]


def set_feature(fd, value):
    buf = bytearray([REPORT_ID, value])
    fcntl.ioctl(fd, hidiocsfeature(len(buf)), buf)


def main():
    if os.geteuid() != 0:
        sys.exit("root olarak çalıştır")
    dev = find_hidraw()
    if not dev:
        sys.exit(f"{VIDPID} touchpad hidraw cihazı bulunamadı")

    fd = os.open(dev, os.O_RDWR)
    try:
        try:
            original = get_feature(fd)
        except OSError as e:
            print(f"Mevcut değer okunamadı ({e}), 0x03 varsayılıyor")
            original = 0x03
        print(f"{dev}: rapor 7 şu an = 0x{original:02x}")

        print(">> Touchpad KAPATILIYOR (0x00) — LED'e bak! 4 saniye...")
        set_feature(fd, 0x00)
        time.sleep(4)
    finally:
        set_feature(fd, original)
        os.close(fd)
        print(f">> Geri açıldı (0x{original:02x})")


if __name__ == "__main__":
    main()
