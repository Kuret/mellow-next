"""Convert the small subset of SVG used in our shared Lucide assets to Android vectors."""

import re
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path


def path(shape):
    tag = shape.tag.split("}")[-1]
    if tag == "path":
        return shape.attrib["d"]
    if tag == "line":
        return "M{x1},{y1}L{x2},{y2}".format(**shape.attrib)
    if tag == "circle":
        x, y, r = (float(shape.attrib[k]) for k in ("cx", "cy", "r"))
        arc = f"A{r},{r} 0,1,1 "
        return f"M{x - r},{y}{arc}{x + r},{y}{arc}{x - r},{y}Z"
    if tag == "rect":
        x, y, w, h, r = (
            float(shape.get(k, 0)) for k in ("x", "y", "width", "height", "rx")
        )
        arc = f"A{r},{r} 0,0,1 "
        return (
            f"M{x + r},{y}H{x + w - r}{arc}{x + w},{y + r}V{y + h - r}"
            f"{arc}{x + w - r},{y + h}H{x + r}{arc}{x},{y + h - r}V{y + r}{arc}{x + r},{y}Z"
        )
    raise ValueError(f"Unknown icon shape {tag}")


def generate(out):
    root = Path(__file__).resolve().parents[1]
    sources = root / "artwork"
    icons = sources / "lucide"
    vectors = out / "res/drawable"
    assets = out / "assets"
    vectors.mkdir(parents=True, exist_ok=True)
    assets.mkdir(parents=True, exist_ok=True)
    for old in vectors.glob("ic_*.xml"):
        old.unlink()
    required = {
        name
        for source in (root / "android/app/src/main/java").rglob("*.kt")
        for name in re.findall(r"\bR\.drawable\.(ic_[a-z0-9_]+)", source.read_text(encoding="utf-8"))
    }
    for icon in sorted(icons.glob("*.svg")):
        name = "ic_" + icon.stem.replace("-", "_")
        if name not in required:
            continue
        required.remove(name)
        svg = ET.parse(icon).getroot()
        assert svg.attrib["viewBox"] == "0 0 24 24"
        xml = [
            '<vector xmlns:android="http://schemas.android.com/apk/res/android"',
            ' android:width="24dp" android:height="24dp"',
            ' android:viewportWidth="24" android:viewportHeight="24">',
        ]
        for shape in svg:
            xml.append(
                '  <path android:strokeColor="#FF000000" android:strokeWidth="1.85" '
                'android:strokeLineCap="round" android:strokeLineJoin="round" '
                f'android:pathData="{path(shape)}" />'
            )
        xml.append("</vector>")
        (vectors / (name + ".xml")).write_text("\n".join(xml), encoding="utf-8")
    if required:
        raise ValueError(f"Unknown Android icons {sorted(required)}")
    wallpaper = out / "res/drawable-nodpi"
    wallpaper.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(sources / "stillwater.jpg", wallpaper / "stillwater.jpg")
    shutil.copyfile(icons / "LICENSE", assets / "lucide-license.txt")
    shutil.copyfile(root / "crates/address/data/adaway.txt", assets / "adaway.txt")
    navigation = assets / "navigation"
    navigation.mkdir(exist_ok=True)
    compare = root / "crates/compare/src"
    words, script = ((compare / name).read_text(encoding="utf-8") for name in ("words.json", "target.js"))
    (navigation / "target.js").write_text(
        f"const mellowWords = {words};\n{script}", encoding="utf-8"
    )
    shutil.copyfile(root / "crates/session/src/site-icon.js", navigation / "site-icon.js")
    for filename in ("NOTICE.txt", "MPL-2.0.txt", "easylist.txt.gz", "easyprivacy.txt.gz"):
        shutil.copyfile(root / "crates/blocking/data" / filename, assets / filename)


if __name__ == "__main__":
    generate(Path(sys.argv[1]))
