"""Draws the test image of a pairing QR code (../android/src/test/resources/pairing-qr.png).

The modules come from the tray's own encoder: the `qrcode` crate 0.14.1 that
apps/bridge/src-tauri/src/qr.rs uses, called as it does (`QrCode::new` on the
payload, default error correction), printed one row per line as 0/1
(pairing-qr.modules.txt). This script then draws them as the phone's camera
would see the tray's window: tilted, slightly in perspective, unevenly lit,
blurred and noisy, on a darker surround. Deterministic; standard library only.

    python3 make-fixture.py   (from this folder)
"""

import math
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
RES = HERE.parent / "android" / "src" / "test" / "resources"

W, H = 600, 800
MODULE = 6.5  # pixels per module before the tilt
QUIET = 4  # modules of quiet zone, as the tray draws it
SCREEN = 3.0  # modules of white window around the quiet zone
ANGLE = math.radians(8.0)
KEYSTONE = 0.0002  # perspective: the bottom edge looks a little longer than the top


def main() -> None:
    rows = [line.strip() for line in (RES / "pairing-qr.modules.txt").read_text().splitlines() if line.strip()]
    n = len(rows)
    size = n + 2 * QUIET
    cx, cy = W / 2 + 14, H / 2 - 20
    cos, sin = math.cos(ANGLE), math.sin(ANGLE)
    seed = 12345

    def noise() -> float:
        nonlocal seed
        seed = (seed * 1103515245 + 12345) & 0x7FFFFFFF
        return (seed / 0x7FFFFFFF) - 0.5

    raw = [[0.0] * W for _ in range(H)]
    for y in range(H):
        for x in range(W):
            dx, dy = x - cx, y - cy
            k = 1.0 + KEYSTONE * dy  # a homography: the far (top) edge looks smaller
            u = (cos * dx + sin * dy) / k / MODULE + size / 2
            v = (-sin * dx + cos * dy) / k / MODULE + size / 2
            if -SCREEN <= u < size + SCREEN and -SCREEN <= v < size + SCREEN:
                mx, my = int(math.floor(u)) - QUIET, int(math.floor(v)) - QUIET
                dark = 0 <= mx < n and 0 <= my < n and rows[my][mx] == "1"
                value = 50.0 if dark else 215.0
            else:
                value = 105.0
            raw[y][x] = value

    pixels = bytearray()
    for y in range(H):
        pixels.append(0)  # PNG filter: none
        for x in range(W):
            total = 0.0
            for oy in (-1, 0, 1):
                for ox in (-1, 0, 1):
                    total += raw[min(max(y + oy, 0), H - 1)][min(max(x + ox, 0), W - 1)]
            light = 0.8 + 0.3 * (x / W) - 0.1 * (y / H)
            value = total / 9 * light + 12 * noise()
            pixels.append(max(0, min(255, int(round(value)))))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 0, 0, 0, 0))  # 8-bit greyscale
    png += chunk(b"IDAT", zlib.compress(bytes(pixels), 9))
    png += chunk(b"IEND", b"")
    (RES / "pairing-qr.png").write_bytes(png)


if __name__ == "__main__":
    main()
