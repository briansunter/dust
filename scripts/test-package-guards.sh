#!/bin/sh
# Guard test for package-macos-app.sh: an existing directory, file,
# dangling symlink, or live symlink at the output path is refused, its
# contents are preserved byte-for-byte, and no build is invoked.
# Uses a fake cargo-storage that records invocations; never touches
# dist/ or real bundles. Portable sh for macOS/Linux CI.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

FAKEBIN="$TMP/bin"
mkdir -p "$FAKEBIN"
cat > "$FAKEBIN/cargo-storage" <<'EOF'
#!/bin/sh
echo "BUILD INVOKED" >> "$GUARD_SENTINEL"
exit 0
EOF
chmod +x "$FAKEBIN/cargo-storage"
PATH="$FAKEBIN:$PATH"
export PATH
export GUARD_SENTINEL="$TMP/sentinel"

PASS=0
check_refused() {
    desc="$1"
    out="$2"
    if sh "$ROOT/scripts/package-macos-app.sh" "$out" >"$TMP/out.log" 2>&1; then
        echo "FAIL ($desc): packaging unexpectedly succeeded" >&2
        exit 1
    fi
    if ! grep -q "refusing to overwrite" "$TMP/out.log"; then
        echo "FAIL ($desc): refusal diagnostic missing" >&2
        cat "$TMP/out.log" >&2
        exit 1
    fi
    if [ -e "$GUARD_SENTINEL" ]; then
        echo "FAIL ($desc): build was invoked despite refusal" >&2
        exit 1
    fi
    PASS=$((PASS + 1))
    echo "ok ($desc): refused, preserved, no build"
}

# 1. Existing directory with a marker file inside.
mkdir -p "$TMP/existing-dir.app/Contents"
echo "keep me" > "$TMP/existing-dir.app/Contents/marker.txt"
check_refused "directory" "$TMP/existing-dir.app"
[ "$(cat "$TMP/existing-dir.app/Contents/marker.txt")" = "keep me" ]

# 2. Existing regular file.
echo "precious bytes" > "$TMP/existing-file.app"
check_refused "file" "$TMP/existing-file.app"
[ "$(cat "$TMP/existing-file.app")" = "precious bytes" ]

# 3. Dangling symlink (points nowhere; -e is false, -L is true).
ln -s "$TMP/nowhere-at-all" "$TMP/dangling.app"
check_refused "dangling symlink" "$TMP/dangling.app"
[ -L "$TMP/dangling.app" ] && [ ! -e "$TMP/dangling.app" ]

# 4. Live symlink to a real directory: target must survive untouched.
mkdir -p "$TMP/real-target"
echo "target data" > "$TMP/real-target/data.txt"
ln -s "$TMP/real-target" "$TMP/live-link.app"
check_refused "live symlink" "$TMP/live-link.app"
[ -L "$TMP/live-link.app" ]
[ "$(cat "$TMP/real-target/data.txt")" = "target data" ]

echo "pass: $PASS refusal guards held, build never invoked"
