#!/bin/bash
# Builds the package. Runs inside Ubuntu 26.04: packaging/build-deb.sh [suffix, such as ~probe1]
set -euo pipefail
cd "$(dirname "$0")/.."
suffix=${1:-}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)$suffix
arch=$(dpkg --print-architecture)
target=${CARGO_TARGET_DIR:-target}

cargo build --release --locked -p wordflow-linux-app -p wordflow-keywatch

# The build folder is made outside the repository, where file permissions are certain.
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
put() { install -D -m "$1" "$2" "$root$3"; }
put 755 "$target/release/word-flow" /usr/bin/word-flow
put 755 "$target/release/word-flow-keywatch" /usr/libexec/word-flow-keywatch
strip "$root/usr/bin/word-flow" "$root/usr/libexec/word-flow-keywatch"
put 644 packaging/word-flow-keywatch.service /usr/lib/systemd/system/word-flow-keywatch.service
put 644 packaging/sysusers.conf /usr/lib/sysusers.d/word-flow.conf
put 644 packaging/io.github.mghhrn.wordflow.desktop /usr/share/applications/io.github.mghhrn.wordflow.desktop
put 644 packaging/io.github.mghhrn.wordflow.svg /usr/share/icons/hicolor/scalable/apps/io.github.mghhrn.wordflow.svg
for file in gnome-extension/*; do
    put 644 "$file" "/usr/share/gnome-shell/extensions/wordflow@mghhrn.github.io/$(basename "$file")"
done
for model in en-ru-uk.tzf fa.tzf silero_vad.onnx; do
    put 644 "models/$model" "/usr/share/word-flow/models/$model"
done
put 644 testdata/jfk.wav /usr/share/word-flow/test/jfk.wav
mkdir -p "$root/usr/share/doc/word-flow"
python3 scripts/licences.py wordflow-linux-app wordflow-keywatch > "$root/usr/share/doc/word-flow/copyright"
chmod 644 "$root/usr/share/doc/word-flow/copyright"

# What the two programs are linked against, with the versions they need.
work=$(mktemp -d)
mkdir -p "$work/debian"
echo "Source: word-flow" > "$work/debian/control"
libraries=$(cd "$work" && dpkg-shlibdeps -O "$root/usr/bin/word-flow" "$root/usr/libexec/word-flow-keywatch" 2>/dev/null |
    sed -n 's/^shlibs:Depends=//p')
rm -rf "$work"
[ -n "$libraries" ]

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: word-flow
Version: $version
Architecture: $arch
Maintainer: Word Flow <noreply@github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libraries, gnome-shell (>= 50~), gnome-shell (<< 51~), systemd, xwayland, pipewire
Section: utils
Priority: optional
Homepage: https://github.com/mghhrn/word-flow-linux-windows
Description: private dictation: hold a key, speak, release
 Speech is recognized on this computer. Nothing you say is saved or sent.
CONTROL
for script in postinst prerm postrm; do
    install -m 755 "packaging/$script" "$root/DEBIAN/$script"
done
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)

mkdir -p dist
file=dist/word-flow_${version}_$arch.deb
dpkg-deb --root-owner-group -Zxz --build "$root" "$file" >/dev/null
(cd dist && sha256sum "$(basename "$file")" > "$(basename "$file").sha256")
ls -l "$file"
