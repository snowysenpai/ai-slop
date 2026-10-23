# touchpad-led

Makes the **touchpad-disabled LED** (top-left corner of the touchpad) work on Linux.

On Windows, turning the touchpad off sets the Precision Touchpad *Selective Reporting* feature report (ID 7: Surface Switch + Button Switch) to `0`. The PixArt touchpad (`093A:0255`) then turns itself off **and lights its LED**. KDE only ignores the touchpad in software, so the LED never lit up.

This service listens for Plasma's touchpad OSD signal (`input-touchpad-on` / `input-touchpad-off`, sent whenever the Fn touchpad key is pressed) and writes the matching feature report through hidraw:

- touchpad off → report `0x00`: LED on, touchpad disabled in hardware
- touchpad on → report `0x03`: LED off, touchpad works

It also re-applies the state after resume from suspend, and always re-enables the touchpad when the service stops.

No kernel driver needed for this one.

## Install

The udev rule gives the logged-in user access to this touchpad's hidraw node only:

```bash
sudo install -m644 70-monster-touchpad-led.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=hidraw
```

Then the user service:

```bash
install -Dm755 monster_touchpad_led.py ~/.local/bin/monster_touchpad_led.py
install -Dm644 monster-touchpad-led.service ~/.config/systemd/user/monster-touchpad-led.service
systemctl --user daemon-reload
systemctl --user enable --now monster-touchpad-led
```

Requires PyGObject (`python3-gobject`).

## Test without installing

`tp_led_test.py` turns the touchpad off for 4 seconds so you can check whether your touchpad has the same LED behaviour:

```bash
sudo ./tp_led_test.py
```
