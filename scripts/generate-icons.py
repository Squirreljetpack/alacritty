#!/usr/bin/env python3
"""Regenerate the app icon derivatives from `extra/logo/commandspace.png`.

The source art carries its own transparent border, so every derivative is built by cropping it to
the artwork's bounding box and then placing that square on a canvas at `--fill` of the side. The
crop makes the script idempotent: running it on its own output does not compound the padding.

Written: the padded logo PNGs, the macOS `.icns` of the bundle, and (with `--settings-dir`) the
icons of the settings app, which ships the same artwork. The 64px window and menu-bar icons are
full-bleed crops of the same art and are left alone.

    ./scripts/generate-icons.py [--fill 0.83] [--settings-dir DIR]
"""

import argparse
import io
import struct
from pathlib import Path

from PIL import Image

REPO_ROOT = Path(__file__).resolve().parent.parent
SOURCE = REPO_ROOT / "extra/logo/commandspace.png"
ICNS = REPO_ROOT / "extra/osx/CommandSpace.app/Contents/Resources/commandspace.icns"
DEFAULT_SETTINGS_DIR = Path.home() / "gh/_fzs/commandspace-settings"

# ICNS entry type -> pixel side. The legacy 16/32px RLE entries are not emitted: every supported
# macOS reads the PNG representations.
ICNS_TYPES = {
    "ic11": 32,
    "ic12": 64,
    "ic07": 128,
    "ic08": 256,
    "ic13": 256,
    "ic09": 512,
    "ic14": 512,
    "ic10": 1024,
}


def artwork(source: Path) -> Image.Image:
    image = Image.open(source).convert("RGBA")
    box = image.getbbox()
    if box is None:
        raise SystemExit(f"error: {source} is fully transparent")
    return image.crop(box)


def place(art: Image.Image, side: int, fill: float) -> Image.Image:
    canvas = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    edge = round(side * fill)
    canvas.alpha_composite(art.resize((edge, edge), Image.LANCZOS), ((side - edge) // 2, (side - edge) // 2))
    return canvas


def write_icns(path: Path, art: Image.Image, fill: float) -> None:
    payload = b""
    for kind, side in sorted(ICNS_TYPES.items(), key=lambda item: item[1]):
        buffer = io.BytesIO()
        place(art, side, fill).save(buffer, format="PNG", optimize=True)
        png = buffer.getvalue()
        payload += kind.encode("ascii") + struct.pack(">I", 8 + len(png)) + png
    path.write_bytes(b"icns" + struct.pack(">I", 8 + len(payload)) + payload)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--fill", type=float, default=0.83, help="artwork side as a fraction of the canvas (default: %(default)s)")
    parser.add_argument("--source", type=Path, default=SOURCE, help="source artwork (default: %(default)s)")
    parser.add_argument("--settings-dir", type=Path, default=DEFAULT_SETTINGS_DIR, help="settings app checkout (default: %(default)s)")
    args = parser.parse_args()

    art = artwork(args.source)

    logo = REPO_ROOT / "extra/logo"
    place(art, 2048, args.fill).save(logo / "commandspace.png")
    place(art, 512, args.fill).save(logo / "commandspace-512.png")
    write_icns(ICNS, art, args.fill)
    print(f"wrote {ICNS.relative_to(REPO_ROOT)} and {logo.relative_to(REPO_ROOT)}/*.png")

    icons = args.settings_dir / "src-tauri/icons"
    if not icons.is_dir():
        print(f"skipped settings app: {icons} does not exist")
        return
    place(art, 512, args.fill).save(icons / "icon.png")
    for name, side in {
        "32x32.png": 32,
        "64x64.png": 64,
        "128x128.png": 128,
        "128x128@2x.png": 256,
    }.items():
        place(art, side, args.fill).save(icons / name)
    write_icns(icons / "icon.icns", art, args.fill)
    print(f"wrote {icons}/*")


if __name__ == "__main__":
    main()
