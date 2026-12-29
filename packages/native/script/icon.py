"""Draws the BanyanCode app icon: a pixel banyan on a dark rounded square.

Run from the packages/native directory:

    python script/icon.py

Writes icon.ico, icon.png, icon-1024.png and icon.icns into
crates/app/assets, where build.rs and the packaging script pick them up.
The artwork is drawn here from the pixel map below; nothing is read from
elsewhere in the repository.
"""

from pathlib import Path

from PIL import Image, ImageDraw

# The 16 x 16 pixel banyan. L light leaf, M mid leaf, D dark leaf, W wood,
# w dark wood, G grass, g dark grass, S soil, . transparent.
PIXELS = [
    "................",
    "................",
    ".....LLLLLL.....",
    "...LLLLLMLLLL...",
    "..LLMLLLLLLMLL..",
    ".LMMLLMMLLMMLLM.",
    ".MMMMMMMMMMMMMM.",
    ".DMMDMMDDMMDMMD.",
    "..DDDDDWWDDDDD..",
    "..W..w.WW.w..W..",
    "..W..w.WW.w..W..",
    "..W..w.WW.w..W..",
    "..W.wwWWWWww.W..",
    ".GGGGGGGGGGGGGG.",
    "..gggggggggggg..",
    "....SSSSSSSS....",
]

COLORS = {
    "L": "#7be04f",
    "M": "#22b14c",
    "D": "#13803f",
    "W": "#a8642f",
    "w": "#7b4724",
    "G": "#6fd24a",
    "g": "#2fa548",
    "S": "#6b4226",
}

BACKGROUND = "#181818"
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
ICNS_SIZES = [(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)]
ASSETS = Path(__file__).resolve().parent.parent / "crates" / "app" / "assets"


def render(size: int) -> Image.Image:
    """The icon at `size` pixels: dark tile, then the pixel tree on top."""
    block = max(1, (size if size < 64 else int(size * 0.88)) // 16)
    supersampled = Image.new("RGBA", (size * 4, size * 4), (0, 0, 0, 0))
    draw = ImageDraw.Draw(supersampled)
    draw.rounded_rectangle(
        (0, 0, size * 4 - 1, size * 4 - 1),
        radius=int(size * 4 * 0.16),
        fill=BACKGROUND,
    )
    image = supersampled.resize((size, size), Image.LANCZOS)

    draw = ImageDraw.Draw(image)
    offset = (size - 16 * block) // 2
    for y, row in enumerate(PIXELS):
        for x, mark in enumerate(row):
            if mark != ".":
                left = offset + x * block
                top = offset + y * block
                draw.rectangle((left, top, left + block - 1, top + block - 1), fill=COLORS[mark])
    return image


def icon(size: int) -> Image.Image:
    """The tree at any size; odd small sizes are scaled down from a render."""
    if size < 64 and size % 16:
        if size == 24:
            return render(48).resize((24, 24), Image.BOX)
        return render(480).resize((size, size), Image.LANCZOS)
    return render(size)


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    images = [icon(size) for size in ICO_SIZES]
    images[-1].save(
        ASSETS / "icon.ico",
        sizes=[(size, size) for size in ICO_SIZES],
        append_images=images[:-1],
    )
    icon(512).save(ASSETS / "icon.png")
    largest = icon(1024)
    largest.save(ASSETS / "icon-1024.png")
    largest.save(ASSETS / "icon.icns", sizes=ICNS_SIZES)
    print(f"wrote icon.ico, icon.png, icon-1024.png and icon.icns to {ASSETS}")


if __name__ == "__main__":
    main()
