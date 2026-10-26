# monster-osd

KDE Plasma on-screen displays for keys the desktop does not know about:

- **Fan button** (next to the power button): shows 🍃 *Ofis modu* / 🎮 *Oyun modu*. The EC switches the mode itself without sending an event, so `odm_profile` is checked once per second (one EC read).
- **Fn keyboard backlight keys**: shows Plasma's own keyboard brightness OSD. The driver updates `brightness_hw_changed`, and this script blocks in `poll()` and wakes up the moment it changes.

- **Windows key lock** (from the control center or the keyboard's Fn shortcut): shows 🔒 *Windows tuşu kilitli* / 🔓 *Windows tuşu açık*. The driver `sysfs_notify()`s `control/super_key_lock`, so this also waits in `poll()` and costs no EC reads.

Falls back to a normal desktop notification if Plasma's OSD service is not available. Runs as your user, no root needed.

Requires the [`monster_abra` driver](../monster-abra-driver) and `gdbus` (part of GLib).

## Install

```bash
install -Dm755 monster_mode_notify.py ~/.local/bin/monster_mode_notify.py
install -Dm644 monster-mode-notify.service ~/.config/systemd/user/monster-mode-notify.service
systemctl --user daemon-reload
systemctl --user enable --now monster-mode-notify
```

Mode names, texts and icons are in the `MODES` table at the top of the script. The default icons come from the `windows-modern` icon theme; pick ones that exist in yours.
