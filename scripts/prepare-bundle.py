"""Prepare only public bundle/signing metadata. Does not read any wallet."""
import datetime
import hashlib
import pathlib
import plistlib
import re
import shutil
import sys

profile_path, bundle_id, app_path, version, *extra = sys.argv[1:]
lab = bundle_id == "com.nivek3.keylet.signerlab"
if len(extra) != int(lab):
    raise SystemExit("Use signer-lab.sh and an explicit lab certificate for the lab only")
if not re.fullmatch(r"[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+", bundle_id):
    raise SystemExit("Invalid bundle id")
if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version):
    raise SystemExit("App version must be a numeric major.minor.patch version")
with open(profile_path, "rb") as source:
    profile = plistlib.load(source)
expiration = profile.get("ExpirationDate")
if not expiration or expiration <= datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None):
    raise SystemExit("Provisioning profile is expired or invalid")
entitlements = profile.get("Entitlements", {})
allowed_id = entitlements.get("com.apple.application-identifier", "")
prefixes = profile.get("ApplicationIdentifierPrefix", [])
teams = profile.get("TeamIdentifier", [])
if len(prefixes) != 1 or len(teams) != 1:
    raise SystemExit("Expected one app identifier prefix and team")
app_id = prefixes[0] + "." + bundle_id


def allows(pattern, value):
    return pattern == value or (pattern.endswith(".*") and value.startswith(pattern[:-1]))


if lab:
    if allowed_id != app_id or not profile.get("ProvisionedDevices"):
        raise SystemExit("Expected a device-bound profile for the dedicated lab bundle")
    # Apple identifies code signing identities by their SHA-1 certificate fingerprint.
    if not any(hashlib.sha1(cert).hexdigest() == extra[0].lower()
               for cert in profile.get("DeveloperCertificates", [])):
        raise SystemExit("The test certificate is not authorized by this profile")
if not allows(allowed_id, app_id):
    raise SystemExit("Profile does not authorize this bundle id")
if not any(allows(group, app_id) for group in entitlements.get("keychain-access-groups", [])):
    raise SystemExit("Profile does not authorize the app's private keychain group")
app = pathlib.Path(app_path)
info = {
    "CFBundleIdentifier": bundle_id,
    "CFBundleName": "Keylet",
    "CFBundleDisplayName": "Keylet",
    "CFBundleExecutable": "keylet",
    "CFBundleIconFile": "AppIcon.icns",
    "CFBundlePackageType": "APPL",
    "CFBundleVersion": version,
    "CFBundleShortVersionString": version,
    "LSMinimumSystemVersion": "14.0",
    "LSUIElement": False,
    "WalletAccessGroup": app_id,
}
if lab:
    info["CFBundleName"] = info["CFBundleDisplayName"] = "Keylet Signer Lab"
signed_entitlements = {
    "com.apple.application-identifier": app_id,
    "com.apple.developer.team-identifier": teams[0],
    "keychain-access-groups": [app_id],
}
resources = app / "Contents/Resources"
resources.mkdir(parents=True, exist_ok=True)
source_dir = pathlib.Path(__file__).resolve().parent
icon = source_dir / "AppIcon.icns" if lab else source_dir.parent / "crates/app/assets/AppIcon.icns"
shutil.copyfile(icon, resources / "AppIcon.icns")
for path, value in [(app / "Contents/Info.plist", info),
                    (app.parent / "entitlements.plist", signed_entitlements)]:
    with path.open("wb") as destination:
        plistlib.dump(value, destination)
