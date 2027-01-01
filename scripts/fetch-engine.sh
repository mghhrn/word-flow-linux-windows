#!/bin/sh
# Run this once before building. Fetches TinyASR's source into vendor/ and the bundled models into models/, all at
# the versions the Mac app uses. Cargo could fetch the source itself, but would download the whole history.
set -eu
cd "$(dirname "$0")/.."

COMMIT=c2e03f26442ab2e4b9e14c3919a85eede2f86d84
if [ "$(cat vendor/tinyasr/COMMIT 2>/dev/null)" != "$COMMIT" ]; then
  rm -rf vendor/tinyasr
  git init -q vendor/tinyasr
  git -C vendor/tinyasr fetch -q --depth 1 --filter=blob:none https://github.com/dkaraush/tinyasr "$COMMIT"
  git -C vendor/tinyasr remote add origin https://github.com/dkaraush/tinyasr
  git -C vendor/tinyasr config remote.origin.promisor true
  git -C vendor/tinyasr sparse-checkout set --cone src
  git -C vendor/tinyasr checkout -q "$COMMIT"
  rm -rf vendor/tinyasr/.git
  echo "$COMMIT" > vendor/tinyasr/COMMIT
fi

BASE=https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models
if command -v sha256sum >/dev/null; then SUM="sha256sum"; else SUM="shasum -a 256"; fi
mkdir -p models

# name, SHA-256 of the gzipped file
fetch() {
  [ -f "models/$1" ] && return
  curl -fsSL "$BASE/$1.gz" -o "models/$1.gz"
  echo "$2  models/$1.gz" | $SUM -c - >/dev/null || { rm -f "models/$1.gz"; echo "Bad hash: $1" >&2; exit 1; }
  gzip -dc "models/$1.gz" > "models/$1.part"
  mv "models/$1.part" "models/$1"
  rm "models/$1.gz"
}
fetch en-ru-uk.tzf 5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53
fetch fa.tzf 88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f
fetch silero_vad.onnx 4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13
