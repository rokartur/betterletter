#!/usr/bin/env python3
"""Paints Icon/AppIcon.icon in every look of the Dock icon and writes the pictures to assets/dock. A new look also needs
its line in src/ui/icons.rs and its name in locales/app.json. Needs Xcode with Icon Composer 2, and ImageMagick."""
import json
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
XCODE = subprocess.run(["xcode-select", "-p"], capture_output=True, text=True, check=True).stdout.strip()
ICTOOL = f"{XCODE}/../Applications/Icon Composer.app/Contents/Executables/ictool"
SRGB = "/System/Library/ColorSync/Profiles/sRGB Profile.icc"

DARK, WHITE, PAPER = ("#2E2E38", "#101014"), ("#FFFFFF", "#DCDCE6"), ("#FFFFFF", "#DEDEE6")
CANDY = ("#9B7BFF", "#5B35F0"), ("#FFC24A", "#FF7A1A"), ("#FF7AA2", "#EE2E6B")
SUNSET = ("#FFE04A", "#FF9A0A"), ("#FFA24A", "#FF2D55"), ("#FF6FB0", "#A92BE0")
AURORA = ("#A5F7B0", "#0FCF9B"), ("#5CE6F2", "#1387FF"), ("#8EA2FF", "#5A34F0")
# Clear glass is lost on a light tile.
ON_DARK, ON_LIGHT = (0.34, 0.6), (0.55, 0.3)

# The tile, the left, middle and right letter, each from its top colour to its bottom one; the glass, its opacity and
# translucency.
LOOKS = {
    "candy": (DARK, *CANDY, "#FFFFFF", *ON_DARK),
    "sunset": (DARK, *SUNSET, "#FFFFFF", *ON_DARK),
    "aurora": (DARK, *AURORA, "#FFFFFF", *ON_DARK),
    "ember": (DARK, PAPER, ("#FFAA3D", "#FF2D2D"), PAPER, "#FFFFFF", *ON_DARK),
    "plum": (("#5B1F45", "#230A20"), *SUNSET, "#FFC9B0", *ON_DARK),
    "ocean": (("#0F4A5E", "#06202E"), *AURORA, "#B8DCFF", *ON_DARK),
    "meadow": (("#1F4A34", "#0A2118"), ("#F4F48A", "#C9D422"), ("#B6EE6A", "#3DAE3A"), ("#5FD9A0", "#0B8A6A"), "#D8FFD0", *ON_DARK),
    "tangerine": (("#FF7A3D", "#E0301E"), PAPER, ("#3A3A44", "#121216"), PAPER, "#FFFFFF", 0.45, 0.4),
    "sorbet": (WHITE, *CANDY, "#FFFFFF", *ON_LIGHT),
    "glacier": (("#F8FDFF", "#D6E6F0"), *AURORA, "#FFFFFF", *ON_LIGHT),
    "clay": (("#FFFBF3", "#EFE4D2"), ("#FFC97A", "#F08A24"), ("#FF8A66", "#DB3B25"), ("#B54A74", "#6A1B45"), "#FFFFFF", *ON_LIGHT),
    "raspberry": (("#FFF6F8", "#F6DCE4"), ("#FFB3C7", "#FF6E93"), ("#FF6B8B", "#D9164F"), ("#C77BFF", "#7A2BE0"), "#FFFFFF", *ON_LIGHT),
    "ink": (("#26272A", "#08080A"), ("#4C4D52", "#2B2C30"), ("#717278", "#404146"), ("#3C3D42", "#212226"), "#FFFFFF", 0.14, 0.6),
    "graphite": (("#3B3C40", "#1C1C1F"), ("#A7A8AE", "#727379"), ("#FFFFFF", "#D6D7DB"), ("#7F8086", "#505156"), "#FFFFFF", *ON_DARK),
    "steel": (("#8E8F94", "#5E5F64"), ("#D7D8DB", "#ACADB2"), ("#FFFFFF", "#E4E5E8"), ("#BBBCC0", "#8D8E93"), "#FFFFFF", 0.4, 0.4),
    "silver": (("#DEDFE2", "#ABACB1"), PAPER, ("#4C4D52", "#1F1F22"), PAPER, "#FFFFFF", 0.5, 0.35),
    "fog": (("#F1F1F3", "#CFD0D4"), ("#FFFFFF", "#F3F3F5"), ("#FFFFFF", "#E9EAEC"), ("#FFFFFF", "#F3F3F5"), "#FFFFFF", 0.45, 0.3),
    "snow": (("#FFFFFF", "#EFEFF1"), ("#DFE0E3", "#C2C3C8"), ("#FFFFFF", "#EFEFF1"), ("#CBCCD0", "#A9AAAF"), "#FFFFFF", *ON_LIGHT),
    "linen": (("#FFFDF8", "#EFE8DA"), ("#E8DFCC", "#CABD9F"), ("#FFFFFF", "#F5EFE2"), ("#D3C7AF", "#AE9F80"), "#FFFFFF", *ON_LIGHT),
    "newsprint": (("#FFFFFF", "#E7E7EA"), ("#B7B8BC", "#8A8B90"), ("#3E3F44", "#111113"), ("#919297", "#636468"), "#FFFFFF", *ON_LIGHT),
}


