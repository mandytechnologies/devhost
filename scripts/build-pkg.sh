#!/bin/sh
# Makes one installer, dist/DevHost-<version>.pkg, holding the DevHost app and the
# `devhost` Terminal command, for Intel and Apple Silicon. The Mac that installs it
# does not need Rust or Cargo. Run from the project folder: ./scripts/build-pkg.sh
set -e
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

# The app (also adds the Intel and Apple Silicon build targets).
./scripts/build-app.sh

# The Terminal command, for both kinds of Mac.
cargo build --release -p devhost-cli --target aarch64-apple-darwin --target x86_64-apple-darwin

VERSION=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' crates/devhost-app/tauri.conf.json | head -1)
APP=target/universal-apple-darwin/release/bundle/macos/DevHost.app
PKG="dist/DevHost-$VERSION.pkg"

rm -rf dist/root dist/scripts
mkdir -p dist/root/Applications dist/root/usr/local/bin dist/scripts
ditto "$APP" dist/root/Applications/DevHost.app
lipo -create -output dist/root/usr/local/bin/devhost \
  target/aarch64-apple-darwin/release/devhost \
  target/x86_64-apple-darwin/release/devhost
chmod 755 dist/root/usr/local/bin/devhost

# A local signature (not an Apple Developer ID), which Apple Silicon Macs expect.
codesign --force --sign - dist/root/usr/local/bin/devhost
codesign --force --deep --sign - dist/root/Applications/DevHost.app

# Give the app to the person logged in, so DevHost can update itself later.
cat > dist/scripts/postinstall <<'POST'
#!/bin/sh
USER_NAME=$(stat -f%Su /dev/console)
if [ -n "$USER_NAME" ] && [ "$USER_NAME" != "root" ]; then
  chown -R "$USER_NAME":admin /Applications/DevHost.app
fi
exit 0
POST
chmod 755 dist/scripts/postinstall

# Always install into /Applications, replacing whatever copy is there.
pkgbuild --analyze --root dist/root dist/components.plist
plutil -replace 0.BundleIsRelocatable -bool NO dist/components.plist
plutil -replace 0.BundleIsVersionChecked -bool NO dist/components.plist

pkgbuild --root dist/root --component-plist dist/components.plist --scripts dist/scripts \
  --identifier com.devhost.pkg --version "$VERSION" --install-location / "$PKG"

rm -rf dist/root dist/scripts dist/components.plist
echo
echo "Done: $PKG"
echo "Copy it to any Mac and open it. No Rust or Cargo is needed there."
