"""Generate DeskPulse PNG, ICO and ICNS assets. Requires Pillow, npm ci and iconutil on macOS."""

from copy import deepcopy
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
import xml.etree.ElementTree as ET

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "src-tauri/icons"
WEBVIEW = ROOT / "ui/shared/assets"
SVG = "http://www.w3.org/2000/svg"
ET.register_namespace("", SVG)
SOURCE = ET.parse(ROOT / "docs/_includes/deskpulse-mark.svg").getroot()

# A complete .iconset: every 1x size plus its @2x retina counterpart. iconutil
# uses these to emit the full ICNS table (icp4/icp5/icp6 for 16/32/64pt, plus
# ic07..ic14). Feeding Pillow's image.save(".icns") a single 1024px image omits
# the small entries, so Finder falls back to a generic icon for the .app file.
ICONSET = {
    "icon_16x16.png": 16,
    "icon_16x16@2x.png": 32,
    "icon_32x32.png": 32,
    "icon_32x32@2x.png": 64,
    "icon_128x128.png": 128,
    "icon_128x128@2x.png": 256,
    "icon_256x256.png": 256,
    "icon_256x256@2x.png": 512,
    "icon_512x512.png": 512,
    "icon_512x512@2x.png": 1024,
}


def render(work, cli, platform=None, light=False):
    foreground, accent = ("#392b4e", "#704d9b") if light else ("#f5edff", "#c9a9f6")
    mark = deepcopy(SOURCE)
    mark.set("stroke", foreground if platform else "#000000")
    for path in mark.findall(f"{{{SVG}}}path"):
        if path.attrib.pop("style", None) is not None and platform:
            path.set("stroke", accent)

    if platform:
        canvas = ET.Element(f"{{{SVG}}}svg", {"viewBox": "0 0 100 100"})
        defs = ET.SubElement(canvas, f"{{{SVG}}}defs")
        gradient = ET.SubElement(defs, f"{{{SVG}}}linearGradient", {
            "id": "plate", "x2": "25%", "y2": "100%"
        })
        top, bottom = ("#fcf9ff", "#e9def7") if light else ("#49395c", "#241b31")
        ET.SubElement(gradient, f"{{{SVG}}}stop", {"offset": "0", "stop-color": top})
        ET.SubElement(gradient, f"{{{SVG}}}stop", {"offset": "1", "stop-color": bottom})
        ET.SubElement(canvas, f"{{{SVG}}}rect", {
            "x": "5", "y": "5", "width": "90", "height": "90",
            "rx": "23" if platform == "mac" else "13", "fill": "url(#plate)",
            "stroke": "#cbbbdc" if light else "#655278", "stroke-width": "1"
        })
        mark.attrib.update(x="17", y="17", width="66", height="66")
        canvas.append(mark)
    else:
        canvas = mark

    source = work / "source.svg"
    ET.ElementTree(canvas).write(source, encoding="utf-8")
    run([cli, "icon", source, "--output", work, "--png", "1024"], cwd=ROOT, check=True)
    with Image.open(work / "1024x1024.png") as image:
        return image.convert("RGBA")


def save_png(image, size, path):
    lanczos = getattr(Image, "Resampling", Image).LANCZOS
    image.resize((size, size), lanczos).save(path, optimize=True)


def save_icns(image, path):
    """Build a complete ICNS with Apple's iconutil from a full .iconset.

    Pillow has no ICNS encoder, so image.save(path) cannot produce this file.
    """
    with TemporaryDirectory(prefix="deskpulse-iconset-") as temporary:
        iconset = Path(temporary) / "deskpulse.iconset"
        iconset.mkdir()
        for name, size in ICONSET.items():
            save_png(image, size, iconset / name)
        run(["iconutil", "-c", "icns", str(iconset), "-o", str(path)], check=True)


def main():
    cli = ROOT / "node_modules/.bin/tauri"
    with TemporaryDirectory(prefix="deskpulse-icons-") as temporary:
        work = Path(temporary)
        mac = render(work, cli, "mac")
        mac_light = render(work, cli, "mac", light=True)
        windows = render(work, cli, "windows")
        windows_light = render(work, cli, "windows", light=True)
        template = render(work, cli)

    save_png(mac, 512, NATIVE / "icon.png")
    save_png(mac_light, 512, NATIVE / "icon-mac-light.png")
    save_png(windows, 32, NATIVE / "tray-windows.png")
    save_png(windows_light, 64, NATIVE / "icon-windows-light.png")
    save_png(template, 36, NATIVE / "tray.png")
    save_icns(mac, NATIVE / "icon.icns")
    windows.save(NATIVE / "icon.ico", sizes=[(s, s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
    save_png(mac, 120, WEBVIEW / "deskpulse-mac.png")
    save_png(mac_light, 120, WEBVIEW / "deskpulse-mac-light.png")
    save_png(windows, 48, WEBVIEW / "deskpulse-windows.png")
    save_png(windows_light, 48, WEBVIEW / "deskpulse-windows-light.png")
    save_png(mac, 64, ROOT / "docs/assets/deskpulse.png")


if __name__ == "__main__":
    main()
