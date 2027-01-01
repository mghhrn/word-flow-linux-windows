#!/usr/bin/env python3
"""Writes the licences of everything that ends up in the package: licences.py package... > file

--target names the system it is built for, and --also adds the licences of something that is not a crate."""
import argparse
import html
import json
import pathlib
import platform
import re
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("packages", nargs="+")
parser.add_argument("--target", default=platform.machine() + "-unknown-linux-gnu")
parser.add_argument("--also", nargs=2, action="append", default=[], metavar=("NAME", "FILE"))
arguments = parser.parse_args()
command = ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", arguments.target]
metadata = json.loads(subprocess.check_output(command, cwd=ROOT))
packages = {package["id"]: package for package in metadata["packages"]}
nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}

wanted = [id for id, package in packages.items() if package["name"] in arguments.packages]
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
for name, file in arguments.also:
    text = pathlib.Path(file).read_text(errors="replace")
    if file.endswith(".html"):
        text = re.sub(r"<(style|script).*?</\1>", "", text, flags=re.S)
        text = html.unescape(re.sub(r"<[^>]+>", "", text))
        text = re.sub(r"\n\s*\n\s*\n+", "\n\n", text)
    print("=" * 80, name, "-" * 80, text.strip(), "", sep="\n")
