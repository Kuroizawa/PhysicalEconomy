#!/usr/bin/env python3
"""Draws the placeholder textures and packs them. Needs nothing but Python 3.

    python build.py            -> java/ and physicaleconomy-java.zip, prints the SHA-1

Textures that already exist in java/ are kept, so your own art survives. Use --redraw to start over.
"""
import hashlib
import json
import struct
import sys
import zipfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE / "java"
NAMESPACE = "physicaleconomy"
SIZE = 32
FIRST_FORMAT, LAST_FORMAT = 46, 104  # Java 1.21.4 to 26.4
DIGITS = {"0": "111101101101111", "1": "010110010010111"}


def png(pixels):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\0" + b"".join(bytes(pixel) for pixel in row) for row in pixels)
    header = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def color(value):
    return (value >> 16, value >> 8 & 255, value & 255, 255)


def blank():
    return [[(0, 0, 0, 0)] * SIZE for _ in range(SIZE)]


def rect(image, x0, y0, x1, y1, value):
    for y in range(y0, y1 + 1):
        for x in range(x0, x1 + 1):
            image[y][x] = color(value)


def number(image, text, x, y, value):
    for index, digit in enumerate(text):
        for bit, on in enumerate(DIGITS[digit]):
            if on == "1":
                image[y + bit // 3][x + index * 4 + bit % 3] = color(value)


def coin():
    image = blank()
    for y in range(SIZE):
        for x in range(SIZE):
            dx, dy = x - 15.5, y - 15.5
            distance = (dx * dx + dy * dy) ** 0.5
            lit = dx + dy < 0
            if distance <= 13:
                image[y][x] = color(0xE8B93A)
            if 9.5 < distance <= 13:
                image[y][x] = color(0xF9DF7B if lit else 0xBF8A1E)
            if 13 < distance <= 14.3:
                image[y][x] = color(0x6E4A0E)
    # An upright bar with a foot and a flag: the numeral one, pressed into the metal.
    for dx, value in ((1, 0xFBE9A0), (0, 0x8A5E12)):
        rect(image, 14 + dx, 9 + dx, 17 + dx, 21 + dx, value)
        rect(image, 12 + dx, 11 + dx, 13 + dx, 12 + dx, value)
        rect(image, 12 + dx, 21 + dx, 19 + dx, 22 + dx, value)
    return image


def banknote(text, edge, paper, light, ink):
    image = blank()
    rect(image, 1, 8, 30, 24, edge)
    rect(image, 2, 9, 29, 23, paper)
    rect(image, 3, 10, 28, 22, light)
    rect(image, 4, 11, 27, 21, paper)
    # Fine lines like a security print, and a paler seal on the left.
    for y in range(12, 21):
        for x in range(5, 27):
            if (x + y * 2) % 5 == 0:
                image[y][x] = color(light)
    for y in range(SIZE):
        for x in range(SIZE):
            if (x - 7.5) ** 2 + (y - 16) ** 2 <= 8:
                image[y][x] = color(light)
            if (x - 7.5) ** 2 + (y - 16) ** 2 <= 2:
                image[y][x] = color(ink)
    width = len(text) * 4 - 1
    left = 26 - width
    rect(image, left - 1, 13, 26, 19, light)
    number(image, text, left, 14, ink)
    return image


ITEMS = {
    "coin": coin,
    "banknote_100": lambda: banknote("100", 0x1F4D33, 0x6FB487, 0xBFE3C4, 0x173B27),
    "banknote_1000": lambda: banknote("1000", 0x43265F, 0xA583C9, 0xDFCDF0, 0x2F1846),
}


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def text(value):
    return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()


def main():
    redraw = "--redraw" in sys.argv
    write(ROOT / "pack.mcmeta", text({"pack": {
        "description": "PhysicalEconomy: banknot ve sikke",
        # Clients before 1.21.9 read the first two, later ones the other two.
        "pack_format": FIRST_FORMAT,
        "supported_formats": [FIRST_FORMAT, LAST_FORMAT],
        "min_format": FIRST_FORMAT,
        "max_format": LAST_FORMAT,
    }}))
    assets = ROOT / "assets" / NAMESPACE
    for name, draw in ITEMS.items():
        model = f"{NAMESPACE}:item/{name}"
        write(assets / "items" / f"{name}.json", text({"model": {"type": "minecraft:model", "model": model}}))
        write(assets / "models/item" / f"{name}.json",
              text({"parent": "minecraft:item/generated", "textures": {"layer0": model}}))
        texture = assets / "textures/item" / f"{name}.png"
        if redraw or not texture.exists():
            write(texture, png(draw()))

    target = HERE / "physicaleconomy-java.zip"
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(ROOT.rglob("*")):
            if path.is_file():
                # A fixed date keeps the SHA-1 the same as long as the contents are.
                info = zipfile.ZipInfo(path.relative_to(ROOT).as_posix(), (2020, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                archive.writestr(info, path.read_bytes())
    print(target)
    print("sha1 =", hashlib.sha1(target.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
