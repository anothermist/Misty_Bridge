# SPDX-License-Identifier: GPL-3.0-only

import io
import math
import struct
import subprocess
import wave
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont, ImageOps

root = Path(__file__).resolve().parents[1]

def rgb565(image):
    return b"".join(
        struct.pack(">H", ((r >> 3) << 11) |
                          ((g >> 2) << 5) |
                           (b >> 3))
        for r, g, b in struct.iter_unpack("BBB", image.convert("RGB").tobytes())
    )

def flatten(image, size):
    image = ImageOps.contain(
        image.convert("RGBA"), size, Image.Resampling.LANCZOS
    )
    canvas = Image.new("RGB", size)
    canvas.paste(
        image,
        ((size[0] - image.width) // 2,
         (size[1] - image.height) // 2),
        image.getchannel("A")
    )
    return canvas

font_path = subprocess.check_output(
    ["fc-match", "-f", "%{file}", "Noto Color Emoji"],
    text=True
).strip()

font = ImageFont.truetype(font_path, 109)
flags = bytearray()

for country in (root / "tools/flag_countries.txt").read_text().split():
    emoji = "".join(chr(0x1F1E6 + ord(c) - 65) for c in country)
    left, top, right, bottom = font.getbbox(emoji)
    image = Image.new("RGBA", (right-left, bottom-top))

    ImageDraw.Draw(image).text(
        (-left, -top), emoji, font=font, embedded_color=True
    )

    assert image.getbbox(), country
    image = image.crop(image.getbbox())
    flags.extend(country.encode("ascii"))
    flags.extend(rgb565(flatten(image, (20, 14))))

assert len(flags) == 141624

svg = root / "desktop/ui/assets/icons/home-assistant.svg"
png = subprocess.check_output([
    "rsvg-convert", "-w", "28", "-h", "28", str(svg)
])

icon = rgb565(flatten(Image.open(io.BytesIO(png)), (28, 28)))
assert len(icon) == 1568

(root / "desktop/src/public_ip_flags.bin").write_bytes(flags)
(root / "firmware/stm32f103/icons/home-assistant.png").write_bytes(png)
(root / "firmware/stm32f103/src/home_assistant.bin").write_bytes(icon)

def sound(name, duration, notes):
    rate = 22050
    samples = []

    for i in range(round(rate * duration)):
        t = i / rate
        value = 0.0

        for start, length, frequency in notes:
            x = t - start
            if 0 <= x < length:
                envelope = min(1.0, x / 0.004) * (1-x/length)**2
                value += 3400 * envelope * math.sin(
                    2 * math.pi * frequency * x
                )

        samples.append(round(value))

    with wave.open(str(root / f"desktop/assets/sounds/{name}.wav"), "wb") as w:
        w.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        w.writeframes(struct.pack(f"<{len(samples)}h", *samples))

sound("default", 0.15, [(0, .07, 880), (.05, .10, 1174)])
sound("click", 0.055, [(0, .055, 1500)])
sound("chime", 0.31, [(0, .09, 523), (.09, .10, 659), (.19, .12, 784)])

print("Assets generated successfully")
