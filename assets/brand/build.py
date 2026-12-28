"""Draws the Fynder mark and writes every brand file. Needs Python, Pillow and Edge.

Run: python assets/brand/build.py
"""
import re, shutil, struct, subprocess, tempfile
from base64 import b64encode
from io import BytesIO
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
SKY, AZURE, FIELD, MIST = "#45A3FF", "#2463FF", "#1F5AE0", "#A9CBFF"
INK, PAPER, DARK = "#12182B", "#F4F6FB", "#1b1e23"

# canvas; folder left, right; tab top, back top, front top, bottom; corner; tab width;
# lens centre x, y, radius of the ring's middle, stroke; end of the handle x, y
MASTER = (64, 2, 62, 7, 13.5, 20, 57, 7, 20, 29.5, 36, 9.5, 5.5, 43.4, 49.9)
HINTED = {
    16: (16, 0, 16, 1, 3, 5, 15, 2, 5, 7.5, 9.5, 2.5, 2, 11.2, 13.2),
    20: (20, 0, 20, 2, 4, 6, 18, 2.5, 6, 9, 11, 3, 2, 13.4, 15.4),
    24: (24, 0, 24, 2, 5, 7, 22, 3, 7, 11, 13, 3.75, 2.5, 16.4, 18.4),
    32: (32, 1, 31, 3, 6, 9, 28, 3.5, 10, 15, 17, 4.5, 3, 21.4, 23.4),
    40: (40, 1, 39, 4, 8, 12, 36, 4.5, 12, 18.5, 22.5, 5.75, 3.5, 26.9, 30.9),
    48: (48, 1, 47, 5, 10, 15, 43, 5, 15, 22, 27, 7, 4, 32.4, 37.4),
}
BLUE = (SKY, AZURE, AZURE, "#fff")            # front from, front to, back, lens
ON_BLUE = ("#fff", "#fff", MIST, AZURE)


def num(v):
    return f"{v:.2f}".rstrip("0").rstrip(".")


def path(*parts):
    return "".join(p if isinstance(p, str) else num(p) + " " for p in parts).replace(" -", "-").strip()


def shapes(spec=MASTER):
    """Path data: the back of the folder with its tab, the front, the ring and the handle of the lens."""
    n, x0, x1, tab, back, front, bottom, r, wide, cx, cy, ring, stroke, hx, hy = spec
    h, k = back - tab, (back - tab) * .45       # the tab ends in a 45 degree slope with soft corners
    t, d = x0 + wide, .7 * k
    b = path("M", x0, tab + r, "A", r, r, "0 0 1 ", x0 + r, tab, "H", t - k, "Q", t, tab, t + d, tab + d,
             "L", t + h - d, back - d, "Q", t + h, back, t + h + k, back, "H", x1 - r, "A", r, r, "0 0 1 ", x1, back + r,
             "V", front + 2 * r, "H", x0, "Z")
    f = path("M", x0, front + r, "A", r, r, "0 0 1 ", x0 + r, front, "H", x1 - r, "A", r, r, "0 0 1 ", x1, front + r,
             "V", bottom - r, "A", r, r, "0 0 1 ", x1 - r, bottom, "H", x0 + r, "A", r, r, "0 0 1 ", x0, bottom - r, "Z")
    s = ring * .5 ** .5
    return b, f, f'<circle cx="{num(cx)}" cy="{num(cy)}" r="{num(ring)}"/><path d="M{num(cx + s)} {num(cy + s)}L{num(hx)} {num(hy)}"/>', stroke


def mark(colours=BLUE, spec=MASTER):
    top, low, behind, lens = colours
    b, f, glass, stroke = shapes(spec)
    grad = "" if top == low else (f'<linearGradient id="f" x1="0" y1="0" x2=".45" y2="1"><stop stop-color="{top}"/><stop offset="1" stop-color="{low}"/></linearGradient>')
    fill = top if top == low else "url(#f)"
    return (f'{grad}<path fill="{behind}" d="{b}"/><path fill="{fill}" d="{f}"/>'
            f'<g fill="none" stroke="{lens}" stroke-width="{num(stroke)}" stroke-linecap="round">{glass}</g>')


def mono(colour="#000"):
    """One colour: the lens and the edge between front and back are open."""
    b, f, glass, stroke = shapes()
    n = MASTER[0]
    return (f'<mask id="b"><path fill="#fff" d="M0 0H{n}V{n}H0z"/><path stroke="#000" stroke-width="6" d="{f}"/></mask>'
            f'<mask id="l"><path fill="#fff" d="M0 0H{n}V{n}H0z"/><g fill="none" stroke="#000" stroke-width="{num(stroke)}" stroke-linecap="round">{glass}</g></mask>'
            f'<g fill="{colour}"><path mask="url(#b)" d="{b}"/><path mask="url(#l)" d="{f}"/></g>')


def svg(inner, w=64, h=64, attrs=""):
    return f'<svg xmlns="http://www.w3.org/2000/svg"{attrs} viewBox="0 0 {w} {h}">{inner}</svg>'


def img(text, h, style=""):
    # A picture of its own, because the ids of gradients and masks would clash in one page.
    return f'<img src="data:image/svg+xml;base64,{b64encode(text.encode()).decode()}" height="{h}" style="{style}">'


