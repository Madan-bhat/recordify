#!/usr/bin/env python3
"""Draws the menu-bar template icons (black on transparent, 44x44 for @2x) with no dependencies."""
import math
import struct
import sys
import zlib
from pathlib import Path

SIZE = 44
SUPERSAMPLE = 4


def png(pixels):
    raw = b"".join(b"\x00" + bytes(row) for row in pixels)
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    header = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def render(coverage):
    rows = []
    for y in range(SIZE):
        row = []
        for x in range(SIZE):
            hits = 0
            for sy in range(SUPERSAMPLE):
                for sx in range(SUPERSAMPLE):
                    px = x + (sx + 0.5) / SUPERSAMPLE
                    py = y + (sy + 0.5) / SUPERSAMPLE
                    hits += coverage(px, py)
            alpha = round(255 * hits / SUPERSAMPLE**2)
            row += [0, 0, 0, alpha]
        rows.append(row)
    return png(rows)


C = SIZE / 2


def ring(px, py, r=17, w=3.4):
    return abs(math.hypot(px - C, py - C) - r) <= w / 2


def disc(px, py, r):
    return math.hypot(px - C, py - C) <= r


def check(px, py):
    # Two thick segments forming a checkmark.
    def seg(ax, ay, bx, by, w=4.2):
        dx, dy = bx - ax, by - ay
        t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
        return math.hypot(px - (ax + t * dx), py - (ay + t * dy)) <= w / 2
    return seg(13, 23, 19.5, 29.5) or seg(19.5, 29.5, 31, 15.5)


icons = {
    "tray-idle.png": lambda x, y: ring(x, y) or disc(x, y, 6),
    "tray-recording.png": lambda x, y: ring(x, y) or disc(x, y, 10.5),
    "tray-saved.png": lambda x, y: ring(x, y) or check(x, y),
}

out = Path(sys.argv[1] if len(sys.argv) > 1 else "src-tauri/icons")
out.mkdir(parents=True, exist_ok=True)
for name, shape in icons.items():
    (out / name).write_bytes(render(shape))
    print("wrote", out / name)
