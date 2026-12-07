# thermal-keyboard

Colors the RGB keyboard by **CPU package temperature**:

| °C | ≤45 | 60 | 70 | 80 | 88 | 93 | ≥96 |
|---|---|---|---|---|---|---|---|
| Color | ice blue | cyan | green | yellow | orange | red | blinking red |

Reads `coretemp` (fast, about 1 update per second) instead of the EC. The keyboard is only rewritten when the smoothed temperature moves by 2 °C or more. Each LED write costs several slow EC calls, and writing on every tick caused an EC interrupt storm (see [MONSTER.md](../MONSTER.md#things-we-learned-about-this-laptop)). The brightness you pick with the Fn keys is kept. The original color is restored on exit.

Requires the [`monster_abra` driver](../monster-abra-driver) for the `monster:rgb:kbd_backlight` LED. Runs as root, because LED sysfs files are root-writable.

## Try it

```bash
sudo ./thermal_kbd.py --demo      # sweep 30 → 100 °C once
./thermal_kbd.py --dry-run        # print colors without touching the LED
sudo ./thermal_kbd.py             # run in the foreground
```

`--source gpu` follows the GPU temperature instead (read through the EC, so it reacts slower).

## Install as a service

```bash
sudo install -m755 thermal_kbd.py /usr/local/bin/thermal_kbd.py
sudo install -m644 thermal-kbd.service /etc/systemd/system/thermal-kbd.service
sudo systemctl daemon-reload && sudo systemctl enable --now thermal-kbd
```

Colors and thresholds are in the `STOPS` list at the top of the script.
