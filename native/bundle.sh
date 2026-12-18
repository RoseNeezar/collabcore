#!/bin/sh
# Builds native/dist/CollabCore.app from the release binary.
set -eu
HERE="$(dirname "$0")"
APP="$HERE/dist/CollabCore.app"
# One version for the binary and Info.plist: VERSION from the caller (CI), else Cargo.toml.
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$HERE/Cargo.toml" | head -1)}"
# Keeps this machine's home path out of the shipped binary and guarantees the automation feature is off.
COLLABCORE_VERSION="$VERSION" RUSTFLAGS="--remap-path-prefix=$HOME=/build" cargo +1.100.1 build --release --no-default-features --manifest-path "$HERE/Cargo.toml"
/bin/rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$HERE/target/release/collabcore" "$APP/Contents/MacOS/CollabCore"

ICONSET="$(mktemp -d)/icon.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$HERE/../build/icon.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$HERE/../build/icon.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>CollabCore</string>
  <key>CFBundleDisplayName</key><string>CollabCore</string>
  <key>CFBundleIdentifier</key><string>dev.collabcore.app</string>
  <key>CFBundleExecutable</key><string>CollabCore</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>CollabCore reads the text of pages you paste, in your signed-in Chrome.</string>
</dict>
</plist>
EOF
codesign --force --sign - "$APP"
echo "$APP"