def at(size, colours=BLUE):
    spec = HINTED.get(size, MASTER)
    return img(svg(mark(colours, spec), spec[0], spec[0]), size)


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
    files = {"mark.svg": svg(mark()), "mark-on-blue.svg": svg(mark(ON_BLUE)), "mark-mono.svg": svg(mono())}
    # The folder is 37.5 of 40 units wide and starts at the left edge.
    for name, colours, ink in (("logo", BLUE, INK), ("logo-dark", BLUE, PAPER), ("logo-on-blue", ON_BLUE, "#fff")):
        files[name + ".svg"] = svg(f'<g transform="translate(-1.25) scale(.625)">{mark(colours)}</g><path fill="{ink}" d="{word}"/>', 153, 40)
    for name, text in files.items():
        (HERE / name).write_text(text, encoding="utf-8", newline="\n")

    sizes = [16, 20, 24, 32, 40, 48, 64, 256]
    strip = shot("".join(f'<div style="position:absolute;left:0;top:{sum(sizes[:i])}px">{at(s)}</div>' for i, s in enumerate(sizes)), 600, sum(sizes) + 100)
    frames = [strip.crop((0, sum(sizes[:i]), s, sum(sizes[:i]) + s)) for i, s in enumerate(sizes)]
    (HERE / "fynder.ico").write_bytes(ico(frames))
    (HERE / "icon-256.png").write_bytes(png(frames[-1]))

    font = (ROOT / "site/fonts/outfit-semibold.woff2").as_uri()
    social = f'''<style>@font-face{{font-family:O;src:url("{font}")}}</style>
<div style="position:relative;width:1280px;height:640px;overflow:hidden;background:{FIELD};color:#fff">
<div style="position:absolute;right:-70px;top:92px">{img(files["mark-on-blue.svg"], 560)}</div>
<div style="position:absolute;left:80px;top:76px">{img(files["logo-on-blue.svg"], 100)}</div>
<div style="position:absolute;left:80px;top:246px;font:76px/84px O;letter-spacing:-.02em">Type a few letters.<br>Open the file.</div>
<div style="position:absolute;left:80px;top:482px;font:28px/42px Segoe UI">File search and launcher for Windows.<br>Open source, native Rust.</div></div>'''
    shot(social, 1280, 740).crop((0, 0, 1280, 640)).convert("RGB").save(HERE / "social-preview.png", optimize=True)

    # Pictures of the setup program at 100, 150 and 200 percent: 24-bit bitmaps, which every Inno Setup 6 reads.
    for percent in (100, 150, 200):
        z = percent / 100
        w, h, small = round(164 * z), round(314 * z), round(55 * z)
        side = f'''<style>@font-face{{font-family:O;src:url("{font}")}}</style>
<div style="position:relative;width:{w}px;height:{h}px;overflow:hidden;background:{FIELD};color:#fff"><div style="zoom:{z}">
<div style="position:absolute;left:18px;top:24px">{img(files["logo-on-blue.svg"], 30)}</div>
<div style="position:absolute;left:18px;top:80px;font:19px/24px O;letter-spacing:-.01em">Type a few<br>letters.<br>Open the file.</div>
<div style="position:absolute;left:44px;top:186px">{img(files["mark-on-blue.svg"], 156)}</div></div></div>'''
        shot(side, max(w, 600), h + 100).crop((0, 0, w, h)).convert("RGB").save(ROOT / f"installer/wizard-{percent}.bmp")
        badge = f'<div style="width:{small}px;height:{small}px;background:#fff;display:flex;align-items:center;justify-content:center">{img(files["mark.svg"], round(46 * z))}</div>'
        shot(badge, 600, small + 100).crop((0, 0, small, small)).convert("RGB").save(ROOT / f"installer/wizard-small-{percent}.bmp")

    show = [16, 20, 24, 32, 40, 48, 64, 128]
    rows = ""
    for bg, colours, name in (("#ffffff", BLUE, "logo.svg"), (DARK, BLUE, "logo-dark.svg"), (FIELD, ON_BLUE, "logo-on-blue.svg")):
        marks = "".join(at(s, colours) for s in show)
        rows += f'<div style="background:{bg};height:192px;display:flex;align-items:center;gap:28px;padding-left:40px">{marks}{img(files[name], 80, "margin-left:52px")}</div>'
    rows += '<div style="display:flex">' + "".join(
        f'<div style="background:{bg};flex:1;height:192px;display:flex;align-items:center;gap:28px;padding-left:40px">' + "".join(img(svg(mono(c)), s) for s in (24, 32, 48, 128)) + "</div>"
        for bg, c in (("#ffffff", "#000"), ("#000000", "#fff"))) + "</div>"
    zoom = "".join(f'<div style="background:{bg};flex:1;display:flex;gap:32px;align-items:center;justify-content:center">' + "".join(
        f'<img style="image-rendering:pixelated;width:{s * 5}px" src="data:image/png;base64,{b64encode(png(frames[i])).decode()}">' for i, s in enumerate(sizes[:4])) + "</div>" for bg in ("#ffffff", DARK))
    shot(f'<div style="width:1280px">{rows}<div style="display:flex;height:256px">{zoom}</div></div>', 1280, 1124).crop((0, 0, 1280, 1024)).convert("RGB").save(HERE / "preview.png", optimize=True)

    for src, dst in (("mark.svg", "crates/app/ui/assets/mark.svg"), ("mark.svg", "site/img/mark.svg"), ("logo.svg", "site/img/logo.svg"), ("logo-dark.svg", "site/img/logo-dark.svg"),
                     ("social-preview.png", "site/img/social-preview.png"), ("fynder.ico", "site/favicon.ico")):
        shutil.copyfile(HERE / src, ROOT / dst)
    # The error page is served for every address, so it carries the logo in itself.
    page = ROOT / "site/404.html"
    # The name takes the colour of the text, light or dark.
    logo = files["logo.svg"].replace('fill="#12182B"', 'fill="currentColor"').replace("<svg ", '<svg width="153" height="40" role="img" aria-label="Fynder" ', 1)
    page.write_text(re.sub(r"<svg .*</svg>", lambda _: logo, page.read_text(encoding="utf-8"), count=1, flags=re.S), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
