#!/usr/bin/env python3
"""The app's colours, worked out in OKLCH, with their contrast checked (UI/UX foundation §7.5).

Every colour is one lightness, chroma, and hue: neutrals lean faintly toward the accent's
blue-indigo hue, lightness moves in even steps, and the meaning colours (success, warning,
danger, info) sit at matched lightness so none shouts louder than another. The script prints
each colour as sRGB hex, checks every text/background pair the screens use against WCAG
(4.5:1 for words, 3:1 for control edges), and checks that crates/app/ui/theme.slint carries
the same values (the normal colours; the high-contrast ones are set by hand).

The owner's phone app (UI/UX foundation §18) uses the same light colours and a dark set of its
own for when the phone is in dark mode, checked the same way against its Palette.kt.

    python3 scripts/palette.py        # exits 1 if a pair is too faint or theme.slint differs
"""

import math
import pathlib
import re
import sys

H = 262  # the neutrals' hue, faintly toward the accent (266)

# name: (lightness 0..1, chroma, hue in degrees)
PALETTE = {
    "canvas": (0.955, 0.008, H),
    "surface": (1.0, 0.0, H),
    "surface-sunken": (0.966, 0.006, H),
    "surface-hover": (0.972, 0.008, H),
    "text-primary": (0.235, 0.018, H),
    "text-secondary": (0.43, 0.02, H),
    "text-muted": (0.495, 0.018, H),
    "border": (0.885, 0.01, H),
    "border-strong": (0.655, 0.016, H),
    "accent": (0.505, 0.165, 266),
    "accent-hover": (0.445, 0.155, 266),
    "accent-pressed": (0.39, 0.135, 266),
    "accent-soft": (0.95, 0.025, 266),
    "focus": (0.505, 0.165, 266),
    "success": (0.46, 0.105, 152),
    "success-soft": (0.962, 0.03, 152),
    "warning": (0.47, 0.095, 70),
    "warning-soft": (0.968, 0.045, 88),
    "danger": (0.5, 0.17, 27),
    "danger-hover": (0.44, 0.155, 27),
    "danger-soft": (0.955, 0.028, 22),
    "info": (0.47, 0.08, 215),
    "info-soft": (0.962, 0.025, 215),
    "flash": (0.975, 0.055, 95),
    # The dark sidebar.
    "nav": (0.255, 0.028, H),
    "nav-border": (0.255, 0.028, H),
    "nav-text": (0.935, 0.008, H),
    "nav-muted": (0.76, 0.02, H),
    "nav-active": (0.345, 0.055, 266),
    "nav-hover": (0.3, 0.035, H),
    "nav-accent": (0.8, 0.1, 266),
}

# (foreground, background, needed ratio)
PAIRS = [
    ("text-primary", "surface", 4.5), ("text-primary", "canvas", 4.5),
    ("text-secondary", "surface", 4.5), ("text-secondary", "canvas", 4.5),
    ("text-secondary", "surface-sunken", 4.5),
    ("text-muted", "surface", 4.5), ("text-muted", "canvas", 4.5),
    ("text-muted", "surface-sunken", 4.5),
    ("border-strong", "surface", 3.0),
    ("accent", "surface", 4.5), ("accent", "canvas", 4.5), ("accent", "accent-soft", 4.5),
    ("surface", "accent", 4.5), ("surface", "accent-hover", 4.5),
    ("success", "surface", 4.5), ("success", "success-soft", 4.5),
    ("warning", "surface", 4.5), ("warning", "warning-soft", 4.5), ("warning", "flash", 4.5),
    ("danger", "surface", 4.5), ("danger", "danger-soft", 4.5), ("surface", "danger", 4.5),
    ("info", "surface", 4.5), ("info", "info-soft", 4.5),
    ("text-primary", "flash", 4.5), ("text-primary", "accent-soft", 4.5),
    ("nav-text", "nav", 4.5), ("nav-muted", "nav", 4.5), ("nav-text", "nav-active", 4.5),
    ("nav-accent", "nav-active", 4.5), ("nav-accent", "nav", 3.0), ("nav-muted", "nav-hover", 4.5),
]


