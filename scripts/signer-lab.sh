#!/bin/bash
# The lab and the release build share no output path, identifier or signing fallback.
set -euo pipefail
umask 077
root=$(cd "$(dirname "$0")/.." && pwd)
bundle=com.nivek3.keylet.signerlab
fail() { printf '%s\n' "$1" >&2; exit 1; }
usage='signer-lab.sh build OUTPUT | sign OUTPUT IDENTITY_SHA1 PROFILE | check OUTPUT | start OUTPUT'
[[ $# -ge 2 ]] || fail "$usage"
mode=$1
out=$2
[[ "$out" = /* && ! -L "$out" ]] || fail 'Use an absolute, non-symlink lab directory.'
app="$out/Keylet Signer Lab.app"
if [[ "$mode" = build ]]; then
  [[ $# = 2 && ! -e "$out" ]] || fail 'Build requires a fresh output directory.'
  : "${CARGO_TARGET_DIR:?Set an isolated absolute CARGO_TARGET_DIR}"
  [[ "$CARGO_TARGET_DIR" = /* ]] || fail 'Expected absolute CARGO_TARGET_DIR.'
  export MACOSX_DEPLOYMENT_TARGET=14.0
  cd "$root"
  cargo build --locked --offline --release -p wallet-app --features signer-lab --bin keylet
  mkdir "$out"
  cp "$CARGO_TARGET_DIR/release/keylet" "$out/keylet"
  cp scripts/{signer-lab.sh,prepare-bundle.py} "$out/"
  cp crates/app/assets/AppIcon.icns "$out/"
  cargo metadata --no-deps --format-version 1 --locked --offline |
    /usr/bin/python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="wallet-app"))' > "$out/version"
  (cd "$out" && shasum -a 256 keylet signer-lab.sh prepare-bundle.py AppIcon.icns version > SHA256SUMS)
  echo 'Built lab inputs only. Signing and interactive verification are still required.'
  exit 0
fi
case "$mode" in
  sign)
    [[ $# = 4 ]] || fail 'Specify a test identity fingerprint, dedicated profile.'
    identity=$3
    profile=$4
    [[ "$identity" =~ ^[[:xdigit:]]{40}$ ]] || fail 'Use the test certificate SHA-1 fingerprint.'
    [[ "$profile" = /* && -f "$profile" && ! -L "$profile" ]] || fail 'Dedicated macOS profile missing.'
    [[ ! -e "$app" && ! -L "$app" ]] || fail 'Existing lab app will not be overwritten.'
    ;;
  check|start)
    [[ $# = 2 && -d "$app" && ! -L "$app" && -f "$app/Contents/embedded.provisionprofile" ]] || fail 'No signed lab app. Run the sign step first.'
    ;;
  *) fail "$usage" ;;
esac
(cd "$out" && /usr/bin/shasum -a 256 -c SHA256SUMS)
if [[ "$mode" = sign ]]; then
  /usr/bin/security find-identity -v -p codesigning | grep -iF "$identity" >/dev/null || fail 'Matching development identity unavailable.'
  stage=$(mktemp -d "$out/.sign.XXXXXXXX")
  trap 'rm -rf "$stage"' EXIT
  draft="$stage/Keylet Signer Lab.app"
  mkdir -p "$draft/Contents/MacOS"
  /usr/bin/security cms -D -i "$profile" -o "$stage/profile.plist"
  /usr/bin/python3 "$out/prepare-bundle.py" "$stage/profile.plist" "$bundle" "$draft" "$(cat "$out/version")" "$identity"
  cp "$profile" "$draft/Contents/embedded.provisionprofile"
  cp "$out/keylet" "$draft/Contents/MacOS/"
  /usr/bin/codesign --force --sign "$identity" --options runtime --timestamp=none --entitlements "$stage/entitlements.plist" "$draft"
  /usr/bin/codesign --verify --strict "$draft"
  mv "$draft" "$app"
fi
/usr/bin/codesign --verify --strict "$app"
[[ $(/usr/bin/plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") = "$bundle" ]] || fail 'Not the lab bundle.'
"$app/Contents/MacOS/keylet" check-signing
if [[ "$mode" = start ]]; then
  /usr/bin/open "$app"
fi
