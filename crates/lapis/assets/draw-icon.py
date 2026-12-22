"""Draws lapis.ico and lapis.png, next to this file. Needs Pillow.

Run it after a change to it: the pictures are kept with the source, so that a
build needs neither. The bars are those of the Lucide icon "audio-lines". Small sizes have fewer of
them, and all stand on whole pixels: scaled down they would only be a blur.
"""

import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
ACCENT = (0xF0, 0x55, 0x6A)
CORNER = 0.27
# Drawn this many times larger, then averaged.
FINE = 16

# Top and bottom of each bar on Lucide's grid of 24, its round ends included.
BARS = [(9, 14), (5, 18), (2, 22), (7, 16), (4, 19), (9, 14)]


def look(size):
    """The bars, from the middle of one to the next, and how wide they are."""
    if size <= 20:
        return BARS[1:5], 3, 1.6
    step = {24: 3, 32: 4}.get(size) or round(size * 0.104)
    # Around an even picture the bars of an odd step are centred on pixels and
    # those of an even step between two.
    return BARS, step, step * 0.5 if step % 2 == 0 else step * 0.52


def draw(size):
    side = size * FINE
    picture = Image.new("RGBA", (side, side), (*ACCENT, 0))
    pen = ImageDraw.Draw(picture)
    pen.rounded_rectangle((0, 0, side - 1, side - 1), CORNER * side, (*ACCENT, 255))
    bars, step, width = look(size)
    unit = size * (0.7 if size <= 32 else 0.625) / 24
    for at, (top, bottom) in enumerate(bars):
        middle = size / 2 + (at - (len(bars) - 1) / 2) * step
        top = round(size / 2 + (top - 11.75) * unit)
        bottom = round(size / 2 + (bottom - 11.75) * unit)
        box = (middle - width / 2, top, middle + width / 2, bottom)
        box = [round(edge * FINE) for edge in box]
        box[2], box[3] = box[2] - 1, box[3] - 1
        pen.rounded_rectangle(box, width / 2 * FINE, (255, 255, 255, 255))
    return picture.resize((size, size), Image.Resampling.BOX)


def bitmap(picture):
    """As icons keep it: upside down, then a mask nothing looks at any more."""
    size = picture.width
    head = struct.pack("<IiiHHIIiiII", 40, size, 2 * size, 1, 32, 0, 0, 0, 0, 0, 0)
    flipped = picture.transpose(Image.Transpose.FLIP_TOP_BOTTOM)
    row = (size + 31) // 32 * 4
    return head + flipped.tobytes("raw", "BGRA") + bytes(row * size)


def compressed(picture):
    file = io.BytesIO()
    picture.save(file, "PNG", optimize=True)
    return file.getvalue()


def main():
    here = Path(__file__).parent
    pictures = [draw(size) for size in SIZES]
    files = [compressed(it) if it.width == 256 else bitmap(it) for it in pictures]
    head = struct.pack("<HHH", 0, 1, len(files))
    start = len(head) + 16 * len(files)
    for size, file in zip(SIZES, files):
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(file), start)
        start += len(file)
    (here / "lapis.ico").write_bytes(head + b"".join(files))
    (here / "lapis.png").write_bytes(compressed(pictures[-1]))


main()
