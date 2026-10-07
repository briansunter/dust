#!/bin/sh
# Reproducible macOS .app packaging for native/CUA verification.
# Local builds use cargo-storage; CI and other hosts use ordinary cargo.
# The output path is never created-overwritten or deleted: an existing
# file, directory, or dangling symlink is refused. Pass a fresh path.
set -eu
cd "$(dirname "$0")/.."
OUT="${1:-dist/Dust.app}"

# Refuse before doing anything: never delete caller data or prior bundles.
if [ -e "$OUT" ] || [ -L "$OUT" ]; then
    echo "error: refusing to overwrite existing output: $OUT" >&2
    echo "choose a fresh path or move the existing bundle aside yourself" >&2
    exit 1
fi

VERSION=""
META_JSON=""
if command -v cargo-storage >/dev/null 2>&1; then
    if command -v build-storage-check >/dev/null 2>&1; then
        build-storage-check
    fi
    BUILD_LOG=$(mktemp)
    if ! cargo-storage build --release --locked >"$BUILD_LOG" 2>&1; then
        cat "$BUILD_LOG" >&2
        rm -f "$BUILD_LOG"
        echo "error: cargo-storage build failed; not falling back" >&2
        exit 1
    fi
    MAP=$(grep -E '^native build:' "$BUILD_LOG" | sed 's/.*-> //' | tail -1)
    rm -f "$BUILD_LOG"
    if [ -z "$MAP" ]; then
        echo "error: could not determine launcher target dir" >&2
        exit 1
    fi
    BIN="$MAP/release/dust"
    META_JSON=$(cargo-storage metadata --no-deps --format-version 1 2>/dev/null) || META_JSON=""
else
    cargo build --release --locked
    BIN="target/release/dust"
    META_JSON=$(cargo metadata --no-deps --format-version 1 2>/dev/null) || META_JSON=""
fi
if [ ! -x "$BIN" ]; then
    echo "error: built executable missing or not executable: $BIN" >&2
    exit 1
fi
if [ -n "$META_JSON" ]; then
    VERSION=$(printf '%s' "$META_JSON" | python3 -c "import json,sys; print(json.load(sys.stdin)['packages'][0]['version'])") || VERSION=""
fi
case "$VERSION" in
    [0-9]*.[0-9]*) ;;
    *) VERSION="0.1.0" ;;
esac

mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp "$BIN" "$OUT/Contents/MacOS/dust"
cat > "$OUT/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Dust</string>
    <key>CFBundleIdentifier</key><string>art.dust.studio</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleExecutable</key><string>dust</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>CFBundleDocumentTypes</key>
    <array><dict>
        <key>CFBundleTypeName</key><string>Dust project</string>
        <key>CFBundleTypeExtensions</key><array><string>dust</string></array>
        <key>CFBundleTypeRole</key><string>Editor</string>
    </dict></array>
</dict>
</plist>
EOF
if command -v codesign >/dev/null 2>&1; then
    codesign -s - --force --deep "$OUT" 2>/dev/null || echo "note: ad-hoc codesign failed; right-click Open on first launch"
else
    echo "note: codesign unavailable; right-click Open on first launch"
fi
"$OUT/Contents/MacOS/dust" --help >/dev/null
echo "packaged $OUT"
