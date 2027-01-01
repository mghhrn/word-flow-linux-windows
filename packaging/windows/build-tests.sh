#!/bin/bash
# Builds the tests the same way as the installer, to run on Windows: build-tests.sh folder
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p "$1"
cargo build --release --locked -p wordflow-dev
cp "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release/dev.exe" "$1/"
cargo test --locked --no-run --message-format=json -p wordflow-core -p wordflow-packs -p wordflow-windows-app > /tmp/built.json
python3 - "$1" <<'PYTHON'
import json, shutil, sys

for line in open("/tmp/built.json"):
    built = json.loads(line)
    if built.get("executable") and built["profile"]["test"]:
        name = built["target"]["name"].replace("-", "_")
        shutil.copy(built["executable"], f"{sys.argv[1]}/{name}.exe")
PYTHON
ls -l "$1"
