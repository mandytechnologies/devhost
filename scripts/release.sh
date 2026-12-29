#!/bin/sh
# Builds a new DevHost version for in-app updates and (optionally) publishes it to GitHub Releases.
# Usage: ./scripts/release.sh 0.2.0 "What is new in this version"
#
# Needs ./scripts/setup-updates.sh to have been run once. Publishing needs the GitHub CLI
# (brew install gh, then gh auth login); without it the files are only written to ./release/
# and you can upload them to a new GitHub release yourself.
set -e
VER="$1"
NOTES="${2:-Bug fixes and improvements.}"
if [ -z "$VER" ]; then
  echo "Usage: ./scripts/release.sh VERSION \"notes\"   (for example: ./scripts/release.sh 0.2.0 \"Faster start\")" >&2
  exit 1
fi
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
KEY="${DEVHOST_UPDATER_KEY:-$HOME/.devhost-updater.key}"
CONF="$ROOT/crates/devhost-app/tauri.conf.json"
[ -f "$KEY" ] || { echo "No signing key at $KEY. Run ./scripts/setup-updates.sh first." >&2; exit 1; }
grep -q "REPLACE_WITH_PUBLIC_KEY" "$CONF" && { echo "Updates are not set up. Run ./scripts/setup-updates.sh first." >&2; exit 1; }

REPO="$(python3 -c "import json,re;e=json.load(open('$CONF'))['plugins']['updater']['endpoints'][0];m=re.match(r'https://(?:github.com|raw.githubusercontent.com)/([^/]+/[^/]+)/',e);print(m.group(1) if m else '')")"
[ -n "$REPO" ] || { echo "The update address in tauri.conf.json is not a GitHub address." >&2; exit 1; }

# Same version everywhere: the app, the command line tool, the engine.
python3 - "$ROOT" "$VER" <<'PY'
import json, re, sys
root, ver = sys.argv[1:3]
p = f"{root}/crates/devhost-app/tauri.conf.json"
c = json.load(open(p)); c["version"] = ver
json.dump(c, open(p, "w"), indent=2); open(p, "a").write("\n")
p = f"{root}/Cargo.toml"
t = open(p).read()
t = re.sub(r'(\[workspace\.package\][^\[]*?version = ")[^"]+(")', rf'\g<1>{ver}\g<2>', t, count=1, flags=re.S)
open(p, "w").write(t)
PY

command -v cargo >/dev/null 2>&1 || { echo "Rust is not installed. See the README." >&2; exit 1; }
cargo tauri --version >/dev/null 2>&1 || cargo install tauri-cli --version '^2' --locked
rustup target add aarch64-apple-darwin x86_64-apple-darwin

cd "$ROOT/crates/devhost-app"
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"
# Only the .app and its signed update archive are built by Tauri. Its own dmg step needs Finder
# permission and often fails, so the dmg is made below with hdiutil.
cargo tauri build --target universal-apple-darwin --bundles app --config '{"bundle":{"createUpdaterArtifacts":true}}'

OUT="$ROOT/target/universal-apple-darwin/release/bundle"
DEST="$ROOT/release"
rm -rf "$DEST"; mkdir -p "$DEST"
TARBALL="$(ls "$OUT"/macos/*.app.tar.gz | head -1)"
cp "$TARBALL" "$DEST/DevHost_${VER}_universal.app.tar.gz"
cp "$TARBALL.sig" "$DEST/DevHost_${VER}_universal.app.tar.gz.sig"
STAGE="$(mktemp -d)"
cp -R "$OUT/macos/DevHost.app" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "DevHost" -srcfolder "$STAGE" -ov -format UDZO "$DEST/DevHost_${VER}_universal.dmg" >/dev/null
rm -rf "$STAGE"

# latest.json: what installed apps read to learn that a new version exists.
python3 - "$DEST" "$VER" "$REPO" "$NOTES" <<'PY'
import datetime, json, sys
dest, ver, repo, notes = sys.argv[1:5]
sig = open(f"{dest}/DevHost_{ver}_universal.app.tar.gz.sig").read().strip()
url = f"https://github.com/{repo}/releases/download/v{ver}/DevHost_{ver}_universal.app.tar.gz"
entry = {"signature": sig, "url": url}
json.dump({
    "version": ver,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    # One universal build serves both kinds of Mac.
    "platforms": {"darwin-aarch64": entry, "darwin-x86_64": entry},
}, open(f"{dest}/latest.json", "w"), indent=2)
PY

echo
echo "Built version $VER. Files are in $DEST"
if command -v gh >/dev/null 2>&1; then
  printf "Publish v%s to github.com/%s now? [y/N] " "$VER" "$REPO"
  read ANSWER
  if [ "$ANSWER" = "y" ] || [ "$ANSWER" = "Y" ]; then
    gh release create "v$VER" "$DEST"/DevHost_${VER}_universal.dmg "$DEST"/DevHost_${VER}_universal.app.tar.gz "$DEST"/DevHost_${VER}_universal.app.tar.gz.sig "$DEST"/latest.json \
      --repo "$REPO" --title "DevHost $VER" --notes "$NOTES" --latest
    echo "Published. Installed copies of DevHost will offer this update."
    exit 0
  fi
fi
echo "To publish by hand: create a release tagged v$VER on github.com/$REPO and upload every file in $DEST."
echo "The release must be public and not a pre-release, so that /releases/latest finds it."
