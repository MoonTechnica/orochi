#!/usr/bin/env bash
# The desktop window and the phone app, together on this Mac: no Tailscale, no phone.
#
#   scripts/dev-mobile.sh [--fresh] [--data DIR] [--sim UDID] [--no-window]
#
# The window is a debug build of this tree, with a data directory and a configuration of its
# own (`.orochi/dev/`, seeded with the demo conversations), so the installed Orochi and its
# conversations are never touched. Its phone server listens on 127.0.0.1 (the simulator shares
# the Mac's loopback), and the app is the development build in an iOS simulator, its JavaScript
# from Metro, paired with the window by a deep link the window writes at start.
#
#   --fresh      throw the dev data away and seed the demo again
#   --data DIR   use this data directory instead (its config is still the dev one)
#   --sim UDID   this simulator (default: SIM_UDID, else the newest available iPhone 17)
#   --no-window  the phone only, against `orochi-remote` on the same data (no webview)
#   --rebuild-app  build the app's native side again (it is, by itself, when its packages change)
#
# Edits: the window's HTML/JS/CSS are built into the binary, so stop and run again; the app's
# JavaScript reloads by itself (Cmd-R in the simulator reloads by hand). Logs: .orochi/dev/logs/.
# The browser is off in the dev configuration: the agents' and the window's tab run on
# orochi-servo, which is not run on this Mac.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
home="${OROCHI_DEV_HOME:-$root/.orochi/dev}"
port="${OROCHI_DEV_PORT:-47830}"
# A debug build of the app loads its JavaScript from localhost:8081, so Metro is there.
metro_port=8081
udid="${SIM_UDID:-}"
data=""
fresh=""
rebuild=""
window=1
while [ $# -gt 0 ]; do
	case $1 in
	--fresh) fresh=1 ;;
	--data) data=${2:?--data needs a directory}; shift ;;
	--sim) udid=${2:?--sim needs a simulator UDID}; shift ;;
	--no-window) window="" ;;
	--rebuild-app) rebuild=1 ;;
	-h | --help) sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
	*) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
	esac
	shift
done

[ -z "$fresh" ] || rm -rf "$home"
mkdir -p "$home/logs" "$home/config"
logs="$home/logs"

