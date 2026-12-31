#!/bin/bash
# Builds Myna.app on a Mac, signs it and zips it. The result is in build/.
#
#   scripts/build-app.sh
#
# SIGN_IDENTITY  who signs: the name of a certificate in your keychain. Without it the app is signed "ad hoc", which
#                is fine for trying it, but macOS then forgets its permissions at every new build (docs/SIGNING.md).
# BUNDLE_ID      another id for the app, for a fork. Without it: app.myna.personal
set -euo pipefail
cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] || { echo "This needs a Mac. On other systems: cargo test -p myna-core" >&2; exit 1; }
command -v cargo >/dev/null || { echo "Rust is missing. Get it from https://rustup.rs" >&2; exit 1; }
xcrun --find codesign >/dev/null 2>&1 || { echo "Apple's Command Line Tools are missing. Run: xcode-select --install" >&2; exit 1; }

IDENTITY="${SIGN_IDENTITY:--}"
ID="${BUNDLE_ID:-app.myna.personal}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)"
TARGETS="aarch64-apple-darwin"
[ "$(uname -m)" = arm64 ] || echo "Note: Myna is only built and tried on Apple chips so far. The result won't run on this Intel Mac."

SDK="$(xcrun --show-sdk-version)"
if [ "${SDK%%.*}" -lt 26 ]; then
  echo "Note: this Mac has the macOS $SDK SDK. The app builds, but macOS gives it the look from before macOS 26."
fi

for t in $TARGETS; do
  if command -v rustup >/dev/null; then rustup target add "$t" >/dev/null; fi
  cargo build --locked --target-dir target --release -p myna --target "$t"
done

APP="build/Myna.app"
rm -rf build/Myna.app "build/Myna-$VERSION.zip"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/aarch64-apple-darwin/release/Myna "$APP/Contents/MacOS/Myna"
cp packaging/AppIcon.icns packaging/MenuIcon.png packaging/SignOn.png packaging/SignWarn.png packaging/SignMark.png LICENSE THIRD-PARTY-NOTICES.txt "$APP/Contents/Resources/"
sed -e "s/@BUNDLE_ID@/$ID/" -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$(date -u +%Y%m%d%H%M)/" packaging/Info.plist > "$APP/Contents/Info.plist"
plutil -lint -s "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# The silent microphone, which the app can put on a Mac that has none (mic/mic.c). It is tested before it goes in.
MIC="$APP/Contents/Resources/MynaMic.driver"
mkdir -p "$MIC/Contents/MacOS"
cc -O1 -w mic/test.c -o build/mic-test -lm && build/mic-test
clang -arch arm64 -mmacosx-version-min=14.0 -Os -ffreestanding -fno-stack-protector -fvisibility=hidden \
  -Wall -Wextra -Wno-unused-parameter -Wno-logical-op-parentheses \
  -bundle -framework CoreFoundation mic/mic.c -o "$MIC/Contents/MacOS/MynaMic"
cp mic/Info.plist "$MIC/Contents/Info.plist"
codesign --force --sign "$IDENTITY" --identifier app.myna.mic --timestamp=none "$MIC"

codesign --force --sign "$IDENTITY" --identifier "$ID" --timestamp=none "$APP"
codesign --verify --strict "$APP"
ditto -c -k --keepParent "$APP" "build/Myna-$VERSION.zip"

echo
echo "Done: $APP and build/Myna-$VERSION.zip"
if [ "$IDENTITY" = - ]; then echo "Signed ad hoc. For permissions that last, see docs/SIGNING.md."; fi
