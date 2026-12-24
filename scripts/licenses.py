"""Writes THIRD-PARTY-LICENSES.txt: the licence texts of every library that is part of fynder.exe.

    python scripts/licenses.py

Run it after a change of Cargo.lock. It reads the sources that cargo has already downloaded.
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"


def cargo(*args):
    run = subprocess.run(["cargo", *args, "--locked"], cwd=ROOT, stdout=subprocess.PIPE, check=True)
    return run.stdout.decode("utf-8")


meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
packages = {(p["name"], p["version"]): p for p in meta["packages"]}
members = {i for i, p in packages.items() if p["source"] is None}
# Only `cargo tree` knows which optional libraries the chosen features bring in. Build-time libraries
# are not in the program. Procedural macros are listed, because their output can contain code of theirs.
tree = cargo("tree", "-p", "fynder", "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}")
seen = {(name, version[1:]) for name, version, *_ in (line.split() for line in tree.splitlines() if line)}
# A build script turns the readings in this one into a table that is part of the program.
seen |= {i for i in packages if i[0] == "pinyin"}

texts, without = {}, []
for i in sorted(seen - members):
    p = packages[i]
    folder = pathlib.Path(p["manifest_path"]).parent
    names = ("licen", "copying", "copyright", "notice", "unlicense")
    files = [f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(names)]
    if (folder / "LICENSES").is_dir():
        files += [f for f in (folder / "LICENSES").iterdir() if f.is_file()]
    label = f'{p["name"]} {p["version"]} ({p["license"] or "see its files"})'
    if not files:
        without.append(f'{label}  {p["repository"] or ""}'.rstrip())
    for f in sorted(files):
        text = f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        # Layout differences do not make another licence.
        texts.setdefault(" ".join(text.split()), (text, []))[1].append(label)

line = "=" * 100
out = [
    "Fynder contains the libraries below. Their licences ask for these texts to come with the program.",
    "The interface is made with Slint (https://slint.dev), used under the Slint Royalty-free License.",
    "Made by scripts/licenses.py.",
]
for text, users in sorted(texts.values(), key=lambda t: (-len(t[1]), t[1][0])):
    out += ["", line, "Used by: " + ", ".join(sorted(set(users))), line, "", text]
if without:
    out += ["", line, "These name a licence but ship no licence file:", line, "", *without]
target = ROOT / "THIRD-PARTY-LICENSES.txt"
target.write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
print(f"{target.name}: {len(seen - members)} libraries, {len(texts)} texts, {len(without)} without a file, "
      f"{target.stat().st_size // 1024} KB", file=sys.stderr)
