# fn-key

Silences this message, which shows up twice for every Fn key press:

```
atkbd serio0: Unknown key pressed (translated set 2, code 0xf8 on isa0060/serio0).
atkbd serio0: Use 'setkeycodes e078 <keycode>' to make it known.
```

On the Monster Abra A5 V15.5 the EC reports the **Fn key itself** on the AT keyboard as scancode `e078`. This hwdb rule maps it to `KEY_FN`, which desktops ignore. It only matches this exact model (DMI `svnMONSTER:pnABRAA5V15.5`).

## Install

```bash
sudo install -m644 70-monster-fn-key.hwdb /etc/udev/hwdb.d/
sudo systemd-hwdb update && sudo udevadm trigger --sysname-match="event*"
```
