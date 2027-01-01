#!/bin/bash
# Builds the installer. Runs inside the image of the Dockerfile beside it:
#   docker build -t wordflow-windows packaging/windows
#   docker run --rm -v "$PWD":/src -w /src wordflow-windows packaging/windows/build-installer.sh
# The same source gives the same file, so that the one tested by CI can be compared with any other.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release
# In CI the files belong to another user than the one in the container.
git config --global --add safe.directory "$PWD"
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH

export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-arg=-Wl,--no-insert-timestamp"
cargo build --release --locked --target x86_64-pc-windows-gnu -p wordflow-windows-app

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/models" "$stage/test"
x86_64-w64-mingw32-strip -o "$stage/word-flow.exe" "$target/word-flow.exe"
# Nothing may be needed that Windows does not have.
if x86_64-w64-mingw32-objdump -p "$stage/word-flow.exe" | grep -i 'DLL Name: lib'; then
    echo "The program needs a library of the compiler" >&2
    exit 1
fi
cp packaging/windows/word-flow.ico packaging/windows/welcome.bmp "$stage/"
cp testdata/jfk.wav "$stage/test/"
# Every bundled pack, as the app itself lists them.
packs=$(sed -n 's/^pub const BUNDLED_PACKS.*= \[\(.*\)\];/\1/p' crates/core/src/catalogue.rs | tr -d '" ' | tr ',' ' ')
[ -n "$packs" ]
for model in $(printf '%s.tzf ' $packs) silero_vad.onnx; do
    cp "models/$model" "$stage/models/"
    echo "Delete \"\$INSTDIR\\models\\$model\"" >> "$stage/models.nsh"
done
documents=$(rustc --print sysroot)/share/doc/rust
python3 scripts/licences.py --target x86_64-pc-windows-gnu \
    --also "Rust standard library" "$documents/COPYRIGHT-library.html" \
    --also "MinGW-w64 runtime" /usr/share/doc/mingw-w64-common/copyright \
    --also "GCC runtime library, used under the GCC Runtime Library Exception" /usr/share/doc/gcc-mingw-w64-base/copyright \
    --also "NSIS, which made the installer" /usr/share/doc/nsis/copyright \
    wordflow-windows-app | sed 's/\r$//; s/$/\r/' > "$stage/licences.txt"
find "$stage" -exec touch -d "@$SOURCE_DATE_EPOCH" {} +

mkdir -p dist
file=Word-Flow-Setup-$version.exe
makensis -V2 -WX -DSTAGE="$stage" -DVERSION="$version" -DSIZE="$(du -sk "$stage" | cut -f1)" \
    -DOUTPUT="$PWD/dist/$file" packaging/windows/installer.nsi
(cd dist && sha256sum "$file" | tee "$file.sha256")
ls -l "dist/$file"
