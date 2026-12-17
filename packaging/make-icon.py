#!/usr/bin/env python3
"""Draws the RhubarbPi Studio icon (needs Pillow) into packaging/linux/icons/.

A rhubarb leaf on two stalks above a ladder rung (contact and coil).
Run it again only to change the icon; the PNGs are committed.
"""
import math
import os
from PIL import Image, ImageDraw

S = 1024  # drawn large, then scaled down
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

# Background tile
d.rounded_rectangle([40, 40, S - 40, S - 40], radius=190, fill=(32, 44, 52, 255))

# Leaf: a broad heart shape with a ruffled edge, veins on top

leaf = (86, 160, 74, 255)
cx, cy = 512, 300
pts = []
for i in range(360):
    t = math.radians(i)
    r = 1 + 0.06 * math.sin(9 * t)  # ruffles
    x = 16 * math.sin(t) ** 3
    yy = -(13 * math.cos(t) - 5 * math.cos(2 * t) - 2 * math.cos(3 * t) - math.cos(4 * t))
    pts.append((cx + 15.5 * r * x, cy - 14.5 * r * yy))  # point of the heart at the bottom
d.polygon(pts, fill=leaf)
vein = (160, 212, 128, 255)
d.line([(512, 520), (512, 150)], fill=vein, width=18)
for dx, y0, y1 in ((150, 420, 260), (200, 470, 380), (110, 330, 200)):
    d.line([(512, y0), (512 - dx, y1)], fill=vein, width=12)
    d.line([(512, y0), (512 + dx, y1)], fill=vein, width=12)

# Stalks
stalk, light = (205, 48, 78, 255), (240, 120, 140, 255)
d.polygon([(480, 500), (540, 500), (450, 700), (380, 700)], fill=stalk)
d.polygon([(490, 500), (550, 500), (650, 700), (580, 700)], fill=stalk)
d.line([(505, 520), (420, 690)], fill=light, width=12)
d.line([(525, 520), (610, 690)], fill=light, width=12)

# Ladder rung: rails, wire, contact -| |- and coil -( )-
rung = (230, 236, 240, 255)
d.rectangle([140, 700, 172, 920], fill=rung)
d.rectangle([852, 700, 884, 920], fill=rung)
y = 810
w = 14
d.rectangle([172, y - w, 320, y + w], fill=rung)
d.rectangle([320, y - 70, 350, y + 70], fill=rung)
d.rectangle([420, y - 70, 450, y + 70], fill=rung)
d.rectangle([450, y - w, 600, y + w], fill=rung)
d.arc([590, y - 75, 720, y + 75], 125, 235, fill=rung, width=30)
d.arc([630, y - 75, 760, y + 75], -55, 55, fill=rung, width=30)
d.rectangle([755, y - w, 852, y + w], fill=rung)

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "linux", "icons")
os.makedirs(out, exist_ok=True)
for size in (32, 48, 64, 128, 256, 512):
    img.resize((size, size), Image.LANCZOS).save(os.path.join(out, f"{size}.png"))
print("wrote", out)

# Windows: one .ico with every size Explorer asks for, embedded in the .exe and used by the installer
win = os.path.join(os.path.dirname(os.path.abspath(__file__)), "windows")
os.makedirs(win, exist_ok=True)
img.save(os.path.join(win, "rhubarbpi-studio.ico"), sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("wrote", win)

# The installer's welcome/finish page picture (NSIS wants 164x314, 24-bit BMP)
side = Image.new("RGB", (164, 314), (32, 44, 52))
logo = img.resize((128, 128), Image.LANCZOS)
side.paste(logo, (18, 40), logo)
sd = ImageDraw.Draw(side)
sd.rectangle([0, 300, 164, 314], fill=(205, 48, 78))
side.save(os.path.join(win, "wizard.bmp"))

# macOS: the app bundle's icon (Pillow writes every size from 16 to 1024 into one .icns)
mac = os.path.join(os.path.dirname(os.path.abspath(__file__)), "macos")
os.makedirs(mac, exist_ok=True)
img.save(os.path.join(mac, "AppIcon.icns"))
print("wrote", mac)
