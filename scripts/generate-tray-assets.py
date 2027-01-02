#!/usr/bin/env python3
"""Render the tray SVGs as StatusNotifier ARGB pixmaps."""

import argparse
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET


ASSETS = Path(__file__).resolve().parents[1] / "assets" / "tray"
SIZES = (18, 32, 48)
SVG_NAMESPACE = "http://www.w3.org/2000/svg"


def render(source, size):
    svg = ET.parse(source).getroot()
    svg.set("width", str(size))
    svg.set("height", str(size))
    pixels = subprocess.check_output(
        ["magick", "-background", "none", "RSVG:-", "-alpha", "on", "-depth", "8", "RGBA:-"],
        input=ET.tostring(svg),
    )
    if len(pixels) != size * size * 4:
        raise SystemExit(f"Unexpected raster size for {source.name} at {size}px")

    # The tray uses white glyphs with straight alpha, including on transparent pixels.
    argb = bytearray(b"\xff" * len(pixels))
    argb[::4] = pixels[3::4]
    return argb


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    ET.register_namespace("", SVG_NAMESPACE)

    stale = []
    for name in ("bell", "bell-muted"):
        source = ASSETS / f"{name}.svg"
        for size in SIZES:
            output = ASSETS / f"{name}-{size}.argb"
            pixels = render(source, size)
            if args.check:
                if not output.is_file() or output.read_bytes() != pixels:
                    stale.append(output.name)
            else:
                output.write_bytes(pixels)
    if stale:
        raise SystemExit("Tray pixmaps need regeneration: " + ", ".join(stale))


if __name__ == "__main__":
    main()
