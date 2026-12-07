#!/usr/bin/env python3
"""theme.css içine duvar kâğıdını gömüp BetterDiscord tema klasörüne yazar.

Kullanım:  python3 build.py <görsel.png|jpg|webp|gif> [--no-snow] [-o çıktı.theme.css]

GIF olduğu gibi gömülür (hareketli kalır); diğerleri WebP'ye çevrilir (Pillow gerekir).
"""
import argparse
import base64
import io
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def themes_dir(platform: str = sys.platform, env=os.environ, home: Path = None) -> Path:
    """BetterDiscord'un bu işletim sistemindeki tema klasörü."""
    home = home or Path.home()
    if platform == "win32":
        base = Path(env.get("APPDATA") or home / "AppData" / "Roaming")
    elif platform == "darwin":
        base = home / "Library" / "Application Support"
    else:
        base = Path(env.get("XDG_CONFIG_HOME") or home / ".config")
    return base / "BetterDiscord" / "themes"


def data_uri(image: Path) -> str:
    if image.suffix.lower() == ".gif":
        mime, data = "image/gif", image.read_bytes()
    else:
        from PIL import Image

        with Image.open(image) as picture:
            picture = picture.convert("RGB")
            picture.thumbnail((2560, 1440))
            buffer = io.BytesIO()
            picture.save(buffer, "WEBP", quality=88)
        mime, data = "image/webp", buffer.getvalue()
    return f"data:{mime};base64,{base64.b64encode(data).decode('ascii')}"


def build(css: str, uri: str, snow: bool) -> str:
    if not snow:
        css = re.sub(r"/\* snow:start \*/.*?/\* snow:end \*/\n?", "", css, flags=re.S)
    assert css.count("__WALLPAPER__") == 1
    return css.replace("__WALLPAPER__", uri)


def main() -> None:
    # Eski Windows konsolları Türkçe harflerde çökmesin.
    sys.stdout.reconfigure(errors="replace")
    sys.stderr.reconfigure(errors="replace")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--no-snow", action="store_true")
    parser.add_argument("-o", "--output", type=Path)
    args = parser.parse_args()
    if args.output is None:
        folder = themes_dir()
        if not folder.is_dir():
            sys.exit(f"tema klasörü yok: {folder}\nÖnce BetterDiscord'u kur ya da -o ile bir yol ver.")
        args.output = folder / "SnowyGlass.theme.css"

    uri = data_uri(args.image)
    css = (HERE / "theme.css").read_text(encoding="utf-8")
    args.output.write_text(build(css, uri, not args.no_snow), encoding="utf-8")
    size = args.output.stat().st_size / 1e6
    print(f"yazıldı: {args.output} ({size:.1f} MB)")
    if size > 15:
        print("uyarı: dosya büyük, Discord yavaşlayabilir; daha küçük bir GIF dene.")


if __name__ == "__main__":
    main()
