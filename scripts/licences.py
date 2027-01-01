#!/usr/bin/env python3
"""Writes the licences of everything that ends up in the package: licences.py package... > file"""
import json
import pathlib
import platform
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
target = platform.machine() + "-unknown-linux-gnu"
command = ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target]
metadata = json.loads(subprocess.check_output(command, cwd=ROOT))
packages = {package["id"]: package for package in metadata["packages"]}
nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}

wanted = [id for id, package in packages.items() if package["name"] in sys.argv[1:]]
used = set()
while wanted:
    id = wanted.pop()
    if id not in used:
        used.add(id)
        # Only what is linked in, not what is needed for building or testing.
        wanted += [d["pkg"] for d in nodes[id]["deps"] if any(kind["kind"] is None for kind in d["dep_kinds"])]

print((ROOT / "packaging/notices.txt").read_text())
texts = {}
missing = []
for package in sorted((packages[id] for id in used), key=lambda package: package["name"]):
    if package["source"] is None:
        continue  # ours, or TinyASR, which the notices above name
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "COPYRIGHT"))]
    name = f"{package['name']} {package['version']} ({package['license']})"
    if not files:
        missing.append(name)
    for file in files:
        texts.setdefault(file.read_text(errors="replace").strip(), []).append(name)
for text, names in texts.items():
    print("=" * 80, *names, "-" * 80, text, "", sep="\n")
if missing:
    print("=" * 80, "These name their licence, but come without its text:", *missing, sep="\n")
