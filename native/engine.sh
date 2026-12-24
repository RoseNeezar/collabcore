#!/bin/sh
# Prints the folder of the unpacked coding engine that engine.lock names. Downloads and checks it the first time.
# COLLABCORE_ENGINE_ARCHIVE=<path> uses a local archive instead, without the hash check.
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
version="$(sed -n 's/^version=//p' "$HERE/engine.lock")"
sha256="$(sed -n 's/^sha256=//p' "$HERE/engine.lock")"
NAME="collabcore-engine-$version-darwin-arm64"
CACHE="$HERE/target/engine"
ARCHIVE="${COLLABCORE_ENGINE_ARCHIVE:-}"
mkdir -p "$CACHE"
if [ -z "$ARCHIVE" ]; then
  ARCHIVE="$CACHE/$NAME.tar.gz"
  if ! echo "$sha256  $ARCHIVE" | shasum -a 256 -c - >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$ARCHIVE.part" "https://github.com/RoseNeezar/collabcore-engine/releases/download/v$version/$NAME.tar.gz"
    echo "$sha256  $ARCHIVE.part" | shasum -a 256 -c - >&2
    mv "$ARCHIVE.part" "$ARCHIVE"
  fi
fi
# One unpacked copy per archive.
OUT="$CACHE/$(shasum -a 256 "$ARCHIVE" | cut -c1-16)"
if [ ! -d "$OUT" ]; then
  /bin/rm -rf "$OUT.part"
  mkdir "$OUT.part"
  tar -xzf "$ARCHIVE" -C "$OUT.part"
  mv "$OUT.part" "$OUT"
fi
BIN="$(ls "$OUT"/collabcore-engine "$OUT"/*/collabcore-engine 2>/dev/null | head -1)"
[ -f "$BIN" ] || { echo "$ARCHIVE has no collabcore-engine" >&2; exit 1; }
dirname "$BIN"
