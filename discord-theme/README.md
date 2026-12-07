# SnowyGlass

A BetterDiscord theme: frosted glass panels, a navy-to-raspberry tint, pink and neon blue accents, and falling snow.

## Wallpaper

The wallpaper is not included, because the artwork is not mine. You can download the one I use here:
[Zero Two & Hiro on Wallpaper Abyss](https://wall.alphacoders.com/big.php?i=1300584). Any other PNG, JPG, WebP or GIF works too.

## Install

You need BetterDiscord, Python 3 and, for anything other than a GIF, Pillow.

```bash
python3 build.py ~/Downloads/1300584.png
```

On Windows (Command Prompt or PowerShell):

```bat
py -m pip install pillow
py build.py "%USERPROFILE%\Downloads\1300584.png"
```

In PowerShell, write `"$env:USERPROFILE\Downloads\1300584.png"` instead.

This writes `SnowyGlass.theme.css`, with the image embedded, into BetterDiscord's themes folder:

| OS | Folder |
|---|---|
| Linux | `~/.config/BetterDiscord/themes/` |
| Windows | `%APPDATA%\BetterDiscord\themes\` |
| macOS | `~/Library/Application Support/BetterDiscord/themes/` |

Use `-o` to write it somewhere else. Then enable it in Discord: Settings → BetterDiscord → Themes. Only Linux has been tested.

- `--no-snow` turns the snow off.
- A GIF stays animated. It uses more GPU and makes a bigger file; if Discord stutters, set `--snowy-blur` to `0px` in `theme.css` and build again.
- Colors and glass opacity are variables at the top of `theme.css`.

Discord's class names change over time, so parts of the theme can stop applying after an update. Client mods are against Discord's Terms of Service.

## Türkçe

Buzlu cam paneller, lacivert-ahududu geçişi, pembe ve neon mavi vurgular, kar efekti. Duvar kâğıdı depoda yok, çünkü çizim bana ait değil; kullandığım görseli [buradan indirebilirsiniz](https://wall.alphacoders.com/big.php?i=1300584). Sonra `python3 build.py <görsel>` çalıştırıp temayı BetterDiscord ayarlarından açın.