# The phone's dark colours: the same hues, lightness turned over. Text and the meaning colours
# go light on dark surfaces; the accent goes lighter so it still reads on them.
PHONE_DARK = {
    "canvas": (0.17, 0.012, H),
    "surface": (0.215, 0.016, H),
    "surface-sunken": (0.195, 0.014, H),
    "surface-raised": (0.255, 0.018, H),
    "text-primary": (0.94, 0.008, H),
    "text-secondary": (0.81, 0.014, H),
    "text-muted": (0.72, 0.016, H),
    "border": (0.33, 0.016, H),
    "border-strong": (0.56, 0.018, H),
    "accent": (0.76, 0.115, 266),
    "on-accent": (0.2, 0.05, 266),
    "accent-soft": (0.33, 0.065, 266),
    "success": (0.78, 0.12, 152),
    "success-soft": (0.3, 0.045, 152),
    "warning": (0.82, 0.11, 75),
    "warning-soft": (0.31, 0.045, 75),
    "danger": (0.74, 0.14, 25),
    "on-danger": (0.2, 0.05, 25),
    "danger-soft": (0.31, 0.06, 25),
    "info": (0.78, 0.09, 215),
    "info-soft": (0.3, 0.04, 215),
}

# The phone's light colours are the PC's; these three have no name of their own there.
PHONE_LIGHT_SAME = {"surface-raised": "surface", "on-accent": "surface", "on-danger": "surface"}

# Soft tiles and their letters or icons, to tell brands and items apart at a glance. They carry no
# meaning of their own; success, warning and danger do.
PHONE_TILES = {
    "light": {name: v for tile, h in (("violet", 300), ("teal", 195), ("rose", 355), ("amber", 75))
              for name, v in ((tile, (0.44, 0.11, h)), (tile + "-soft", (0.94, 0.035, h)))},
    "dark": {name: v for tile, h in (("violet", 300), ("teal", 195), ("rose", 355), ("amber", 75))
             for name, v in ((tile, (0.84, 0.09, h)), (tile + "-soft", (0.32, 0.055, h)))},
}

# The same in light and dark: the round Approve and Refuse buttons, clear green and red with a
# white tick or cross (an icon, so 3:1).
PHONE_BOTH = {
    "approve": (0.6, 0.15, 150),
    "refuse": (0.58, 0.19, 27),
    "on-colour": (1.0, 0.0, H),
    # The panel with the screen's main figure, and a chip or button on it.
    "hero": (0.43, 0.165, 266),
    "hero-soft": (0.515, 0.155, 266),
    "on-hero-muted": (0.91, 0.035, 266),
    "send": (0.5, 0.115, 155),
}

PHONE_PAIRS = [
    ("text-primary", "surface", 4.5), ("text-primary", "canvas", 4.5), ("text-primary", "surface-raised", 4.5),
    ("text-secondary", "surface", 4.5), ("text-secondary", "canvas", 4.5),
    ("text-muted", "surface", 4.5), ("text-muted", "canvas", 4.5), ("text-muted", "surface-raised", 4.5),
    ("border-strong", "surface", 3.0),
    ("accent", "surface", 4.5), ("accent", "canvas", 4.5), ("accent", "accent-soft", 4.5),
    ("on-accent", "accent", 4.5), ("text-primary", "accent-soft", 4.5),
    ("success", "surface", 4.5), ("success", "success-soft", 4.5),
    ("warning", "surface", 4.5), ("warning", "warning-soft", 4.5),
    ("danger", "surface", 4.5), ("danger", "danger-soft", 4.5), ("on-danger", "danger", 4.5),
    ("info", "surface", 4.5), ("info", "info-soft", 4.5),
    ("on-colour", "approve", 3.0), ("on-colour", "refuse", 3.0),
    ("on-colour", "hero", 4.5), ("on-colour", "hero-soft", 4.5), ("on-hero-muted", "hero", 4.5),
    ("on-colour", "send", 4.5), ("text-secondary", "surface-sunken", 4.5),
    ("violet", "violet-soft", 4.5), ("teal", "teal-soft", 4.5), ("rose", "rose-soft", 4.5), ("amber", "amber-soft", 4.5),
]


