"""Draws the Fynder mark and writes every brand file. Needs Python, Pillow and Edge.

Run: python assets/brand/build.py
"""
import re, shutil, struct, subprocess, tempfile
from base64 import b64encode
from io import BytesIO
from math import sqrt
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
BLUE, AMBER, FIELD, AMBER_ON_BLUE = "#3B6EF5", "#F5A300", "#2453D6", "#FFC24A"
INK, PAPER, DARK = "#12182B", "#F4F6FB", "#1b1e23"

# box, stem, top arm, middle arm from-to, lens centre and radius, gap, ring, handle cut
MASTER = (32, 8, 7, 11, 18, 20, 8, 2, 3, 3)
HINTED = {
    16: (16, 4, 3, 5, 8, 10, 4, 1.5, 2, 2),
    20: (20, 5, 4, 7, 11, 13, 5, 1, 2, 2),
    24: (24, 6, 5, 8, 13, 15, 6, 1.5, 2, 2.5),
    40: (40, 10, 9, 14, 23, 25, 10, 2.5, 4, 4),
    48: (48, 12, 11, 17, 28, 30, 12, 3, 5, 5),
}


def num(v):
    return f"{v:.2f}".rstrip("0").rstrip(".")


def shapes(spec=MASTER):
    """Path data of the F with the lens, and of the hit inside the lens."""
    n, stem, top, a, b, c, r, gap, ring, k = spec
    cut, hole = r + gap, r - ring
    x = lambda y: num(c - sqrt(cut * cut - (y - c) ** 2))
    p = c + (r - ring / 2) * sqrt(0.5)          # where the handle leaves the ring
    p = round(p * 2) / 2
    disc = lambda q, sweep: f"M{num(c - q)} {c}A{num(q)} {num(q)} 0 1 {sweep} {num(c + q)} {c}A{num(q)} {num(q)} 0 1 {sweep} {num(c - q)} {c}Z"
    f = f"M0 0H{n}L{n - top} {top}H{stem}V{a}H{x(a)}A{num(cut)} {num(cut)} 0 0 0 {x(b)} {b}H{stem}V{n}H0Z"
    handle = f"M{num(p + k / 2)} {num(p - k / 2)}L{n} {num(n - k)}V{n}H{num(n - k)}L{num(p - k / 2)} {num(p + k / 2)}Z"
    return f + disc(r, 1) + disc(hole, 0) + handle, disc(hole + ring / 4, 1)


def mark(main, hit, spec=MASTER):
    body, dot = shapes(spec)
    return (f'<path fill="{hit}" d="{dot}"/>' if hit else "") + f'<path fill="{main}" d="{body}"/>'


def svg(inner, w=32, h=32, attrs=""):
    return f'<svg xmlns="http://www.w3.org/2000/svg"{attrs} viewBox="0 0 {w} {h}">{inner}</svg>'


def at(size, main=BLUE, hit=AMBER):
    spec = HINTED.get(size, MASTER)
    return svg(mark(main, hit, spec), spec[0], spec[0], f' width="{size}" height="{size}"')


def shot(html, w, h):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as t:
        t = Path(t)
        (t / "p.html").write_text(f'<!DOCTYPE html><meta charset="utf-8"><style>body{{margin:0}}svg,img{{display:block;flex:none}}</style>{html}', encoding="utf-8")
        subprocess.run([EDGE, "--headless", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
                        "--allow-file-access-from-files", "--default-background-color=00000000", f"--user-data-dir={t / 'e'}",
                        f"--window-size={w},{h}", f"--screenshot={t / 'p.png'}", (t / "p.html").as_uri()],
                       check=True, capture_output=True, timeout=90)
        return Image.open(BytesIO((t / "p.png").read_bytes())).convert("RGBA")


def png(im):
    b = BytesIO()
    im.save(b, "PNG", optimize=True)
    return b.getvalue()


def ico(frames):
    head, data, off = struct.pack("<HHH", 0, 1, len(frames)), b"", 6 + 16 * len(frames)
    for im in frames:
        d, s = png(im), im.width % 256
        head += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(d), off + len(data))
        data += d
    return head + data


