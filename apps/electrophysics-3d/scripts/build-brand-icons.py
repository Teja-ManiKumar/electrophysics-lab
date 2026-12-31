"""Deterministic brand icon mastering pipeline for Electrophysics Lab.

Reads apps/electrophysics-3d/assets/brand/logo-source.png, tightly crops the
dark microchip and glowing waveform core (stripping the soft outer fog/border),
frames it inside an Obsidian Precision squircle (#0B0D11 with a subtle 1px
silver/graphite rim on a transparent canvas), and emits all desktop/web icons.

Usage:
    py -3 apps/electrophysics-3d/scripts/build-brand-icons.py
"""

from __future__ import annotations

import io
import math
import struct
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageEnhance, ImageFilter

APP_ROOT = Path(__file__).resolve().parent.parent
SOURCE_PATH = APP_ROOT / "assets" / "brand" / "logo-source.png"
TAURI_ICONS_DIR = APP_ROOT / "src-tauri" / "icons"
WEB_LOGO_PATH = APP_ROOT / "src" / "assets" / "ep-logo.png"
FAVICON_PATH = APP_ROOT / "public" / "favicon.png"

OBSIDIAN_BG = (11, 13, 17, 255)  # #0B0D11
RIM_COLOR = (203, 213, 225, 68)  # subtle silver/graphite 1px rim
INNER_SHADOW_COLOR = (0, 0, 0, 120)
SUPERSAMPLE = 1024
CORNER_RATIO = 0.22
INSET_RATIO = 0.03


def compute_tight_chip_box(source: Image.Image) -> tuple[int, int, int, int]:
    """Locate the opaque microchip + glowing trace core without outer haze."""
    rgba = source.convert("RGBA")
    width, height = rgba.size
    alpha = rgba.getchannel("A")

    # Threshold at high opacity so misty outer fringe is excluded cleanly.
    core_mask = alpha.point(lambda a: 255 if a >= 235 else 0)
    bbox = core_mask.getbbox()
    if bbox is None:
        return (0, 0, width, height)

    x0, y0, x1, y1 = bbox
    cx = (x0 + x1) * 0.5
    cy = (y0 + y1) * 0.5

    # Crop slightly tighter than the full outer PCB skirt so the hero microchip
    # and glowing waveform stay bold and legible down to 16px/32px taskbar sizes.
    span = min(x1 - x0, y1 - y0) * 0.80
    half = span * 0.5

    left = max(0, int(round(cx - half)))
    top = max(0, int(round(cy - half)))
    right = min(width, int(round(cx + half)))
    bottom = min(height, int(round(cy + half)))
    return (left, top, right, bottom)


def make_squircle_mask(size: int, margin: int, radius: int) -> Image.Image:
    mask = Image.new("L", (size, size), 0)
    draw = ImageDraw.Draw(mask)
    draw.rounded_rectangle(
        (margin, margin, size - margin - 1, size - margin - 1),
        radius=radius,
        fill=255,
    )
    return mask


def make_radial_vignette(size: int, inner_r: float = 0.56, outer_r: float = 0.98) -> Image.Image:
    """Smooth radial alpha mask so chip edges melt seamlessly into #0B0D11."""
    scale = 256
    low = Image.new("L", (scale, scale), 255)
    px = low.load()
    half = (scale - 1) * 0.5
    span = max(1e-6, outer_r - inner_r)
    for y in range(scale):
        dy = (y - half) / half
        for x in range(scale):
            dx = (x - half) / half
            dist = math.hypot(dx, dy)
            if dist <= inner_r:
                val = 255
            elif dist >= outer_r:
                val = 0
            else:
                t = (dist - inner_r) / span
                # Smoothstep falloff eliminates hard edges and misty fringe.
                val = int(round(255 * (1.0 - (t * t * (3.0 - 2.0 * t)))))
            px[x, y] = val
    return low.resize((size, size), Image.Resampling.BICUBIC)


