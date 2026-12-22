#!/usr/bin/env bash
# Publishes the phone app's JavaScript and assets as an over-the-air update (EAS Update, channel
# `production`). An installed release build takes it the next time it is opened (it is checked
# at launch and applied at the launch after). It reaches only builds of the same native side:
# app.json's runtime version is the fingerprint of the native project, so after a native change
# install a new build first (`mise run mobile:install`).
#
#   scripts/mobile-update.sh ["message"]       (default: the last commit's subject)
#
# Needs a signed-in Expo account (`npx eas-cli login` once) and the project linked to it
# (`npx eas-cli init` once, in mobile/apps/app: it writes the project id into app.json).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/mobile/apps/app"
message="${1:-$(git -C "$root" log -1 --format=%s)}"
[ -d "$root/mobile/node_modules" ] || (cd "$root/mobile" && npm ci)
cd "$app"
grep -q '"projectId"' app.json \
	|| { echo "not linked to an Expo project yet: run \`npx eas-cli login\` and \`npx eas-cli init\` in mobile/apps/app" >&2; exit 1; }
# The address updates are fetched from is the project's own; written once, beside its id, so
# the next build carries it.
node -e '
const fs = require("fs"); const j = JSON.parse(fs.readFileSync("app.json", "utf8"));
const id = j.expo.extra && j.expo.extra.eas && j.expo.extra.eas.projectId;
if (id && !j.expo.updates.url) {
  j.expo.updates.url = "https://u.expo.dev/" + id;
  fs.writeFileSync("app.json", JSON.stringify(j, null, 2) + "\n");
  console.error("app.json: updates.url set; install a new build once (mise run mobile:install)");
}'
npx --yes eas-cli update --channel production --platform ios --environment production --message "$message" --non-interactive
