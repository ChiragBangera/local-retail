#!/usr/bin/env python3
"""Turns the Lucide icons in this folder into Android vector drawables (app/src/main/res/drawable).

The phone app uses the same icon set as the PC app (UI/UX foundation §7.6): Lucide, outlined,
2 px strokes on a 24 px grid. Compose tints them with the text colour around them.

    python3 mobile/android/icons/to-android.py
"""

import pathlib
import re
import xml.etree.ElementTree as ET

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE.parent / "app/src/main/res/drawable"


def num(v):
    return float(v) if v else 0.0


def fmt(x):
    return ("%.3f" % x).rstrip("0").rstrip(".")


def rect(e):
    x, y, w, h = num(e.get("x")), num(e.get("y")), num(e.get("width")), num(e.get("height"))
    r = min(num(e.get("rx") or e.get("ry")), w / 2, h / 2)
    if r == 0:
        return f"M{fmt(x)},{fmt(y)}h{fmt(w)}v{fmt(h)}h{fmt(-w)}Z"
    return (
        f"M{fmt(x + r)},{fmt(y)}H{fmt(x + w - r)}A{fmt(r)},{fmt(r)} 0,0 1,{fmt(x + w)},{fmt(y + r)}"
        f"V{fmt(y + h - r)}A{fmt(r)},{fmt(r)} 0,0 1,{fmt(x + w - r)},{fmt(y + h)}"
        f"H{fmt(x + r)}A{fmt(r)},{fmt(r)} 0,0 1,{fmt(x)},{fmt(y + h - r)}"
        f"V{fmt(y + r)}A{fmt(r)},{fmt(r)} 0,0 1,{fmt(x + r)},{fmt(y)}Z"
    )


def ellipse(cx, cy, rx, ry):
    return (
        f"M{fmt(cx - rx)},{fmt(cy)}A{fmt(rx)},{fmt(ry)} 0,1 0,{fmt(cx + rx)},{fmt(cy)}"
        f"A{fmt(rx)},{fmt(ry)} 0,1 0,{fmt(cx - rx)},{fmt(cy)}Z"
    )


def points(e, close):
    p = re.findall(r"-?[\d.]+", e.get("points", ""))
    pairs = [f"{p[i]},{p[i + 1]}" for i in range(0, len(p) - 1, 2)]
    return "M" + " L".join(pairs) + ("Z" if close else "")


def path_of(e):
    tag = e.tag.split("}")[-1]
    if tag == "path":
        return e.get("d")
    if tag == "rect":
        return rect(e)
    if tag == "circle":
        return ellipse(num(e.get("cx")), num(e.get("cy")), num(e.get("r")), num(e.get("r")))
    if tag == "ellipse":
        return ellipse(num(e.get("cx")), num(e.get("cy")), num(e.get("rx")), num(e.get("ry")))
    if tag == "line":
        return f"M{e.get('x1')},{e.get('y1')}L{e.get('x2')},{e.get('y2')}"
    if tag in ("polyline", "polygon"):
        return points(e, tag == "polygon")
    return None


def convert(svg):
    root = ET.parse(svg).getroot()
    paths = [p for p in (path_of(e) for e in root.iter()) if p]
    body = "\n".join(
        f'    <path\n        android:pathData="{p}"\n        android:strokeWidth="2"\n'
        f'        android:strokeColor="#FF000000"\n        android:strokeLineCap="round"\n'
        f'        android:strokeLineJoin="round" />'
        for p in paths
    )
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        f"<!-- Lucide \"{svg.stem}\" (https://lucide.dev, ISC License), from mobile/android/icons/to-android.py. -->\n"
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="24dp"\n    android:height="24dp"\n'
        '    android:viewportWidth="24"\n    android:viewportHeight="24">\n'
        f"{body}\n</vector>\n"
    )


def main():
    for svg in sorted(HERE.glob("*.svg")):
        name = "ic_" + svg.stem.replace("-", "_")
        (OUT / f"{name}.xml").write_text(convert(svg))
        print(name)


if __name__ == "__main__":
    main()