def main():
    word = re.findall(r'd="([^"]+)"', (HERE / "logo.svg").read_text())[-1]   # outlined wordmark, unchanged
    write = lambda name, text: (HERE / name).write_text(text, encoding="utf-8", newline="\n")
    write("mark.svg", svg(mark(BLUE, AMBER)))
    write("mark-on-blue.svg", svg(mark("#fff", AMBER_ON_BLUE)))
    write("mark-mono.svg", svg(mark("#000", None)))
    for name, m, hit, ink in (("logo", BLUE, AMBER, INK), ("logo-dark", BLUE, AMBER, PAPER), ("logo-on-blue", "#fff", AMBER_ON_BLUE, "#fff")):
        write(name + ".svg", svg(mark(m, hit) + f'<path fill="{ink}" d="{word}"/>', 163, 34))

    sizes = [16, 20, 24, 32, 40, 48, 64, 256]
    strip = shot("".join(f'<div style="position:absolute;left:0;top:{sum(sizes[:i])}px">{at(s)}</div>' for i, s in enumerate(sizes)), 600, sum(sizes) + 100)
    frames = [strip.crop((0, sum(sizes[:i]), s, sum(sizes[:i]) + s)) for i, s in enumerate(sizes)]
    (HERE / "fynder.ico").write_bytes(ico(frames))
    (HERE / "icon-256.png").write_bytes(png(frames[-1]))

    font = (ROOT / "site/fonts/archivo-expanded-bold.woff2").as_uri()
    logo = lambda name, h, extra="": f'<img src="{(HERE / name).as_uri()}" height="{h}" style="{extra}">'
    lens = shapes()[0].split("Z", 1)[1]
    social = f'''<style>@font-face{{font-family:A;src:url("{font}")}}</style>
<div style="position:relative;width:1280px;height:640px;overflow:hidden;background:{FIELD};color:#fff">
<svg style="position:absolute;right:0;bottom:0" width="500" height="500" viewBox="12 12 20 20"><path fill="{AMBER_ON_BLUE}" d="{shapes()[1]}"/><path fill="#fff" d="{lens}"/></svg>
<div style="position:absolute;left:80px;top:76px">{logo("logo-on-blue.svg", 92)}</div>
<div style="position:absolute;left:80px;top:234px;font:64px/72px A;letter-spacing:-.01em">Type a few letters.<br>Open the file.</div>
<div style="position:absolute;left:80px;top:488px;font:26px/39px Segoe UI">File search and launcher for Windows.<br>Open source, native Rust.</div></div>'''
    shot(social, 1280, 740).crop((0, 0, 1280, 640)).convert("RGB").save(HERE / "social-preview.png", optimize=True)

    show = [16, 20, 24, 32, 40, 48, 64, 128]
    rows = ""
    for bg, m, hit, name in (("#ffffff", BLUE, AMBER, "logo.svg"), (DARK, BLUE, AMBER, "logo-dark.svg"), (FIELD, "#fff", AMBER_ON_BLUE, "logo-on-blue.svg"),
                             ("#ffffff", "#000", None, ""), ("#000000", "#fff", None, "")):
        marks = "".join(at(s, m, hit) for s in show)
        rows += f'<div style="background:{bg};height:192px;display:flex;align-items:center;gap:28px;padding-left:40px">{marks}{logo(name, 72, "margin-left:52px") if name else ""}</div>'
    zoom = "".join(f'<div style="background:{bg};flex:1;display:flex;gap:32px;align-items:center;justify-content:center">' + "".join(
        f'<img style="image-rendering:pixelated;width:{s * 5}px" src="data:image/png;base64,{b64encode(png(frames[i])).decode()}">' for i, s in enumerate(sizes[:4])) + "</div>" for bg in ("#ffffff", DARK))
    shot(f'<div style="width:1280px">{rows}<div style="display:flex;height:256px">{zoom}</div></div>', 1280, 1320).crop((0, 0, 1280, 1216)).convert("RGB").save(HERE / "preview.png", optimize=True)

    for src, dst in (("mark.svg", "crates/app/ui/assets/mark.svg"), ("mark.svg", "site/img/mark.svg"), ("logo-on-blue.svg", "site/img/logo-on-blue.svg"),
                     ("social-preview.png", "site/img/social-preview.png"), ("fynder.ico", "site/favicon.ico")):
        shutil.copyfile(HERE / src, ROOT / dst)


if __name__ == "__main__":
    main()
