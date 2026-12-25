#!/usr/bin/env python3
"""Writes latest.json, which Fynder reads to see whether there is a new version (docs/UPDATE.md).

    gh api repos/<owner>/<repo>/releases/latest > release.json
    gh release download <tag> --pattern SHA256SUMS.txt
    python scripts/latest-json.py release.json SHA256SUMS.txt site/latest.json

Stops when the release is not fit to be offered: a missing file, or a digest of GitHub that differs from
SHA256SUMS.txt. Run by .github/workflows/pages.yml.
"""
import json
import re
import sys

FILES = {"setup": "Fynder-Setup.exe", "portable": "Fynder-Portable.zip"}
# Fynder downloads no more than this.
MOST = 64 * 1024 * 1024


def latest(release, sums):
    """The content of latest.json, from the answer of GitHub and the text of SHA256SUMS.txt."""
    tag = release.get("tag_name", "")
    match = re.fullmatch(r"v([0-9]+\.[0-9]+\.[0-9]+)", tag)
    if not match or release.get("prerelease") or release.get("draft"):
        raise ValueError(f"'{tag}' is not a normal release")
    listed = {}
    for line in sums.splitlines():
        parts = line.split()
        if len(parts) == 2:
            listed[parts[1].lstrip("*")] = parts[0].lower()
    assets = {asset["name"]: asset for asset in release.get("assets", [])}
    out = {"version": match[1]}
    for kind, name in FILES.items():
        if name not in assets:
            raise ValueError(f"{tag} has no {name}")
        if name not in listed:
            raise ValueError(f"SHA256SUMS.txt of {tag} has no line for {name}")
        size = assets[name].get("size", 0)
        if not 0 < size <= MOST:
            raise ValueError(f"{name} has {size} bytes; Fynder takes up to {MOST}")
        digest = re.fullmatch(r"sha256:([0-9a-f]{64})", assets[name].get("digest") or "")
        if not digest:
            raise ValueError(f"GitHub names no SHA-256 for {name}")
        if digest[1] != listed[name]:
            raise ValueError(f"{name}: GitHub says {digest[1]}, SHA256SUMS.txt says {listed[name]}")
        out[kind] = {"size": size, "sha256": digest[1]}
    return out


def main():
    release, sums, out = sys.argv[1:]
    with open(release, encoding="utf-8") as f:
        release = json.load(f)
    with open(sums, encoding="utf-8-sig") as f:
        sums = f.read()
    try:
        content = latest(release, sums)
    except ValueError as error:
        sys.exit(f"::error::latest.json was not written: {error}")
    text = json.dumps(content, separators=(",", ":"))
    with open(out, "w", encoding="ascii", newline="\n") as f:
        f.write(text + "\n")
    print(text)


if __name__ == "__main__":
    main()
