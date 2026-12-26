#!/usr/bin/env python3
"""Generate the tiny PNG assets used by the Ashlar Plymouth boot theme."""

from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]
THEME_DIR = ROOT / "archiso-profile/airootfs/usr/share/plymouth/themes/ashlar"
PREVIEW_PATH = Path("/opt/cursor/artifacts/ashlar-boot-splash-preview.png")

# Official Ashlar running-bond emblem colors.
STONE_LIGHT = (244, 239, 230, 255)
STONE_MID = (205, 190, 171, 255)
STONE_DARK = (182, 166, 143, 255)
STONE_WARM = (231, 220, 206, 255)
BG = (0, 31, 51, 255)  # #001f33
WORDMARK = (232, 226, 214, 230)
DOT = (214, 232, 245, 255)


def _font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for path in (
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/croscore/Arimo-Regular.ttf",
    ):
        if Path(path).is_file():
            return ImageFont.truetype(path, size=size)
    return ImageFont.load_default()


def draw_logo(size: int = 160) -> Image.Image:
    """Render the Ashlar dressed-stone emblem on a transparent canvas."""
    scale = 8
    canvas = size * scale
    img = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Map the official 68x68 emblem (viewBox origin 20,20) into the canvas.
    pad = int(canvas * 0.08)
    inner = canvas - 2 * pad
    unit = inner / 68.0

    def box(x: float, y: float, w: float, h: float) -> tuple[int, int, int, int]:
        x0 = pad + (x - 20) * unit
        y0 = pad + (y - 20) * unit
        return (int(x0), int(y0), int(x0 + w * unit), int(y0 + h * unit))

    radius = max(2, int(2.2 * unit))
    stones = (
        (26, 26, 34, 28, STONE_LIGHT),
        (64, 26, 18, 28, STONE_MID),
        (26, 58, 16, 24, STONE_DARK),
        (46, 58, 36, 24, STONE_WARM),
    )
    for x, y, w, h, color in stones:
        draw.rounded_rectangle(box(x, y, w, h), radius=radius, fill=color)
        x0, y0, x1, y1 = box(x, y, w, h)
        highlight_h = max(2, int(2.2 * unit))
        draw.rectangle((x0, y0, x1, y0 + highlight_h), fill=(255, 255, 255, 90))
        shadow_h = max(2, int(2.2 * unit))
        draw.rectangle((x0, y1 - shadow_h, x1, y1), fill=(0, 0, 0, 50))

    return img.resize((size, size), Image.Resampling.LANCZOS)


def draw_wordmark() -> Image.Image:
    font = _font(28)
    text = "Ashlar"
    dummy = Image.new("RGBA", (1, 1))
    bbox = ImageDraw.Draw(dummy).textbbox((0, 0), text, font=font)
    width = bbox[2] - bbox[0] + 8
    height = bbox[3] - bbox[1] + 8
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    ImageDraw.Draw(img).text((4 - bbox[0], 4 - bbox[1]), text, font=font, fill=WORDMARK)
    return img


def draw_dot(size: int = 10) -> Image.Image:
    scale = 8
    img = Image.new("RGBA", (size * scale, size * scale), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)
    inset = scale
    draw.ellipse((inset, inset, size * scale - inset, size * scale - inset), fill=DOT)
    return img.resize((size, size), Image.Resampling.LANCZOS)


def write_preview(logo: Image.Image, wordmark: Image.Image, dot: Image.Image) -> None:
    width, height = 1920, 1280
    preview = Image.new("RGB", (width, height), BG[:3])
    lx = (width - logo.width) // 2
    ly = height // 2 - logo.height // 2 - 36
    preview.paste(logo, (lx, ly), logo)
    wx = (width - wordmark.width) // 2
    wy = ly + logo.height + 18
    preview.paste(wordmark, (wx, wy), wordmark)
    gap = 18
    total = dot.width * 3 + gap * 2
    dx = (width - total) // 2
    dy = wy + wordmark.height + 28
    for i, opacity in enumerate((1.0, 0.45, 0.22)):
        faded = dot.copy()
        alpha = faded.split()[-1].point(lambda p, o=opacity: int(p * o))
        faded.putalpha(alpha)
        preview.paste(faded, (dx + i * (dot.width + gap), dy), faded)
    PREVIEW_PATH.parent.mkdir(parents=True, exist_ok=True)
    preview.save(PREVIEW_PATH, optimize=True)


def main() -> None:
    THEME_DIR.mkdir(parents=True, exist_ok=True)
    logo = draw_logo()
    wordmark = draw_wordmark()
    dot = draw_dot()
    logo.save(THEME_DIR / "logo.png", optimize=True)
    wordmark.save(THEME_DIR / "wordmark.png", optimize=True)
    dot.save(THEME_DIR / "dot.png", optimize=True)
    write_preview(logo, wordmark, dot)
    for name in ("logo.png", "wordmark.png", "dot.png"):
        path = THEME_DIR / name
        print(f"{path.relative_to(ROOT)}  {path.stat().st_size} bytes")
    print(f"preview  {PREVIEW_PATH}  {PREVIEW_PATH.stat().st_size} bytes")


if __name__ == "__main__":
    main()
