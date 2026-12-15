#!/bin/sh
export PATH="$HOME/.cargo/bin:$PATH"
set -eu

cd "$(dirname "$0")/.."

name="Claude Tyme"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
bundle="target/release/$name.app"
install="/Applications/$name.app"

cargo build --release

rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp target/release/claude-tyme "$bundle/Contents/MacOS/$name"
cp assets/AppIcon.icns "$bundle/Contents/Resources/AppIcon.icns"
cat > "$bundle/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$name</string>
    <key>CFBundleDisplayName</key>
    <string>$name</string>
    <key>CFBundleIdentifier</key>
    <string>local.claude-tyme</string>
    <key>CFBundleExecutable</key>
    <string>$name</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Text</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.text</string>
                <string>public.source-code</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Source Code</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>ts</string>
                <string>tsx</string>
                <string>scss</string>
                <string>vue</string>
                <string>rs</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
EOF
identity="Claude Tyme Local Signing"
if ! security find-identity -p codesigning | grep -q "\"$identity\""; then
  identity=-
  echo "Signed ad hoc: macOS permissions reset on each build. See \"Keeping macOS permissions\" in README.md."
fi
codesign --force --sign "$identity" "$bundle"

rm -rf "$install"
ditto "$bundle" "$install"
echo "Installed $install"
