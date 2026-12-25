"""Draws the NSIS header and sidebar bitmaps from the MuteScroll logo (ULTRAPLAN 6.10).

Output (24-bit BMP, committed, so release builds never need this script):
  installer/art/header-{100,150,200}.bmp   150x57, 225x86, 300x114
  installer/art/sidebar-{100,150,200}.bmp  164x314, 246x471, 328x628
  installer/art/header.bmp, sidebar.bmp     copies of the 100% files (tauri.conf.json)

Each size is drawn at 4x and reduced with Lanczos, so the 150% and 200% files
are drawn for their size and stay sharp; hooks.nsh picks one by window DPI.

Usage (from apps/desktop):  python -I scripts/release/make-installer-art.py
Needs Pillow and the Windows Palatino Linotype font (C:\\Windows\\Fonts\\pala.ttf).
"""

from __future__ import annotations

import os
import shutil
import sys

from PIL import Image, ImageDraw, ImageFont

STAGE = (0x10, 0x0E, 0x0C)  # dark stage behind the mark
TILE = (0x1D, 0x1B, 0x16)  # logo tile (#1d1b16)
PAPER = (0xF6, 0xF2, 0xEA)  # logo bars (#f6f2ea)
ACCENT = (0xFF, 0x8A, 0x5C)  # logo middle bar (#ff8a5c)
SUPERSAMPLE = 4
FONT_DIR = os.path.join(os.environ.get("WINDIR", r"C:\Windows"), "Fonts")
SERIF = os.path.join(FONT_DIR, "pala.ttf")


def blend(fg: tuple[int, int, int], bg: tuple[int, int, int], alpha: float) -> tuple[int, int, int]:
    return tuple(round(f * alpha + b * (1 - alpha)) for f, b in zip(fg, bg))  # type: ignore[return-value]


def draw_mark(draw: ImageDraw.ImageDraw, x: float, y: float, size: float) -> None:
    """The three-bar logo from apps/web/src/app/icon.svg (viewBox 64)."""
    u = size / 64.0
    draw.rounded_rectangle((x, y, x + 64 * u, y + 64 * u), radius=14 * u, fill=TILE)
    bars = ((12, 16, 40, PAPER), (12, 29, 26, ACCENT), (12, 42, 34, blend(PAPER, TILE, 0.55)))
    for bx, by, bw, color in bars:
        draw.rounded_rectangle(
            (x + bx * u, y + by * u, x + (bx + bw) * u, y + (by + 6) * u), radius=3 * u, fill=color
        )


def render(width: int, height: int, scale: float, painter) -> Image.Image:
    """Paints in 100% design units times `k` on a 4x canvas, then reduces it."""
    big = Image.new("RGB", (width * SUPERSAMPLE, height * SUPERSAMPLE), STAGE)
    painter(ImageDraw.Draw(big), SUPERSAMPLE * scale)
    return big.resize((width, height), Image.Resampling.LANCZOS)


def header(scale: float) -> Image.Image:
    width, height = round(150 * scale), round(57 * scale)

    def paint(draw: ImageDraw.ImageDraw, k: float) -> None:
        draw_mark(draw, 9 * k, 10.5 * k, 36 * k)
        name = ImageFont.truetype(SERIF, round(15.5 * k))
        sub = ImageFont.truetype(SERIF, round(11.5 * k))
        draw.text((53 * k, 27.5 * k), "MuteScroll", font=name, fill=PAPER, anchor="ls")
        draw.text((53.5 * k, 43 * k), "Desktop", font=sub, fill=ACCENT, anchor="ls")

    return render(width, height, scale, paint)


def sidebar(scale: float) -> Image.Image:
    width, height = round(164 * scale), round(314 * scale)

    def paint(draw: ImageDraw.ImageDraw, k: float) -> None:
        draw_mark(draw, 46 * k, 70 * k, 72 * k)
        name = ImageFont.truetype(SERIF, round(23 * k))
        sub = ImageFont.truetype(SERIF, round(16 * k))
        draw.text((82 * k, 182 * k), "MuteScroll", font=name, fill=PAPER, anchor="ms")
        draw.text((82 * k, 206 * k), "Desktop", font=sub, fill=ACCENT, anchor="ms")
        draw.rectangle((70 * k, 222 * k, 94 * k, 223.5 * k), fill=blend(ACCENT, STAGE, 0.6))

    return render(width, height, scale, paint)


def main() -> int:
    here = os.path.dirname(os.path.abspath(__file__))
    out = os.path.normpath(os.path.join(here, "..", "..", "installer", "art"))
    if not os.path.isfile(SERIF):
        print(f"missing font {SERIF}", file=sys.stderr)
        return 1
    os.makedirs(out, exist_ok=True)
    for pct, scale in ((100, 1.0), (150, 1.5), (200, 2.0)):
        header(scale).save(os.path.join(out, f"header-{pct}.bmp"), format="BMP")
        sidebar(scale).save(os.path.join(out, f"sidebar-{pct}.bmp"), format="BMP")
    shutil.copyfile(os.path.join(out, "header-100.bmp"), os.path.join(out, "header.bmp"))
    shutil.copyfile(os.path.join(out, "sidebar-100.bmp"), os.path.join(out, "sidebar.bmp"))
    print(f"wrote installer art to {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