def master_icon(source: Image.Image, canvas_size: int = SUPERSAMPLE) -> Image.Image:
    rgba = source.convert("RGBA")
    crop_box = compute_tight_chip_box(rgba)
    cropped = rgba.crop(crop_box)

    # Flatten onto obsidian void first so semi-transparent misty pixels become dark, never white.
    dark_base = Image.new("RGBA", cropped.size, OBSIDIAN_BG)
    composited = Image.alpha_composite(dark_base, cropped)

    # Gentle crispness and contrast lift for small desktop/titlebar sizes.
    composited = ImageEnhance.Contrast(composited).enhance(1.12)
    composited = ImageEnhance.Brightness(composited).enhance(1.06)
    composited = composited.filter(ImageFilter.UnsharpMask(radius=1.4, percent=70, threshold=4))

    margin = int(round(canvas_size * INSET_RATIO))
    inner_size = canvas_size - 2 * margin
    radius = int(round(inner_size * CORNER_RATIO))

    resized = composited.resize((inner_size, inner_size), Image.Resampling.LANCZOS)

    # Feather the artwork smoothly into the dark obsidian squircle fill.
    vignette = make_radial_vignette(inner_size, inner_r=0.58, outer_r=1.00)
    artwork = Image.new("RGBA", (inner_size, inner_size), OBSIDIAN_BG)
    artwork.paste(resized, (0, 0), mask=vignette)

    squircle_mask = make_squircle_mask(canvas_size, margin, radius)

    canvas = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
    fill = Image.new("RGBA", (canvas_size, canvas_size), OBSIDIAN_BG)
    fill.paste(artwork, (margin, margin))
    canvas.paste(fill, (0, 0), mask=squircle_mask)

    # Subtle cyan-tinted ambient core sheen? No — keep authentic monochrome glowing chip,
    # framed with a crisp 1px-equivalent silver/graphite rim around the squircle.
    rim_layer = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
    rim_draw = ImageDraw.Draw(rim_layer)
    rim_width = max(2, int(round(canvas_size / 180)))
    rim_draw.rounded_rectangle(
        (
            margin + rim_width // 2,
            margin + rim_width // 2,
            canvas_size - margin - 1 - rim_width // 2,
            canvas_size - margin - 1 - rim_width // 2,
        ),
        radius=max(1, radius - rim_width // 2),
        outline=RIM_COLOR,
        width=rim_width,
    )
    # Faint inner edge darkening to seat the rim cleanly on dark and light taskbars.
    inner_mask = make_squircle_mask(canvas_size, margin + rim_width, max(1, radius - rim_width))
    shadow_edge = ImageChops.subtract(squircle_mask, inner_mask)
    shadow_layer = Image.new("RGBA", (canvas_size, canvas_size), INNER_SHADOW_COLOR)
    canvas = Image.alpha_composite(canvas, Image.composite(shadow_layer, Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0)), shadow_edge))
    canvas = Image.alpha_composite(canvas, rim_layer)
    return canvas


def encode_png(image: Image.Image) -> bytes:
    buf = io.BytesIO()
    image.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def render_size(master: Image.Image, size: int) -> Image.Image:
    out = master.resize((size, size), Image.Resampling.LANCZOS)
    if size <= 64:
        # Mild sharpening preserves the glowing waveform silhouette at taskbar scale.
        rgb = out.convert("RGB").filter(ImageFilter.UnsharpMask(radius=0.8, percent=45, threshold=6))
        rgb.putalpha(out.getchannel("A"))
        return rgb
    return out


def encode_ico(master: Image.Image, sizes: list[int]) -> bytes:
    """Write a multi-size Windows ICO (32bpp BI_RGB BMP <= 64px, PNG >= 128px)."""
    blobs: list[tuple[int, bytes]] = []
    for size in sizes:
        img = render_size(master, size)
        if size >= 128:
            blobs.append((size, encode_png(img)))
            continue

        rgba = img.tobytes()
        # Classic bottom-up BGRA XOR bitmap.
        xor = bytearray(size * size * 4)
        for y in range(size):
            src_y = size - 1 - y
            for x in range(size):
                s = (src_y * size + x) * 4
                d = (y * size + x) * 4
                xor[d] = rgba[s + 2]
                xor[d + 1] = rgba[s + 1]
                xor[d + 2] = rgba[s]
                xor[d + 3] = rgba[s + 3]

        and_row = ((size + 31) // 32) * 4
        and_mask = bytes(and_row * size)
        header = struct.pack(
            "<IIIHHIIIIII",
            40,  # biSize
            size,  # biWidth
            size * 2,  # biHeight (XOR + AND)
            1,  # biPlanes
            32,  # biBitCount
            0,  # BI_RGB
            len(xor) + len(and_mask),  # biSizeImage
            0,
            0,
            0,
            0,
        )
        blobs.append((size, header + bytes(xor) + and_mask))

    out = bytearray(struct.pack("<HHH", 0, 1, len(blobs)))
    offset = 6 + 16 * len(blobs)
    for size, data in blobs:
        dim = 0 if size == 256 else size
        out.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        offset += len(data)
    for _, data in blobs:
        out.extend(data)
    return bytes(out)


def main() -> None:
    if not SOURCE_PATH.is_file():
        raise FileNotFoundError(f"Missing brand source image: {SOURCE_PATH}")

    source = Image.open(SOURCE_PATH)
    master = master_icon(source, SUPERSAMPLE)

    TAURI_ICONS_DIR.mkdir(parents=True, exist_ok=True)
    WEB_LOGO_PATH.parent.mkdir(parents=True, exist_ok=True)
    FAVICON_PATH.parent.mkdir(parents=True, exist_ok=True)

    outputs: list[tuple[Path, bytes]] = [
        (TAURI_ICONS_DIR / "32x32.png", encode_png(render_size(master, 32))),
        (TAURI_ICONS_DIR / "128x128.png", encode_png(render_size(master, 128))),
        (TAURI_ICONS_DIR / "128x128@2x.png", encode_png(render_size(master, 256))),
        (TAURI_ICONS_DIR / "icon.ico", encode_ico(master, [16, 24, 32, 48, 64, 128, 256])),
        (WEB_LOGO_PATH, encode_png(render_size(master, 256))),
        (FAVICON_PATH, encode_png(render_size(master, 64))),
    ]

    for path, data in outputs:
        path.write_bytes(data)
        print(f"wrote {path.relative_to(APP_ROOT)} ({len(data)} bytes)")

    icns_path = TAURI_ICONS_DIR / "icon.icns"
    master.save(icns_path, format="ICNS", sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)])
    print(f"wrote {icns_path.relative_to(APP_ROOT)} ({icns_path.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
