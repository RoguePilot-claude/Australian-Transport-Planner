#!/usr/bin/env python3
"""Makes the Android files for the app icons listed in icons.txt.

Each icon has a folder here named by its id, holding two square layers of the same size,
108 dp across (at least 432 px; 1080 px is plenty):
  foreground.png  the picture and the ATP text, see-through around them; keep what matters
                  inside the middle 66 dp circle, since phones cut the icon to a circle,
                  squircle or rounded square of the middle 72 dp
  background.png  fills the whole square, no see-through
This writes, for each icon,
  ../res/mipmap-<density>/ic_mtp_<id>_fg.png and _bg.png   the layers at each density
  ../res/mipmap-anydpi-v26/ic_mtp_<id>.xml                  the adaptive icon
  <id>/preview.png                                          what Settings shows (192 px)
  ../ios/icons/<id>.png                                     the iPhone icon (1024 px, iOS rounds
                                                            the corners; build-ios.sh uses it)
Run it after adding or changing an icon:  python3 rust/android/icons/make_icons.py
Needs Python 3 with Pillow (pip install pillow).
"""
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent
RES = HERE.parent / "res"
IOS = HERE.parent / "ios" / "icons"
DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}
XML = """<?xml version="1.0" encoding="utf-8"?>
<!-- Made by icons/make_icons.py from icons/{id}/. -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@mipmap/ic_mtp_{id}_bg" />
    <foreground android:drawable="@mipmap/ic_mtp_{id}_fg" />
</adaptive-icon>
"""


def registry():
    """The (id, name) pairs in icons.txt, in order; the first is the default."""
    out = []
    for line in (HERE / "icons.txt").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        ident, _, name = (p.strip() for p in line.partition("|"))
        if not ident.replace("_", "").isalnum() or not ident.islower() or not name:
            raise SystemExit(f"icons.txt: bad line {line!r} (want: id | Name, id in a-z, 0-9 and _)")
        out.append((ident, name))
    return out


def main():
    for ident, name in registry():
        folder = HERE / ident
        fg = Image.open(folder / "foreground.png").convert("RGBA")
        bg = Image.open(folder / "background.png").convert("RGB")
        if fg.size != bg.size or fg.width != fg.height or fg.width < 432:
            raise SystemExit(f"{ident}: the layers must be the same square size, 432 px or more")
        for density, k in DENSITIES.items():
            size = round(108 * k)
            d = RES / f"mipmap-{density}"
            d.mkdir(parents=True, exist_ok=True)
            fg.resize((size, size), Image.LANCZOS).save(d / f"ic_mtp_{ident}_fg.png", optimize=True)
            bg.resize((size, size), Image.LANCZOS).save(d / f"ic_mtp_{ident}_bg.png", optimize=True)
        d = RES / "mipmap-anydpi-v26"
        d.mkdir(parents=True, exist_ok=True)
        (d / f"ic_mtp_{ident}.xml").write_text(XML.format(id=ident), encoding="utf-8")
        # The middle 72 dp, as a phone shows it before cutting it to its shape.
        whole = bg.convert("RGBA")
        whole.alpha_composite(fg)
        cut = (whole.width - whole.width * 72 // 108) // 2
        shown = whole.crop((cut, cut, whole.width - cut, whole.width - cut))
        shown.convert("RGB").resize((192, 192), Image.LANCZOS).save(folder / "preview.png", optimize=True)
        IOS.mkdir(parents=True, exist_ok=True)
        shown.convert("RGB").resize((1024, 1024), Image.LANCZOS).save(IOS / f"{ident}.png", optimize=True)
        print(f"{ident}: {name}")


if __name__ == "__main__":
    main()
