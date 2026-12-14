from pathlib import Path
from math import atan2, hypot, pi, cos

data = bytearray()

for style in range(5):
    for variant in range(8):
        teeth = [6, 8, 10, 12, 6, 8, 10, 12][variant]
        root = 7.8 if variant < 4 else 8.6
        pixels = []

        for y in range(24):
            for x in range(24):
                coverage = 0

                for sy in range(3):
                    for sx in range(3):
                        dx = x - 12 + (sx + 0.5) / 3
                        dy = y - 12 + (sy + 0.5) / 3
                        r = hypot(dx, dy)
                        a = atan2(dy, dx)

                        phase = abs(
                            (a * teeth / (2 * pi) + 0.5) % 1 - 0.5
                        )

                        t = max(0, min(1, (0.32 - phase) / 0.14))
                        edge = root + (10.8 - root) * t

                        if style == 0:
                            on = r <= edge and r >= 3.8
                        elif style == 1:
                            on = edge - 1.6 <= r <= edge or 3.5 <= r <= 5
                        elif style == 2:
                            edge = 9.2 + 1.7 * cos(a * teeth)
                            on = 4 <= r <= edge
                        elif style == 3:
                            on = 7 <= r <= edge or 3 <= r <= 4.8
                        else:
                            on = (
                                edge - 1.8 <= r <= edge
                                or 3 <= r <= 4.5
                                or (r <= 7 and min(abs(dx), abs(dy)) < 0.8)
                            )

                        coverage += int(on)

                pixels.append(round(coverage / 3))

        for i in range(0, len(pixels), 4):
            data.append(sum(
                pixels[i + j] << (2 * j) for j in range(4)
            ))

Path("src/gear_preview.bin").write_bytes(data)
print(f"40 gears: {len(data)} bytes")
