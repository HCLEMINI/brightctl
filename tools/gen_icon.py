"""Generate brightctl brand icon assets.

Usage: python tools/gen_icon.py
Outputs:
  assets/app-icon.png       (1024px source)
  assets/app-icon-256.png   (window icon)
  assets/app-icon-64.png    (title bar)
  assets/app-icon-32.rgba   (tray, raw straight RGBA)
  app.ico                   (multi-size executable icon)
"""
from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
ASSETS.mkdir(exist_ok=True)

S = 2048  # supersampled canvas


def lerp(a: tuple[int, int, int], b: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def rounded_mask(size: int, box: tuple[int, int, int, int], radius: int) -> Image.Image:
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m


def main() -> None:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    # Rounded plate with vertical dark-warm gradient.
    inset = 56
    box = (inset, inset, S - inset, S - inset)
    radius = 440
    mask = rounded_mask(S, box, radius)
    plate = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    pd = ImageDraw.Draw(plate)
    top, bottom = (45, 36, 29), (20, 17, 14)
    for y in range(inset, S - inset):
        t = (y - inset) / (S - 2 * inset)
        pd.line([(inset, y), (S - inset, y)], fill=lerp(top, bottom, t) + (255,))
    img.paste(plate, (0, 0), mask)

    # Inner hairline border.
    border = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(border).rounded_rectangle(
        (inset + 8, inset + 8, S - inset - 8, S - inset - 8),
        radius=radius - 8,
        outline=(255, 214, 152, 46),
        width=10,
    )
    img.alpha_composite(border)

    cx = cy = S // 2

    # Soft amber glow behind the sun.
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((cx - 760, cy - 760, cx + 760, cy + 760), fill=(255, 160, 48, 66))
    gd.ellipse((cx - 560, cy - 560, cx + 560, cy + 560), fill=(255, 182, 72, 88))
    glow = glow.filter(ImageFilter.GaussianBlur(150))
    glow.putalpha(Image.composite(glow.getchannel("A"), Image.new("L", (S, S), 0), mask))
    img.alpha_composite(glow)

    # Eight rounded rays.
    ray = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    rd = ImageDraw.Draw(ray)
    inner, outer, width = 570, 790, 126
    for i in range(8):
        ang = i * math.pi / 4 - math.pi / 2
        ux, uy = math.cos(ang), math.sin(ang)
        x0, y0 = cx + ux * inner, cy + uy * inner
        x1, y1 = cx + ux * outer, cy + uy * outer
        rd.line((x0, y0, x1, y1), fill=(255, 192, 84, 255), width=width)
        r = width / 2
        rd.ellipse((x0 - r, y0 - r, x0 + r, y0 + r), fill=(255, 192, 84, 255))
        rd.ellipse((x1 - r, y1 - r, x1 + r, y1 + r), fill=(255, 192, 84, 255))
    # Mask rays with plate so nothing leaks outside.
    ray.putalpha(Image.composite(ray.getchannel("A"), Image.new("L", (S, S), 0), mask))
    img.alpha_composite(ray)

    # Sun disc: concentric gradient circles, hot center -> deep amber edge.
    disc_r = 388
    disc = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    dd = ImageDraw.Draw(disc)
    steps = 128
    for i in range(steps, 0, -1):
        t = i / steps
        rr = disc_r * t
        if t < 0.62:
            col = lerp((255, 243, 184), (255, 205, 102), t / 0.62)
        else:
            col = lerp((255, 205, 102), (240, 132, 20), (t - 0.62) / 0.38)
        dd.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), fill=col + (255,))
    img.alpha_composite(disc)

    # Specular highlight on the upper-left of the disc.
    hi = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hi)
    hd.ellipse((cx - 250, cy - 286, cx - 44, cy - 92), fill=(255, 251, 226, 120))
    hi = hi.filter(ImageFilter.GaussianBlur(26))
    img.alpha_composite(hi)

    # Downsample and export.
    icon = img.resize((1024, 1024), Image.Resampling.LANCZOS)
    icon.save(ASSETS / "app-icon.png")
    icon.resize((256, 256), Image.Resampling.LANCZOS).save(ASSETS / "app-icon-256.png")
    icon.resize((64, 64), Image.Resampling.LANCZOS).save(ASSETS / "app-icon-64.png")
    rgba32 = icon.resize((32, 32), Image.Resampling.LANCZOS).tobytes()
    (ASSETS / "app-icon-32.rgba").write_bytes(rgba32)
    ico_path = ASSETS / "app.ico"
    icon.save(
        ico_path,
        format="ICO",
        sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    import shutil

    shutil.copy2(ico_path, ROOT / "app.ico")
    print("generated icon assets in", ASSETS)


if __name__ == "__main__":
    main()

