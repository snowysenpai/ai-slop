# Snowy Desktop

A Windows 11 style desktop for Linux, written from scratch in Rust. It does not use KDE or GNOME underneath: it is its own
session on the login screen, and the other ones stay as they are.

- `compositor/` is the window manager and Wayland display server, built on [Smithay](https://github.com/Smithay/smithay).
- `consent/` asks for permission, with the screen dimmed, when a program wants to change the system (polkit)
- `shell/` is the desktop with its icons, the taskbar, Start menu, Alt+Tab, quick settings, calendar, notifications, tray icons
  and screenshots, built on GTK 4. If it crashes it comes back on its own and the open windows stay.
- `theme/` draws the mouse pointers and the window buttons that Chrome and others show, at every sign-in and only for this session
- `lock/` is the lock screen. The compositor hides everything first and keeps it hidden if the lock screen crashes.
- `explorer/` and `settings/` are File Explorer and Settings. Browsers and other programs that ask the desktop portal
  for a file get the window of the Explorer too (`snowy-explorer --portal`, started by D-Bus), and their "Show in folder" opens it with the file selected. This counts
  only in Snowy.
- `terminal/` is a tabbed terminal that runs PowerShell (`pwsh`) unless told otherwise, built on VTE.
- `ui/` is the look they share.

![Desktop with File Explorer and Settings](screenshots/desktop.png)

| | |
| --- | --- |
| ![Start](screenshots/start.png) | ![Alt+Tab](screenshots/switcher.png) |
| ![Display settings](screenshots/display.png) | ![Screenshot of one window](screenshots/snip.png) |

It is young and has been used on one laptop with Fedora 45. Keep another desktop installed to go back to. The name Windows and
its look belong to Microsoft; this project has nothing to do with them and contains none of their files.

## Install

You need Rust and some libraries. On Fedora:

```bash
sudo dnf install cargo systemd-devel libinput-devel mesa-libgbm-devel libdrm-devel libglvnd-devel libxkbcommon-devel libseat-devel libdisplay-info-devel gtk4-layer-shell-devel vte291-gtk4-devel xwayland-satellite
git clone https://github.com/snowysenpai/ai-slop.git
cd ai-slop/snowy-desktop
./install.sh
```

Other systems with systemd need the same libraries under their own names; `install.sh` says which are missing. This has not
been tried yet, and System update works only with `dnf`. `xwayland-satellite` is for programs that only know X11.

Everything goes into your home folder. The script prints one more command, which adds Snowy to the login screen and is the only
one that needs root. Then sign out and choose Snowy.

| | |
| --- | --- |
| `./install.sh --update` | Get the newest version and install it; it counts from the next sign-in on |
| `./install.sh --remove` | Uninstall, from another desktop; your settings stay |

[Task Manager](../task-manager-ubuntu) is a project of its own. If it is installed, Ctrl + Shift + Esc opens it, else the
system monitor of KDE or GNOME.

### Login screen

To make Snowy the login screen itself, through greetd:

```sh
sudo ./install-login.sh      # counts from the next restart on
sudo snowy-login --undo      # back to the one from before
sudo snowy-login --remove    # the same, and deletes its files
```

After the password it shows "Welcome" until the desktop is drawn. Its last picture stays on the screens until the session
takes them over, so that they need not go dark in between; whether that works depends on the graphics driver.

The old login screen stays installed and takes over if this one keeps failing. If neither helps, Ctrl+Alt+F3 opens a text
console for the second command. The login screen runs copies of the programs, so run the first command again after updates.

### Trying it in a window

Started inside another desktop, `snowy-compositor` opens as a window.

## Shortcuts

| Keys | Action |
| --- | --- |
| Super | Start |
| Super + arrows | Snap, maximize, minimize |
| Super + Shift + left / right | Move the window to the other screen |
| Super + D / E | Show desktop / File Explorer |
| Super + L | Lock |
| Super + V | The last 20 things that were copied; pinned ones stay |
| Super + . | Emoji, kaomoji and symbols |
| Super + Space | Next keyboard language |
| Print, Super + Shift + S | Screenshot of a part, a window or everything |
| Super + Print | Screenshot of the whole screen at once |
| Super + drag | Move a window |
| Alt + Tab, Alt + F4 | Switch, close |
| Ctrl + mouse wheel | In File Explorer larger or smaller icons, in the terminal larger or smaller text |
| Ctrl + Alt + T | Terminal |
| Ctrl + Shift + Esc | Task Manager |
| **Ctrl + Alt + Backspace** | End the session |
| **Ctrl + Alt + F1–F12** | Switch to another terminal |

If the compositor stops responding for 15 seconds it ends itself and the login screen returns.
The log is `~/.local/state/snowy/session.log`.

## Not there yet

Screen sharing, HDR, and locking by itself after a while.

## Screens and settings

External screens are to the right of the built-in one; `{"external": "left"}` in `~/.config/snowy/screens.json` puts them
on the left. One on a second graphics card is drawn by the first card and copied over. If that makes trouble, start with
`SNOWY_ONE_CARD=1`, which uses only the card of the built-in screen.

Night light, scale, orientation, color profiles and everything else are in Settings, which keeps it in `~/.config/snowy/shell.json`.
