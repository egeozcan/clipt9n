#!/usr/bin/env bash
set -euo pipefail

readonly arm_target="aarch64-apple-darwin"
readonly intel_target="x86_64-apple-darwin"

cargo build --locked --release
CARGO_BUNDLE_SKIP_BUILD=1 cargo bundle --release --format osx
cargo build --locked --release --target "$arm_target"
cargo build --locked --release --target "$intel_target"

app_path="$(find target/release/bundle/osx -maxdepth 1 -name 'clipt9n.app' -type d | head -n 1)"
if [[ -z "$app_path" ]]; then
  echo "clipt9n.app not found under target/release/bundle/osx" >&2
  exit 1
fi

lipo -create \
  "target/$arm_target/release/clipt9n" \
  "target/$intel_target/release/clipt9n" \
  -output "$app_path/Contents/MacOS/clipt9n"
lipo -info "$app_path/Contents/MacOS/clipt9n"

plist="$app_path/Contents/Info.plist"
/usr/libexec/PlistBuddy -c 'Delete :LSUIElement' "$plist" >/dev/null 2>&1 || true
/usr/libexec/PlistBuddy -c 'Add :LSUIElement bool true' "$plist"
/usr/libexec/PlistBuddy -c 'Delete :LSBackgroundOnly' "$plist" >/dev/null 2>&1 || true
/usr/libexec/PlistBuddy -c 'Add :LSBackgroundOnly bool false' "$plist"
# For the dialog in which macOS asks whether the app may record the screen. Some
# versions may not show it.
/usr/libexec/PlistBuddy -c 'Delete :NSScreenCaptureUsageDescription' "$plist" >/dev/null 2>&1 || true
/usr/libexec/PlistBuddy -c 'Add :NSScreenCaptureUsageDescription string clipt9n reads the text in the area you select. The picture is read on this Mac and deleted right away.' "$plist"

# Signing identity: CODESIGN_IDENTITY wins when set ("-" forces an ad-hoc
# signature). Otherwise the first "Developer ID Application" identity in the
# keychain is used, falling back to ad-hoc when none exists (e.g. CI). A
# Developer ID signature gives the app a stable designated requirement, so
# macOS keeps Accessibility permission across rebuilds. It is not notarized.
identity="${CODESIGN_IDENTITY:-}"
if [[ -z "$identity" ]]; then
  identity="$(security find-identity -v -p codesigning 2>/dev/null \
    | awk -F'"' '/"Developer ID Application: / { print $2; exit }')"
fi

if [[ -z "$identity" || "$identity" == "-" ]]; then
  echo "Signing ad-hoc (no Developer ID Application identity found)" >&2
  codesign --force --deep --sign - "$app_path"
else
  echo "Signing with: $identity" >&2
  codesign --force --deep --options runtime --timestamp \
    --sign "$identity" "$app_path"
fi
codesign --verify --deep --strict "$app_path"
echo "$app_path"
