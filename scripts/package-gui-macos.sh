#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
profile="${1:-debug}"

case "$profile" in
    debug|release) ;;
    *)
        echo "usage: $0 [debug|release]" >&2
        exit 2
        ;;
esac

binary="$repo_root/target/$profile/gd-gui"
bundle="$repo_root/target/$profile/gd-gui.app"
contents="$bundle/Contents"

if [[ ! -x "$binary" ]]; then
    echo "GUI binary not found or not executable: $binary" >&2
    build_command="cargo build -p gd-gui"
    if [[ "$profile" == release ]]; then
        build_command+=" --release"
    fi
    echo "build it first with: $build_command" >&2
    exit 1
fi

mkdir -p "$contents/MacOS"
cp "$binary" "$contents/MacOS/gd-gui"
cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>gdmm improve</string>
    <key>CFBundleExecutable</key>
    <string>gd-gui</string>
    <key>CFBundleIdentifier</key>
    <string>com.mycsina.gdmm</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>gdmm improve</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleVersion</key>
    <string>0.1.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
PLIST

echo "$bundle"
