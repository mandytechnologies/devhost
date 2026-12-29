#!/bin/sh
# One-time setup for in-app updates from GitHub Releases.
# Usage: ./scripts/setup-updates.sh your-github-name/devhost
#
# It makes the update signing key (kept in ~/.devhost-updater.key, never share it or commit it),
# and writes the matching public key and your GitHub address into tauri.conf.json.
# Rebuild the app afterwards with ./scripts/build-app.sh and install that build once;
# every later version can then be installed from inside the app.
set -e
REPO="$1"
if [ -z "$REPO" ] || [ "${REPO#*/}" = "$REPO" ]; then
  echo "Usage: ./scripts/setup-updates.sh GITHUB-USER/REPO   (for example: abdul/devhost)" >&2
  exit 1
fi
KEY="$HOME/.devhost-updater.key"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONF="$ROOT/crates/devhost-app/tauri.conf.json"
cd "$ROOT/crates/devhost-app"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust is not installed. See the README, then run this again." >&2
  exit 1
fi
if ! cargo tauri --version >/dev/null 2>&1; then
  echo "Installing the Tauri build tool (one time)..."
  cargo install tauri-cli --version '^2' --locked
fi

if [ -f "$KEY" ]; then
  echo "Using the existing signing key $KEY"
else
  # --ci makes a key with an empty password so releases can run without a prompt.
  cargo tauri signer generate --ci -w "$KEY"
  chmod 600 "$KEY"
fi
if [ ! -f "$KEY.pub" ]; then
  echo "Could not find $KEY.pub" >&2
  exit 1
fi

python3 - "$CONF" "$KEY.pub" "$REPO" <<'PY'
import json, sys
conf, pub, repo = sys.argv[1:4]
c = json.load(open(conf))
u = c.setdefault("plugins", {}).setdefault("updater", {})
u["pubkey"] = open(pub).read().strip()
u["endpoints"] = [f"https://github.com/{repo}/releases/latest/download/latest.json"]
json.dump(c, open(conf, "w"), indent=2)
open(conf, "a").write("\n")
print(f"Updates will come from https://github.com/{repo}/releases")
PY

echo
echo "Done. Back up $KEY somewhere safe (a password manager): without it you cannot publish updates"
echo "that existing installs will accept."
echo "Next: ./scripts/build-app.sh and install that build, then publish versions with ./scripts/release.sh"
