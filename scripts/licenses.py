#!/usr/bin/env python3
"""Prints the licenses of every crate, font and icon in the app, as they ask of whoever hands out a build."""

import json
import pathlib
import subprocess
from collections import defaultdict

ROOT = pathlib.Path(__file__).resolve().parent.parent
NAMES = ("license", "licence", "copying", "notice", "copyright")


def crates():
    host = next(line.split()[1] for line in subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if line.startswith("host:"))
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host], cwd=ROOT))
    packages = {package["id"]: package for package in metadata["packages"]}
    links = {node["id"]: [dep["pkg"] for dep in node["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"])] for node in metadata["resolve"]["nodes"]}
    seen, todo = set(), [metadata["resolve"]["root"]]
    while todo:
        crate = todo.pop()
        if crate not in seen:
            seen.add(crate)
            todo += links[crate]
    return [packages[crate] for crate in seen if packages[crate]["source"]]


def main():
    # Hundreds of crates share a few texts to the letter.
    texts = defaultdict(list)
    for crate in crates():
        name = f"{crate['name']} {crate['version']} ({crate['license'] or 'see its file'})"
        files = [file for file in sorted(pathlib.Path(crate["manifest_path"]).parent.iterdir()) if file.is_file() and file.name.lower().startswith(NAMES)]
        for file in files:
            texts[file.read_text(errors="replace").strip()].append(name)
        if not files:
            texts[f"No text of its own; {crate['repository'] or 'https://crates.io/crates/' + crate['name']}"].append(name)
    for file in sorted((ROOT / "assets/fonts").glob("*/*")):
        if file.suffix != ".ttf":
            texts[file.read_text().strip()].append(f"The font {file.parent.name}")
    for text, names in sorted(texts.items(), key=lambda item: sorted(item[1])[0].lower()):
        print("\n".join(sorted(names, key=str.lower)), text, "=" * 80, sep="\n\n")


main()