def oklch_to_srgb(lightness, chroma, hue):
    a = chroma * math.cos(math.radians(hue))
    b = chroma * math.sin(math.radians(hue))
    l_ = lightness + 0.3963377774 * a + 0.2158037573 * b
    m_ = lightness - 0.1055613458 * a - 0.0638541728 * b
    s_ = lightness - 0.0894841775 * a - 1.2914855480 * b
    l, m, s = l_ ** 3, m_ ** 3, s_ ** 3
    r = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s
    g = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s
    bl = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s

    def encode(x):
        x = min(max(x, 0.0), 1.0)
        return 12.92 * x if x <= 0.0031308 else 1.055 * x ** (1 / 2.4) - 0.055

    return tuple(round(encode(c) * 255) for c in (r, g, bl))


def luminance(rgb):
    def linear(c):
        c = c / 255
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    r, g, b = (linear(c) for c in rgb)
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def ratio(a, b):
    la, lb = luminance(a), luminance(b)
    return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)


def main():
    rgb = {name: oklch_to_srgb(*v) for name, v in PALETTE.items()}
    hexes = {name: "#%02X%02X%02X" % c for name, c in rgb.items()}
    for name, h in hexes.items():
        print(f"{name:16} {h}")
    problems = 0
    print()
    for fg, bg, need in PAIRS:
        r = ratio(rgb[fg], rgb[bg])
        ok = r >= need
        problems += not ok
        print(f"{'ok ' if ok else 'LOW'} {fg:15} on {bg:15} {r:5.2f} (needs {need})")

    theme = pathlib.Path(__file__).resolve().parent.parent / "crates/app/ui/theme.slint"
    pattern = re.compile(r"property <color> ([\w-]+): (?:high-contrast \? #\w+ : )?(#[0-9A-Fa-f]{6})\b")
    found = dict(pattern.findall(theme.read_text()))
    print()
    for name, h in hexes.items():
        if found.get(name, "").upper() != h:
            problems += 1
            print(f"theme.slint {name}: {found.get(name, 'missing')}, the palette says {h}")
    problems += check_phone(hexes)
    print("all good" if problems == 0 else f"{problems} problem(s)")
    return 1 if problems else 0


def check_phone(pc_hexes):
    """The phone's light and dark colours: contrast, and Palette.kt carrying them."""
    both = {name: "#%02X%02X%02X" % oklch_to_srgb(*v) for name, v in PHONE_BOTH.items()}
    dark = {name: "#%02X%02X%02X" % oklch_to_srgb(*v) for name, v in (PHONE_DARK | PHONE_TILES["dark"]).items()} | both
    light = {name: pc_hexes[PHONE_LIGHT_SAME.get(name, name)] for name in PHONE_DARK} | both
    light |= {name: "#%02X%02X%02X" % oklch_to_srgb(*v) for name, v in PHONE_TILES["light"].items()}
    problems = 0
    print("\nphone, dark:")
    for name, h in dark.items():
        print(f"{name:16} {h}")
    for scheme, colours in (("light", light), ("dark", dark)):
        rgb = {n: tuple(int(h[i:i + 2], 16) for i in (1, 3, 5)) for n, h in colours.items()}
        for fg, bg, need in PHONE_PAIRS:
            r = ratio(rgb[fg], rgb[bg])
            if r < need:
                problems += 1
                print(f"LOW phone {scheme}: {fg} on {bg} {r:.2f} (needs {need})")
    kt = pathlib.Path(__file__).resolve().parent.parent / "mobile/android/app/src/main/java/localretail/phone/ui/Palette.kt"
    text = kt.read_text()
    for scheme, colours in (("Light", light), ("Dark", dark)):
        body = re.search(r"val %s = Colours\((.*?)\n\)" % scheme, text, re.S)
        found = dict(re.findall(r"(\w+) = Color\(0xFF([0-9A-Fa-f]{6})\)", body.group(1) if body else ""))
        for name, h in colours.items():
            camel = re.sub(r"-(\w)", lambda m: m.group(1).upper(), name)
            if "#" + found.get(camel, "").upper() != h:
                problems += 1
                print(f"Palette.kt {scheme}.{camel}: {found.get(camel, 'missing')}, the palette says {h}")
    return problems


if __name__ == "__main__":
    sys.exit(main())
