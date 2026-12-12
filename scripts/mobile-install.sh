#!/usr/bin/env bash
# The phone app, built for release and installed on an iPhone connected to this Mac (cable or
# the same network, paired with Xcode once). After this the phone runs on its own, and takes
# the JavaScript published with `mise run mobile:update` the next time it is opened.
#
#   APPLE_TEAM_ID=XXXXXXXXXX scripts/mobile-install.sh [--device UDID]
#
# APPLE_TEAM_ID is the team whose Apple Development certificate signs it (Xcode → Settings →
# Accounts). The device is the first connected iPhone unless --device or IPHONE_UDID names one.
# A build is needed again only when the native side changes (a new native module, app.json's
# native settings, the Expo SDK): `mise run mobile:update` refuses nothing, but an update made
# for another native build never reaches this one.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/mobile/apps/app"
device="${IPHONE_UDID:-}"
while [ $# -gt 0 ]; do
	case $1 in
	--device) device=${2:?--device needs a UDID}; shift ;;
	-h | --help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
	*) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
	esac
	shift
done
team="${APPLE_TEAM_ID:?set APPLE_TEAM_ID to the team that signs the app (Xcode → Settings → Accounts)}"

if [ -z "$device" ]; then
	list="$(mktemp)"
	xcrun devicectl list devices --json-output "$list" > /dev/null
	device="$(python3 -c '
import json, sys
for d in json.load(open(sys.argv[1]))["result"]["devices"]:
    hw = d.get("hardwareProperties", {})
    if hw.get("platform") == "iOS" and hw.get("reality") == "physical" and hw.get("udid"):
        print(hw["udid"]); break
' "$list")"
	rm -f "$list"
	[ -n "$device" ] || { echo "no iPhone is connected: connect one, or pass --device UDID" >&2; exit 1; }
fi

out="${OROCHI_MOBILE_BUILD:-$root/.orochi/mobile-build}"
mkdir -p "$out"
[ -d "$root/mobile/node_modules" ] || (cd "$root/mobile" && npm ci)

echo "· native project (expo prebuild, pods)"
(cd "$app" && CI=1 npx expo prebuild -p ios --no-install) > "$out/prebuild.log" 2>&1 \
	|| { echo "prebuild failed; see $out/prebuild.log" >&2; exit 1; }
(cd "$app/ios" && pod install) > "$out/pods.log" 2>&1 \
	|| { echo "pod install failed; see $out/pods.log" >&2; exit 1; }

echo "· building for $device (Release; a few minutes)"
(cd "$app/ios" && xcodebuild -workspace Orochi.xcworkspace -scheme Orochi -configuration Release \
	-destination "id=$device" -derivedDataPath "$out/derived" \
	DEVELOPMENT_TEAM="$team" CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates build) \
	> "$out/xcodebuild.log" 2>&1 \
	|| { echo "the build failed; see $out/xcodebuild.log" >&2; tail -20 "$out/xcodebuild.log" >&2; exit 1; }

echo "· installing"
xcrun devicectl device install app --device "$device" \
	"$out/derived/Build/Products/Release-iphoneos/Orochi.app"
echo "installed on $device"