def recolor(svg, *colors):
    """Puts these colours in place of those in the file, in their order there."""
    rest = iter(colors)
    svg.write_text(re.sub("#[0-9A-F]{6}", lambda _: next(rest), svg.read_text()))


def srgb(color):
    return "srgb:" + ",".join(f"{int(color[at:at + 2], 16) / 255:.5f}" for at in (1, 3, 5)) + ",1.00000"


def paint(icon, tile, left, middle, right, glass, opacity, translucency):
    assets = icon / "Assets"
    recolor(assets / "left.svg", *left)
    recolor(assets / "middle.svg", *middle)
    recolor(assets / "right.svg", *right)
    recolor(assets / "pocket.svg", glass)
    look = json.loads((icon / "icon.json").read_text())
    look["fill"]["linear-gradient"] = [srgb(color) for color in tile]
    pocket = look["groups"][0]
    pocket["layers"][0]["opacity"] = opacity
    pocket["translucency"]["value"] = translucency
    (icon / "icon.json").write_text(json.dumps(look))


def draw(icon, picture):
    render = icon.with_suffix(".png")
    subprocess.run([ICTOOL, icon, "--export-image", "--output-file", render, "--platform", "macOS", "--rendition", "Default", "--width", "206", "--height", "206", "--scale", "1"], check=True, stdout=subprocess.DEVNULL)
    # The size and the shadow macOS 27 gives a bundle's own icon in 256 px, so that a change of looks does not move it.
    alpha = ["(", "-clone", "0", "-background", "black", "-shadow", "25x4.5+0+3", "-clone", "0", "-background", "none", "-layers", "merge", "-crop", "256x256+0+0", "+repage", "-alpha", "extract", ")"]
    # The tile's colour goes a pixel past its edge: GPUI scales colours without their alpha, and black next to a light tile
    # would draw a dark line around it.
    colors = ["(", "-clone", "0", "-blur", "1x0.5", "-channel", "A", "-threshold", "0", "+channel", "-clone", "0", "-background", "black", "-layers", "flatten", ")"]
    subprocess.run(["magick", render, "-profile", SRGB, "-strip", "-background", "none", "-gravity", "center", "-extent", "256x256", "-gravity", "none", *colors, *alpha, "-delete", "0", "-alpha", "off", "-compose", "CopyAlpha", "-composite", "-quality", "90", picture], check=True)


for name, look in LOOKS.items():
    with tempfile.TemporaryDirectory() as folder:
        icon = Path(folder) / "AppIcon.icon"
        shutil.copytree(ROOT / "Icon/AppIcon.icon", icon)
        paint(icon, *look)
        draw(icon, ROOT / f"assets/dock/{name}.webp")