# Only what this run started is stopped, and the simulator only if this run booted it.
pids=""
booted=""
cleanup() {
	trap - EXIT INT TERM
	for p in $pids; do
		pkill -P "$p" 2>/dev/null || true
		kill "$p" 2>/dev/null || true
	done
	[ -z "$booted" ] || xcrun simctl shutdown "$udid" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

echo "· building the CLI, the window and orochi-remote"
"$root/scripts/sidecar.sh" > /dev/null
(cd "$root/desktop/src-tauri" && cargo build --locked --bins)
bin="$root/desktop/src-tauri/target/debug"

if [ -z "$data" ]; then
	data="$home/data"
	if [ ! -f "$data/activity.sqlite3" ]; then
		echo "· seeding the demo conversations into $data"
		"$bin/orochi-remote" --demo-data "$data" --seed-only > /dev/null 2> "$logs/seed.log"
	fi
fi
mkdir -p "$data"
data="$(cd "$data" && pwd)"

config="$home/config/config.toml"
if [ ! -f "$config" ]; then
	cat > "$config" <<-'EOF'
		# The dev window's own settings (scripts/dev-mobile.sh); the installed app's are elsewhere.
		[decision]
		backend = "off"

		[browser]
		enabled = false
	EOF
fi

if [ -z "$udid" ]; then
	udid="$(xcrun simctl list devices available | grep 'iPhone 17 (' | tail -1 | grep -o '[0-9A-F-]\{36\}' || true)"
	[ -n "$udid" ] || { echo "no iPhone 17 simulator: pass --sim UDID (xcrun simctl list devices)" >&2; exit 1; }
fi

pairing="$home/pairing.json"
rm -f "$pairing"
if [ -n "$window" ]; then
	echo "· starting the window (phone server on 127.0.0.1:$port)"
	mkdir -p "$data/remote"
	printf '1\n' > "$data/remote/enabled"
	chmod 600 "$data/remote/enabled"
	OROCHI_DATA_DIR="$data" OROCHI_CONFIG="$config" OROCHI_REMOTE_BIND="127.0.0.1:$port" \
		OROCHI_DEV_PAIRING="$pairing" \
		nohup "$bin/orochi-desktop" > "$logs/window.log" 2>&1 < /dev/null &
	pids="$pids $!"
	for _ in $(seq 60); do [ -s "$pairing" ] && break; sleep 0.5; done
	[ -s "$pairing" ] || { echo "the window wrote no pairing link; see $logs/window.log" >&2; exit 1; }
	link="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["url"])' "$pairing")"
else
	echo "· starting orochi-remote (127.0.0.1:$port)"
	nohup "$bin/orochi-remote" --data "$data" --config "$config" --bind "127.0.0.1:$port" \
		--keep-pairing --json --no-qr > "$pairing" 2> "$logs/remote.log" < /dev/null &
	pids="$pids $!"
	for _ in $(seq 60); do [ -s "$pairing" ] && break; sleep 0.5; done
	[ -s "$pairing" ] || { echo "orochi-remote printed no pairing link; see $logs/remote.log" >&2; exit 1; }
	link="$(tail -1 "$pairing" | python3 -c 'import json,sys;print(json.loads(sys.stdin.read())["url"])')"
fi

echo "· simulator $udid"
if ! xcrun simctl list devices | grep "$udid" | grep -q Booted; then
	xcrun simctl boot "$udid"
	booted=1
fi
xcrun simctl bootstatus "$udid" -b > /dev/null
# Only a window to look at: Simulator.app, or Xcode 27's Device Hub that replaced it.
for viewer in "$(xcode-select -p)/Applications/Simulator.app" "$(xcode-select -p)/../Applications/DeviceHub.app"; do
	[ -d "$viewer" ] && { open "$viewer" || true; break; }
done

app="$root/mobile/apps/app"
[ -d "$root/mobile/node_modules" ] || (cd "$root/mobile" && npm ci)
# The native side is built again whenever what it is made from changed (a new native module
# makes the old build fail at its first import), or when it is not on this simulator.
native="$(cat "$app/package.json" "$app/app.json" "$app/app.config.js" "$root/mobile/package-lock.json" | shasum | cut -c1-16)-$udid"
stamp="$home/app-build.stamp"
if [ -n "$rebuild" ] || [ "$(cat "$stamp" 2>/dev/null)" != "$native" ] \
	|| ! xcrun simctl listapps "$udid" 2>/dev/null | grep -q dev.orochi.mobile; then
	echo "· building the app's development build for the simulator (a few minutes)"
	(cd "$app" && OROCHI_ONESIGNAL_MODE=development OROCHI_MOBILE_DEV_NETWORK=1 npx expo run:ios --device "$udid" --no-bundler) > "$logs/app-build.log" 2>&1 \
		|| { echo "the app did not build; see $logs/app-build.log" >&2; exit 1; }
	echo "$native" > "$stamp"
fi

echo "· Metro on localhost:$metro_port"
(cd "$app" && nohup npx expo start --localhost --port "$metro_port" > "$logs/metro.log" 2>&1 < /dev/null) &
pids="$pids $!"
for _ in $(seq 120); do
	curl -fs "http://localhost:$metro_port/status" 2>/dev/null | grep -q running && break
	sleep 0.5
done

echo "· pairing the app with the window"
perl -e 'alarm 20; exec @ARGV' xcrun simctl openurl "$udid" "$link"

cat <<EOF

Running. Ctrl-C stops the window, Metro and (if this run booted it) the simulator.
  data     $data
  config   $config
  logs     $logs   (window.log, metro.log)
  pair     a new link: Settings → Orochi mobile app in the window, then
           xcrun simctl openurl $udid '<link>'
EOF
wait
