"""Embed the bundled trail guide in the native comparison helper."""

import sys
from base64 import b64encode
from pathlib import Path


def document(directory):
    html = (directory / "example.html").read_text(encoding="utf-8")
    photo = (directory.parents[1] / "artwork" / "stillwater.jpg").read_bytes()
    marker = '<meta charset="utf-8">'
    policy = (directory / "guide-policy.txt").read_text(encoding="ascii").strip()
    if html.count(marker) != 1 or html.count('"/stillwater.jpg"') != 1:
        raise ValueError("Check the trail guide markup before embedding it.")
    return html.replace(
        marker,
        marker + f'<meta http-equiv="Content-Security-Policy" content="{policy}">',
    ).replace(
        '"/stillwater.jpg"',
        '"data:image/jpeg;base64,' + b64encode(photo).decode() + '"',
    )


def generate(html, check=""):
    if ')MLB_GUIDE"' in html + check:
        raise ValueError("The trail guide contains the C++ string delimiter.")
    prefix, end, suffix = html.rpartition("</html>")
    if not end or suffix.strip() or len(check.encode("utf-8")) > 16000:
        raise ValueError("Check the trail guide markup before embedding it.")
    # Keep each literal short enough for Clang-CL. Build one UTF-8 document.
    yield "static String guide_document(bool verify) {"
    yield "    StringBuilder guide;"
    for offset in range(0, len(prefix), 16000):
        chunk = prefix[offset : offset + 16000]
        yield f'    guide.append(R"MLB_GUIDE({chunk})MLB_GUIDE"sv);'
    yield f'    if (verify) guide.append(R"MLB_GUIDE({check})MLB_GUIDE"sv);'
    yield '    guide.append("</html>"sv);'
    yield "    return guide.to_string_without_validation();"
    yield "}"


if __name__ == "__main__":
    data = document(Path(__file__).resolve().parent)
    watch = Path(__file__).with_name("guide-check.html").read_text(encoding="utf-8")
    Path(sys.argv[1]).write_text("\n".join(generate(data, watch)) + "\n", encoding="utf-8")
