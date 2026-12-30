# Orochi mobile

A phone app that reads and drives the conversations the Orochi desktop window shows, over
Tailscale. Design: `docs/mobile-remote-design.md`. The Office is on the phone too (a mobile layout of the
desktop's Office; Microsoft Office documents are not previewed).

Screenshots named below (`e2e/screenshots/`) are local evidence from the runs and are git-ignored;
regenerate them with `e2e/run-ios.sh` or the web build.

```
mobile/
  apps/app/            Expo SDK 58 + expo-router (screens in app/, components in src/)
  packages/protocol/   wire types (mirror src/activity.rs, desktop/src-tauri/src/view.rs), RemoteClient
  packages/core/       pure logic: timeline, team-channel folding, markdown/media links, @mentions, i18n
  tools/mock-server.mjs  a stand-in for the desktop's remote server, built from desktop/tests/*.json
  tools/mock-long-thread.mjs  the same with a 300-post team channel (for scroll measurements)
```

## Setup

```sh
cd mobile
npm install
npm run typecheck      # all workspaces
npm test               # protocol + core unit tests (vitest), core tests read desktop/tests/*.json
mise run mobile        # the same two, from the repository root
```

## Try it without the desktop

```sh
node tools/mock-server.mjs          # prints a pairing link (--office: the desktop's recorded Office data, replayed; --office-large: 120 people in 36 rooms; --quiet: an empty office; --tokens FILE: keep pairings across restarts); code MOCK-1234, reusable (--once to burn it)
npm run start -w @orochi/app        # then press w for the web build, or scan with Expo Go
```

On the pairing screen paste the printed `orochi://pair?...` link. The mock sends CORS headers only
so the web build can be tried in a browser; the real server does not need them on a phone.
For a phone, start the mock with `--host <your LAN or Tailscale IP address>` and use a development build.

Use `node tools/mock-server.mjs --held` to try a conversation waiting for quota.
The conversation shows the expected reset in local time. **Cancel wait** applies only
to the request on screen. A cached conversation and a desktop that sends no wait
identifier offer no cancellation button. Typing `/login` in the phone composer keeps
the draft and files on the phone and directs you to sign in on your desktop.

## The window and the app together on this Mac

```sh
mise run dev:mobile          # or scripts/dev-mobile.sh [--fresh] [--data DIR] [--sim UDID] [--rebuild-app] [--no-window]
```

No Tailscale and no phone: a debug build of the window with a data directory and configuration
of its own (`.orochi/dev/`, the demo conversations seeded the first time, so the installed Orochi
is never touched), its phone server on `127.0.0.1:47830`, and the app's development build in an
iOS simulator (built again by itself when its native packages change), its JavaScript from Metro
on `localhost:8081`. The window writes a pairing link at start (`OROCHI_DEV_PAIRING`) and the
script opens it in the simulator, so the app comes up paired. Real agents work in the dev window
(they are signed in as on this Mac); the browser is off in its configuration, since it runs on
`orochi-servo`. The app's JavaScript reloads by itself; the window's HTML/JS/CSS are built into
the binary, so stop (Ctrl-C) and run again. Logs: `.orochi/dev/logs/`.

## Release builds and over-the-air updates

See [Orochi distribution](../docs/distribution.md#mobile-store-builds) for store builds and review preparation.

```sh
APPLE_TEAM_ID=XXXXXXXXXX mise run mobile:install   # a release build onto the connected iPhone
mise run mobile:update                              # publish the JavaScript (EAS Update)
```

The app carries `expo-updates`: a release build checks the `production` channel at launch and
applies what it finds at the launch after. An update holds JavaScript and assets only, and
reaches only builds with the same native side (`runtimeVersion` is the native project's
fingerprint), so a new native module, a native setting in `app.json` or an Expo SDK upgrade
needs `mobile:install` again; anything else is `mobile:update`. Once, before either: sign in
with `npx eas-cli login` and link the project with `npx eas-cli init` in `apps/app` (it writes
the project id into `app.json`; `mobile:update` then adds `updates.url`, and the next build
carries it). Debug builds load from Metro and ignore updates.

Use EAS Update for fixes within the reviewed app's functionality. Distribute native changes
and changes that materially alter the app's features or data handling through a new store
build, with the relevant disclosures updated for review.
[App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/#software-requirements) ·
[Google Play Device and Network Abuse policy](https://support.google.com/googleplay/android-developer/answer/16559646)

## Run on a phone

1. On the desktop, enable connections in **Settings → Mobile** and follow **Set up private HTTPS**:
   `tailscale serve --bg --https=47822 http://127.0.0.1:47821`. Approve Tailscale's HTTPS setup if
   prompted. Use **Show QR code** to get a single-use code valid for five minutes. Sign in to
   Tailscale on the phone and connect to the same tailnet.
2. Install the app: `npm run start -w @orochi/app` and open it in **Expo Go**, or build a
   **development build** (`npx expo run:ios` / `run:android` in `apps/app`, or EAS).
3. Scan the QR code (or paste the link). The token is stored in the keychain/keystore
   (`expo-secure-store`).

Expo Go vs dev build: camera scanning, secure store, audio/video and sharing work in Expo Go.
Store builds use only TLS connections to the desktop's MagicDNS name. After upgrading
from an IP-address pairing, pair again with the desktop's new QR code. The existing device slot
and workspace cache are matched by desktop ID. For local integration tests, development builds
accept loopback, private IPv4 and Tailscale IP addresses. Use `OROCHI_MOBILE_DEV_NETWORK=1` when
prebuilding a development app for direct HTTP. Expo Go uses its own native network configuration.
The offline sample on Home or in Settings uses only local demo state.
Saving to the photo library needs the `expo-media-library` permission strings in `app.json`
and is most reliable in a development build.

## Several desktops

One phone can be paired with several desktops (a work Mac and a home Mac, each running
`orochi-desktop` or `orochi-remote`); several phones on one desktop already worked (a token per
device). Each desktop has a stable random id (`<data>/remote/machine.json`), returned by `/health`,
`/me`, `/pair` and carried in the pairing link as `&id=`. If two pairings lack that ID, the app
matches by host and port.

- Storage (`packages/core/src/machines.ts`, pure): a list of machines; tokens in one secure-store
  slot each (`orochi.token.<key>`), the rest in one record (`orochi.machines`). The earlier
  single-machine record (`orochi.session`) is migrated on first launch without a re-pair.
- Pairing a known id (or, without one, a known host:port) updates that machine instead of adding
  one. A link for another desktop adds it and offers "Switch to ..." / "Stay here". "Pair again"
  on a machine replaces that machine whatever id now answers.
- Scoping: everything below the session (`DataProvider`, its WebSocket, thread caches) is keyed by
  the active machine and rebuilt on a switch; media/file/event URLs come from that machine's
  `RemoteClient`. A 401 marks only that machine "needs pairing again".
- Home (`app/(overview)/index.tsx`) is the global workspace directory and inbox. Each workspace
  shows its connection and activity count. Approvals and mentions identify the originating
  workspace and open its conversation. The overview’s Chats, Activity and Assistant tabs
  show the corresponding status grouped by workspace, with links into each workspace.
  Assistant status and agent quotas are polled while their overview tabs are in the foreground.
  Activity shows provider-reported credit balances separately from remaining quota percentages. The workspace stack (`app/(workspace)/`) owns the
  Conversations, Assistant and Activity tabs, plus conversation details and Office. A shared
  header identifies the active workspace, switches workspaces and returns to Home. Activity
  links to the workspace’s Office and contains its recent conversations and connection details.
- Look (2026-11-17, restyled after the icon, then red narrowed to errors): one theme
  (`src/ui/theme.ts`) in the icon's world, a black tile and a white eight-headed serpent. Near-black
  `#121212` with neutral `#1a1a1b` panels in dark (the main mode), paper `#f4f4f2` with black text in
  light, mid-grey secondary text, hairline greys. **The main action and what waits for you are the
  inversion**, not a colour: a white fill with black text in dark, a black fill with white text in
  light (`primary`/`onPrimary`, `attention`), and a waiting card also gets a thick white (light:
  black) border and the serpent's waiting head a pulsing halo; badges are the same inverted chip.
  **Red means error and nothing else** (`danger`, `dangerInk`, `onDanger`, `#e0160e`, the icon's eye
  red; it is used for failures, an unreachable desktop, failed checks and destructive buttons:
  Remove, Stop). A desktop that must pair again is not an error: white border and an inverted
  "Re-pair" button. `brandAccent` (the same red for a few pixels of brand) exists but is **unused**
  on purpose, because a red dot in a serpent head read as an error. Connection badges use green for online and amber for connecting. The interface has no
  shadows, 1 px hard borders, corners of 6-12, heavy tightly set headings and small uppercase labels.
  **The Office illustrations also use colour**: the Office's people (minimal flat vector people in the style of a product team page, `react-native-svg`: a round head, a plain mass of hair or headwear without outlines, a shirt, two dots for eyes and one thin line for a mouth, no gradients and no shadows, earthy-pastel low-saturation colours and varied skin tones; a name picks one of ten hair and headwear shapes (half-round, sleek, bun, bob, curly, ponytail, beanie, hijab, turban, buzz), colours, shirt and ground, and a quiet role mark (a blazer with a collar and a pin for the lead, headphones or a cap for an implementer, thin round glasses for a reviewer, nothing on the small sub-agent drawn beside a seat; a scarf, collar or earring for the others), so the same agent is the same face everywhere; the state picks the face: eyes cast down and a blink while working, raised brows and a small round mouth while asking, a deeper smile when done, short lines for closed eyes when idle, a moving mouth while talking, still under reduced motion; the selection logic is pure and tested in `packages/core/src/avatar.ts`; every look is on one page, the address `/avatars`, drawn on Activity's Office card) and the provider badge on them (the vendor's colour, or `agent_icons`' image on white). Those colours live in `src/ui/office/avatarPalette.ts`, the one file the palette test allows colour literals in besides `theme.ts`; the test also fixes who may read it (`Avatar`, `Character`, `parts/Accessory`) and that every avatar is drawn inside a solid rim in the text colour, so a person whose hue is red-ish is a picture in a frame and not a state. The ring (white pulse while working, thick white while asking), bubbles, names and everything else around them stay black, white and grey. `apps/app/test/theme.test.ts` checks the
  palette reserves colour for errors, brand accents and connection badges, that primary and attention are the inversion, that the red tokens are
  read only in an allowlist of files (errors and destructive actions), that no screen has a hex
  colour, and WCAG AA (4.5:1) for every text colour on every surface. **The desktop window uses the same
  palette since 2026-11-19** (`desktop/src/app.css`, tokens only). Workspace tabs use equal-width slots and a short selection marker (`src/ui/TabBar.tsx`).
  Home shows the global directory. The Conversations tab has the new-conversation button.
  Home's tab bar ends in **Usage** (`app/(overview)/all-usage.tsx`, 2026-12-15): per desktop and per agent, what is left
  of each allowance window with its reset time, and the credit balance (`agentUsage` in core; it was a block inside
  Activity before). A nearly spent window says "Running low" in words, since red is for failures.
  Project groups expand inline. The list has no filters (removed 2026-12-15: each row already says
  what needs you and what is unread); archived conversations are a row at the end of the list, and
  a long press on a row opens its menu.
- Icons: the art is the desktop's own icon (white eight-headed serpent, red eyes, black tile):
  `apps/app/assets/icon/source/source.png` is a copy of `desktop/src-tauri/icons/orochi/source.png`
  and is never redrawn. `node tools/make-icons.mjs` (needs `npm install`; `@resvg/resvg-js` and
  `pngjs` pinned) lifts the emblem off the tile and writes `apps/app/assets/icon/*.png`: iOS
  light/dark/tinted (full-bleed, no alpha), Android adaptive foreground/background/monochrome,
  splash, favicon, the 96px notification icon and `logo.png` (the in-app logo, the emblem on its own
  black tile, used by Home, the guide and Settings). It also writes `e2e/screenshots/icon-sheet.png`.
  Changing icons or splash needs `expo prebuild` and a new dev build.
- Switcher: tap the workspace name at the top of the workspace tabs to open a left-hand drawer.
  Its list shows the current selection, connection status and address. Switch, rename, remove,
  pair again or add a desktop from the list. Settings has the same list. Close the drawer with
  its close button, by tapping outside or by swiping it to the left.
- **Tabs** (2026-12-16, `src/ui/Tabs.tsx`, `packages/core/src/tabs.ts`): the square in a conversation's
  header holds how many tabs are open and opens a right-hand drawer (`src/ui/Drawer.tsx`, reusable: 80% width,
  dimmed backdrop, close by tap, swipe right or back; a strip on the right edge opens it). The drawer lists
  the chat, shells, shared browser tabs, simulator views and recent files, each with a
  close button, then live simulators, Git and the gallery; "New tab" at the
  bottom opens another terminal, browser tab or simulator view (a file is picked in the Files tab of the bar, and is a tab once open). Every tab's own screen carries the same square, and
  choosing another tab there replaces the screen, so Back always returns to the conversation. A shell
  belongs to its tab (`src/state/terminals.ts`): leaving its screen keeps it running and coming back replays
  what it printed (the last ~1.5 MB); closing the tab, or the app, ends it. The list is kept per desktop
  (`src/state/tabs.ts`, shells never written down) and goes when the desktop is removed. No agent or model is
  chosen from here. Tried on the web build against the mock (open, switch, close, back); **not on a phone
  yet: a shell kept across screens, and what iOS does to its connection in the background**.
- A desktop that needs pairing again covers the screens with a "Pair again" panel (switcher, Pair again
  and "Remove this desktop" on it) but **never the tab bar**, and not Settings: the other desktops
  stay reachable.
- Other desktops are **polled every 20 s while the app is in the foreground** (sidebar, prompts,
  mentions, seats, tasks); only the active desktop has a live WebSocket. Notifications name the
  desktop when more than one is paired.

## Pairing flow

`orochi://pair?host=&port=&code=&name=&id=` -> `POST /pair {code, device, device_id}` -> `{token, name}`.
`device_id` is a random id made once per install (`orochi.install` in the secure store); pairing again
with the same one replaces that phone's old row on the desktop (without it nothing is guessed from
the name). The desktop's name is editable in Settings → Orochi mobile app (default: host name without domain). The token
is sent as `Authorization: Bearer` on `/me` and `/rpc/<command>`, and as `?token=` on `/media`,
`/file` and the `/events` WebSocket. A 401 anywhere unpairs the app.

## What is implemented

- Pairing: QR scan, paste a link, manual host/port/code form, and the `orochi://pair?...` deep link
  (a tapped link or `xcrun simctl openurl booted '<link>'` pairs at once, also re-pairing a paired
  app). A 401 (token revoked on the desktop) marks that desktop as needing pairing again (Home card,
  switcher, a panel on its tabs); the others are untouched. Remove a desktop, language en/ja, and an appearance choice (System / Light / Dark).
- Conversation list: pinned, projects, status marks, needs-you/unread, an Archived view, search,
  pull to refresh, new thread per project, live updates from WebSocket `changed` events (with
  polling fallback). Long-press a row or tap its `...` for the places inside it, rename, pin and
  archive/unarchive. There is no route or effort picker: nobody picks a model in a menu.
  No swipe actions (long-press and the button instead). Project rename/pin/hide are not on the
  server whitelist and are not offered.
- Conversation: messages grouped by speaker, Markdown, folded tool calls/notes, checks, assignment
  posts with member bars, thread panel screen, reports lines, approval prompts, `@` completion, the Office's characters as faces (see "Faces in the conversation"),
  send/queue/interrupt, changes list with diff viewer. Turn footers ("Worked for ...") now stay
  under their own turn when turns overlap (`packages/core` regroups entries by turn; regression test).
- Files (`...` menu): directory tree with git status marks, find by name or content, text/code
  viewer, image/video/audio, changed files per scope (`unstaged`/`staged`/`branch`) with the
  diff from `tree_patch`, and review comments: tap a line of that diff, write a note, "Send
  review" posts them with `comment` (the same message the desktop sends).
- Git: status counts, worktrees, branches, commits with refs; a commit opens its diff (`git_show`).
- Work: helpers' worktrees, trials (files/overlap/conflicts/checks), the plan board, and what is
  waiting on you. Approvals are answered in the conversation as prompts.
- Office (`app/office.tsx`, pieces in `src/ui/office/`, logic in `packages/core/src/office.ts`): the desktop's home
  screen for a phone. Home has an "Office" card (counts, a few faces) that opens it. Projects are
  collapsible floors, conversations rooms stacked down the page (the one that needs you first, as
  on the desktop), each room a rounded panel: title, status, its team as a flowing three-column grid
  of the desktop's own characters (bust drawn in one hue from the agent's name, `react-native-svg`),
  round avatar with a ring (solid and pulsing while working, dashed while idle, a thick white (light: black) ring while
  asking), provider badge (the desktop's `agent_icons` image when it has one, else the letter), a
  bubble with what it does or says, sub-agents beside their seat, an envelope on the one a message
  is for. Counters across the top as the desktop's. Tap a room: that conversation; tap an avatar: a
  sheet (agent, model, what it does, sub-agents, Open thread / Open the question, Stop this seat
  through `stop_seat`). With several desktops a chip row picks which one (the others are polled
  every 20 s as everywhere). Data is exactly the desktop's: `sidebar`, `live_seats`, `live_tasks`,
  `chatter` (read on every change, at most every 3 s, and every 10 s), `agent_icons`. **Simplified on
  purpose:** the desktop's wires and flying envelopes across rooms are not drawn; a room shows its
  last three messages as lines (marked ↗ / ↘ with the other room's title when they cross rooms),
  an envelope hops once on a fresh one, the speaker's mouth moves, and an unopened message marks
  its addressee until opened. Arrival, leaving (wave and fade), a finished room staying a minute as
  done, and a deleted room closing are the desktop's `stepOffice` rules; animation uses Reanimated
  and stops with reduced motion. `reported` (spoke and then stopped) and `mentioned` (an
  unopened message for it) are states of this app, derived from `chatter`; the desktop draws neither.
- Office at scale (2026-11-18; `packages/core/src/officeScale.ts`, tested in `test/officeScale.test.ts`; screen `app/office.tsx`):
  the page is one `FlatList` of floor headers and room rows (`officeItems`), so only rooms near the viewport are
  mounted (`windowSize` 3); pull to refresh, floor folding, the machine chips, the Strip and the filter chips are the
  list header. A room draws at most `ROOM_CAP` = 6 people (asking, then working, then mentioned/reported, then
  idle/leaving; the drawn ones keep the room's own order) and a "+N" tile with a dot summary that opens a sheet listing
  everyone (avatar 32, name, agent · model, state, doing); a person behind it opens the same seat sheet, Stop included.
  A floor of more than `COMPACT_FLOOR_ROOMS` = 8 rooms, or a room of more than `COMPACT_ROOM_PEOPLE` = 12, is a one-line
  row (state icon, title, up to `COMPACT_FACES` = 5 overlapping faces and "+N", a "Needs you" marker) that opens in place;
  one picked room per floor, and rooms that ask are open until closed. Motion (`useOfficeMotion`, `src/ui/office/motion.tsx`)
  runs only for rooms the list reports as viewable, only for drawn people, never when more than
  `MOTION_PEOPLE_LIMIT` = 24 seats are on screen, under reduced motion, or with the app in the background. Chips All /
  Needs you / Working (room counts) under the Strip; the Strip's "at work", "need you" and "rooms open" tiles are the
  same filters; the choice lives for the app session (`src/state/officeView.ts`); each filter has an empty text.
  `tools/mock-server.mjs --office-large` (generator `tools/office-large.mjs`, fixed seed) serves 120 people in 36 rooms
  over 5 projects with sub-agents and messages. Dev builds record `globalThis.__officeTiming` (first paint, render ms).
- Activity: live seats with sub-agent tasks as a tree, answerable prompts, mentions, chatter, route stats.
- Media: inline images, full-screen viewer with swipe, pinch zoom (about the point between the fingers),
  double tap to zoom in on the tapped point and again to fit (maths in `packages/core/src/zoom.ts`,
  tested), save to library, share,
  video (`expo-video`), audio (`expo-audio`), gallery grid.
- Notifications (Settings): OneSignal push for requests that need an answer and completed work
  from a configured desktop, including while the phone app is closed. The push opens the matching
  paired desktop and conversation. Settings also shows recent notifications. The app keeps the
  local Expo notification and badge path for connected desktops without push. See the
  [notification setup](../docs/notification-design.md#配信を有効にする).
- Terminal: a shell on the desktop in the conversation's folder (`app/viewer/terminal.tsx`, xterm
  in a web view over the server's terminal socket), with the keys a phone keyboard lacks.
- Not remote, on purpose: memory settings, the desktop's settings, sandbox, anything off the server
  whitelist.

## Reading code, sending, waiting (2026-12-15)

- **Code is coloured.** `packages/core/src/highlight.ts` is a small tokenizer with no dependency:
  one spec-driven lexer (comment forms, string delimiters, keyword and type sets) for js/ts/jsx/tsx,
  json, rust, python, go, java, kotlin, swift, c/c++, c#, shell, sql, toml, yaml, css, html/xml,
  markdown and diff, chosen from a fence's language or a file's extension. It is linear, never
  throws, and bounded: past `HIGHLIGHT_MAX_LINES` (2,000) lines or `HIGHLIGHT_MAX_COLUMNS` (400)
  columns a line comes back plain. The colours are `codePalette` in `src/ui/theme.ts` (light and
  dark, each AA on every surface code is drawn on, pinned by `test/theme.test.ts`) and reach a
  component as `usePrefs().syntax`. A fenced block (`src/ui/Code.tsx`) has a header with its
  language and a copy button, and folds past 28 lines; the file viewer colours whole files.
- **Diffs** (`src/ui/DiffView.tsx`, from `diffRows` in core): one row per file in place of git's
  four header lines, hunk headers set apart, old and new line numbers, a `+`/`−` column so colour is
  never the only sign, a green or red tint, and the code inside coloured by the file's extension
  (old and new sides are lexed apart, so a removed line cannot open a string in an added one).
  Tapping a line to leave a review comment works as before.
- **Composer.** The conversation's field keeps its draft per conversation (`src/state/drafts.ts`,
  as member threads did). A message that could not be sent stays in the field with its
  attachments, under a row that says why and offers Retry; there is no alert. While the agent
  works the send button is a clock, a line says the message will wait, and after sending it says
  it is queued. The desktop queues such a message as a turn in state `queued`; `buildTimeline`
  marks it (`Voice.queued`, `queuedTurns`) and draws it after the running turn, captioned.
- **Haptics** (`src/lib/haptics.ts`, a no-op on web that never throws): a sent message, an answered
  request (success for an allow, a warning for anything else), a long-press menu, the end of a
  pull to refresh, Stop, a switch or a choice in Settings, a tab, a copy.
- **Waiting and failing.** `src/ui/Skeleton.tsx` draws placeholders with a slow pulse (still under
  Reduce Motion) for the conversation list, the timeline, files, changes, work, Git, details and
  Activity. `ErrorState` in `src/ui/Feedback.tsx` is the one way a failed load is shown: a sentence
  from `explainError` in core (unreachable, needs pairing again, a desktop too old, anything else),
  the server's own words underneath, and Retry. `ConnectionBanner` is the slim line under a
  workspace screen's header while authenticated sidebar reads are failing: "Reconnecting…" (after 1.2 s, so a blip
  shows nothing) or "Offline — showing the last update" with how old that is.
- **Last-known lists.** After each successful refresh the projects, their conversations, the
  residents and the mentions of a desktop are kept (`packages/core/src/cache.ts` packs them, at
  most 200,000 characters, older conversations dropped first; `src/lib/cache.ts` writes a file in
  the app's cache folder through `expo-file-system`, `localStorage` on web). A desktop's screens
  start from that record, marked stale by the banner, until the desktop answers. Requests waiting
  for an answer, seats and tasks are never kept: an old one would be answerable by mistake.
  Removing a desktop or a revoked pairing deletes its record (see the next section for Home and
  for a conversation's messages, which were not kept when this was written).
- **Text size and touch.** Every screen draws text through `src/ui/Text.tsx`, which follows the
  system's size up to a cap (`scaleCap`: 1.6 for reading text, 1.3 for fields and dense labels), so
  the largest accessibility sizes do not clip rows; `test/typography.test.ts` refuses a direct
  import of React Native's `Text`. Small controls carry a `hitSlop` to 44 points. The theme test's
  colour check now also catches three-, four- and eight-digit hex and `rgb()`; overlays and the
  media viewer's black stage are tokens (`scrim`, `shadow`, `paper`, `stage`).
- The mock desktop queues messages as the desktop does: `--reply-ms N` sets how long a reply takes
  (default 1200), and a message containing the word "code" is answered with a code block.

## Offline reading, work cards, wide screens (2026-12-15)

- **Drafts survive a restart.** `packages/core/src/drafts.ts` keeps the newest 50 drafts (one per
  conversation and per member thread, keyed by desktop, 20,000 characters each) and
  `src/state/drafts.ts` writes them, 600 ms after the last key and when the app leaves the
  foreground, to a file in the app's document folder (`localStorage` on web) — not the cache
  folder, which the system may empty. Sending clears a draft; removing a desktop or a revoked
  pairing deletes that desktop's drafts.
- **The conversations opened last read offline.** After a conversation loads, its thread is packed
  (`packConversation` in `packages/core/src/cache.ts`: at most 400,000 characters, oldest items
  dropped first, nothing kept if it still does not fit) and kept for the 6 conversations opened
  most recently. Opening one draws that record at once, and if the desktop does not answer it stays
  on the screen under the offline banner, with "Last known" in the header. **A kept conversation is
  the past, not a state**: `settled()` removes the running turn, every seat's and member's live
  state and what they are doing, when it is written and again when it is read; requests waiting for
  an answer are not drawn from it; it is never marked as seen. In place of the composer a bar says
  the desktop cannot be reached, how old the messages are, and offers Retry — nothing can be sent
  or answered from it. Details hides pin, rename and archive meanwhile. A conversation never opened
  on this phone, or one too large to keep, shows the ordinary error with Retry.
- **Home shows an unreachable desktop's conversations as the past.** `buildHome` still gives a
  desktop that is not online no agents, no requests, no recent posts and no active conversations.
  What it adds is `Home.lastSeen`: for a desktop that is offline (or still connecting) and whose
  list the phone has kept, its five newest conversations with status, counts and working agents
  cleared (`pastRow`), drawn in a section of their own, "Unreachable desktops", under "Last seen …",
  with a clock in place of a status and a line saying nothing there is live. A desktop that
  needs pairing again contributes its card only, as before.
- **An agent's work is a card.** A run of tool calls, thoughts and plans in a turn is one card
  whose header counts them ("Plan · Thought · 6 tool calls"), names failed calls with an icon and a
  number, and spins while the turn runs. Opened, each call is one row: an icon for its kind (read,
  edit, search, run, fetch, agent, …, from ACP's `tool_kind`, else from the tool's name), its title,
  its detail in one line, and how it ended as an icon with a spoken label (done, failed, running —
  running only in the turn that is running, so an old call with no end is not shown as working).
  A row opens to its output, folded at 12 lines with "Show more" (400 at most), and to its file
  where the call named one inside the conversation's folder, which opens in the file viewer. Calls
  an agent made inside a `Task` are indented under it. Only the newest plan of a run is drawn, with
  each step's state as an icon and a word. Check results are a card of the same kind; a failed
  check starts open. `toolRows`, `workSummary` and `foldOutput` in `packages/core/src/tools.ts`
  decide all of it and draw nothing the desktop did not record.
- **Loading, empty, failed.** The member thread, the Threads tab and the gallery now start from
  a skeleton and fail into `ErrorState` like the other screens; every empty list says in one
  sentence what would fill it (`Empty` in `src/ui/Screen.tsx`, with an icon and, for a filtered
  conversation list, "Show all"). Work, Git, details, Changes, Threads, the gallery, the files tab
  and a member thread have pull to refresh. The main timeline does not: it is an inverted list fed
  by the socket, and a refresh control on it would sit at the bottom.
- **Actions.** Allowing or declining a proposed routine, a failed answer to a request and stopping
  a seat use the haptics wrapper. "Stop this seat" asks for a second tap within four seconds. A
  request whose answer could not be sent says so on its card and stays answerable.
- **Accessibility.** `test/a11y.test.ts` reads every `Pressable` in the app and fails where one has
  no role or no name (a label, or text inside it). Tabs report `selected`; folds, work cards, tool
  rows and check rows report expanded or collapsed; an answer in flight reports busy.
- **Wide screens.** Conversation screens keep their content at most 760 points wide
  (`useWide` in `src/ui/Screen.tsx`). From 900 points of window width an open conversation has the
  desktop's conversation list beside it (`src/ui/SidePane.tsx`, placed in
  `app/(workspace)/_layout.tsx` above the stack): the open one is marked, a tap replaces the
  conversation, and search and the row menu stay on the Conversations tab.
- The mock's "Screenshots and recordings" conversation carries a plan, a thought and tool calls of
  each kind (one failed with 40 lines of output, two inside a `Task`). `--tokens FILE` keeps issued
  tokens across restarts, so stopping and starting the mock is a desktop that was unreachable, not
  one that revoked the phone. Add `--no-events` to block the WebSocket while HTTP works.
  The active desktop should remain online and new replies should appear in an open conversation
  within the next foreground refresh (5 seconds without events, 20 seconds with a live socket).

## iOS end-to-end

```sh
cd mobile/apps/app && npx expo run:ios --device <udid> --no-bundler   # once: installs the dev build
mobile/e2e/run-ios.sh        # needs maestro and a JDK (JAVA_HOME or /opt/homebrew/opt/openjdk)
```

It builds `orochi-remote`, starts two with demo data, starts Metro, boots the simulator (`SIM_UDID`
picks one; `KEEP=1` leaves everything running), pairs by `simctl openurl` between the flows and
copies the screenshots. `simctl io screenshot` hangs when it writes to an external volume, which is
why maestro's own screenshots are used.

## Checks

`mise run mobile` (typecheck + tests; needs `npm install` in `mobile/` once). It is **not** in
`mise run check`: that chain must work on machines with no Node install, so it stays a separate task.

## Verified here, and not

iOS simulator (2026-11-17, "iPhone 17", iOS 27.2, Xcode 27.2, a development build; `e2e/run-ios.sh`
runs five maestro flows in `e2e/flows/` against two real `orochi-remote --demo-data` instances on
127.0.0.1:47821/47822 and Metro; 51 screenshots `e2e/screenshots/ios-NN-*.png`):

- Fresh install: the empty guide (ios-01) and the scan screen on a device with no camera (ios-02: the
  preview area is blank, a line says to paste the link or enter the details, both stay usable).
- Pairing by deep link (`xcrun simctl openurl`, cold start and while running; iOS may first ask
  "Open in Orochi?"), Home dashboard, conversation list, plain-HTTP media from 127.0.0.1 (images,
  video, audio over the cleartext setting), full-screen viewer with swipe between items.
- Audio: the clock advances (0:00, 0:02, 0:06 of 0:07) and the player finishes. Video: the frame
  changes after play, so it is decoded and played. Whether sound comes out of the speaker cannot be
  seen here. The demo clips are H.264 + AAC in MP4/M4A (the only formats the demo serves); other
  codecs (WebM, Opus, HEVC variants) were not tried.
- Right-hand drawer: strip drag from the edge opens it, a swipe closes it, the backdrop closes it.
- Files (text, folder, image, changed), Git (status, commit diff), team channel, thread panel, the
  keyboard under the composer and the thread reply field (the composer rises above it), approval
  answered (the buttons go away; the demo seat itself does not resume), a queued message, Activity
  and Usage, row menu, rename, pin, archive and the Archived list.
- Two desktops: the "Updated/Added" offer after a second link, Home with both, the switcher, rename
  and switch, a revoked token (the app sees it within the poll interval and shows the panel, Home
  card and Settings entry in orange), pairing again by link replaces the same desktop, removing both
  desktops (Alert confirm) ends on the pair screen.
- The notification permission prompt appears from the Settings toggle and the toggle turns on.
- `npm run check` (typecheck, 50 core tests, 11 protocol tests), `expo export --platform ios`;
  web build against the real server through `e2e/cors-proxy.mjs` as before (screenshots
  `e2e/screenshots/web-*.png`, `home-*`, `multi-*`, `drawer-*`).

Office (2026-11-17): unit tests of the rules against `desktop/tests/office.json` (`packages/core/test/office.test.ts`);
web build with agent-browser against `tools/mock-server.mjs --office` and a real `orochi-remote --demo-data`
(screenshots `e2e/screenshots/office-NN-*.png`: Home entry, rooms, avatar sheet, a stopped seat, light, Japanese,
quiet office, two desktops, a room opening its thread); iPhone 17 simulator through `ONLY=office KEEP=1 e2e/run-ios.sh`
(flows `7-office.yaml`, `7b-office-ja-dark.yaml`, `ios-office-NN-*.png`: Home card, rooms, sheet, stop seat, fold a floor, room opens the
conversation, Japanese dark). Not verified: VoiceOver reading order, reduced motion on a device, the vendor icon image
(`agent_icons` is empty on the mock and the demo), a real desktop with real chatter, Android.

Bugs this run found and fixed (all in `apps/app`): the drawer never closed by swiping on iOS
(its move events never reached the panel from inside the scroll view; the panel now claims the touch at its start and a swipe to the right on release closes it); sheets
(`Sheet`, new thread, desktop switcher) hid their buttons from the accessibility tree because a
backdrop `Pressable` wrapped them, and from the second opening on the whole sheet was invisible to
VoiceOver/XCUITest (now sibling backdrop + `accessibilityViewIsModal`); the first tap on "Save" of a
desktop rename was swallowed by the keyboard dismissal inside a `ScrollView` and the field sat under
the keyboard (inline prompt, `keyboardShouldPersistTaps`, keyboard avoidance); the scan screen gave
no hint where there is no camera (a line pointing to the paste form is shown; `onMountError` adds a
second message, which the simulator never triggered); audio of under a second read
"0:00 / 0:00" (duration rounds up); the dev-only "Open debugger to view warnings" toast covered the
tab bar (one harmless native-driver warning is ignored).

Second pass (2026-11-17, iPhone 17, `e2e/run-ios.sh`, every flow passes): Home with the needs-you
cards first (the first card's buttons and the tab bar are on the first screen, and the list
scrolled to its end shows the last row fully above the bar: `ios-home4-01..04`), Reply focusing the
composer with `@bob ` typed (`ios-home4-03`), a revoked desktop keeping the tab bar with Pair again,
Remove and every tab (`ios-41b`), two desktops of one name told apart by address (flow 3), and a
**double tap on the image viewer visibly zooming in and out** (`ios-08b/08c`, the wrapper's
accessibility label reads "Image, zoomed" / "fit to screen"). The first version did not zoom on
the simulator: the second tap of maestro's double tap comes after 300 ms, so the window is now 450
ms. Pinch is covered by the gesture-maths unit tests (`packages/core/test/zoom.test.ts`) and by
reading the code (the responder claims two touches; the point between the fingers stays under
them), **not** exercised on a screen: maestro cannot pinch.

Small phone: Home at 375x667 (web build, agent-browser) shows "Allow once / Reject" above the bar
and the end of the list above it; no iPhone 17e / SE simulator run was made.

Office characters, redrawn as flat startup-style people (2026-11-17): `npm run check` (selection logic: determinism, ranges, every part used, 30+ distinct looks, a face for every state; palette rules), the web build in dark, light and Japanese (`e2e/screenshots/office-startup-NN-*.png`: every variation, states, sizes down to the Home card's 40 px, rooms, a needs-you room, the sub-agent), the whole iOS run (`ios-office-startup-NN-*.png`).

Restyle after the icon and red narrowed to errors (2026-11-17): `npm run check` (palette and red-usage tests),
`expo export`, the web build in dark, light and Japanese (Home, conversation, drawer, Office, Activity,
Settings, a failed pairing, a revoked desktop, an unreachable desktop: `e2e/screenshots/home6-NN-*.png`), and
the whole iOS run again (`ios-home6-NN-*.png`). Not judged by anyone but the author: whether it "looks like the icon"; the
splash needed no change (it was already `#121212`); the notification small icon's tint is set in
`app.json` and only a new native build shows it; Android was not looked at.

Office at scale (2026-11-18, `--office-large`: 120 people, 36 rooms, 5 projects): `npm run check` (core: ordering, cap, +N
counts, stability on a state change, compact thresholds, accordion, filters, motion rules, and the generated large office),
`expo export --platform ios`. Web (agent-browser, 390x844, `e2e/screenshots/office-scale-NN-*.png`: many rooms, compact rows,
a compact row opened, a capped room with +N, the +N sheet, a person behind it with Stop (it stops and leaves the room), both
filters, light, Japanese). Measured on the web build (dev, Chrome, one machine, small samples): mounted avatars while scrolling
the whole list 24-74 at most (the "everything at once" arrangement, remade by raising the list window, the cap and the
compaction to their maximum, mounted 120 avatars and 4,580 DOM nodes), DOM nodes at load 922 against 4,580; time from the
screen's mount to its first painted rooms 72-100 ms against about 460 ms for that arrangement, and 59-79 ms for `--office` (3 rooms,
8 avatars). Motion: of the rings in view all moved and of those out of view in the mounted window 1 of 8 did (a room taller than the
screen); with the page hidden none moved; with a 7000 px viewport (61 seats on screen, over the limit of 24) none moved. iOS
simulator (iPhone 17): the full `e2e/run-ios.sh` passes (flows 1-7b as before, new `7c-office-large.yaml`: scrolling, a compact row
opened and closed, a room's "+N" sheet, a hidden person's seat sheet, the Needs you and Working chips, the Strip tile as a
filter; `ios-office-scale-NN-*.png`). One of four full runs also failed flows 2 and 7 once (a slow start of the simulator; they
passed on the next run with no change), so the suite is somewhat flaky on a cold simulator. maestro's `scrollUntilVisible` stepped
over small targets in the long list, so 7c uses fixed swipes and tapping a row to bring its tile into view. Frame rate was
looked at only qualitatively (no dropped-frame measurement); **no physical device, no VoiceOver, no Android, no profiler numbers
on a phone.** Not seen on a screen: the +N sheet in Japanese on iOS, the filters' empty texts, a real desktop with 100+ people.

Still not verified:

- Camera QR scanning: the simulator has no camera, so decoding a QR, the permission prompt and the
  denied path (`simctl privacy` cannot revoke the camera; the code shows a "camera permission is
  needed / Allow camera or Open Settings" state and the paste form) were not exercised on screen.
- A physical device, a real tailnet (Tailscale address, MagicDNS, local-network permission prompt),
  Android, push or local-notification **delivery** (the prompt and toggle only), anything in the
  background or with the app killed, saving to the photo library and the share sheet, pinch zoom
  (maestro cannot pinch), Dynamic Type,
  landscape and iPad layouts, VoiceOver itself.
- Review comments on a real diff (the demo repository is clean), Work with real helpers, a real
  agent turn (the demo seats do not run).
- Web only: the `<button>` inside `<button>` warning earlier runs saw on the channel screen **could not
  be reproduced** in this run: the dev console of the web build (agent-browser, a real
  `orochi-remote --demo-data` and the mock) is empty of it on Home, the list, five conversations
  (team channel, media, approval, with the composer's `@` list and the "..." drawer open) and the
  Office, and a DOM scan (`button button`, `[role=button] button`, ...) finds no nested control on
  any route. The likely source, a backdrop `Pressable` wrapping a sheet's buttons, was removed in
  the earlier sheet fix. Nothing was changed for it.

Multi-desktop and Home (web build, agent-browser 390x844, two real `orochi-remote --demo-data`
instances on 127.0.0.1:47831/47832 behind two `e2e/cors-proxy.mjs`; screenshots `e2e/screenshots/home-*`,
`multi-*`, `drawer-*`): empty guide, one desktop, two desktops with different data, rename, switch,
the switcher, "Needs you on all desktops", add-desktop with the switch offer, a stopped instance
(red, others keep showing), a replaced data dir (orange, only that desktop), pair again replacing
the same machine, migration of the old single-machine record, new thread from the + sheet, the
drawer (open, backdrop close, navigation), Japanese, light and dark. Unit tests: machine store
(migration, dedup by id and by address, switching, removal, storage split, scoping) and the Home
builder in `packages/core`, URL scoping and link id in `packages/protocol`. Rust: machine id
test in `desktop/src-tauri/tests/remote.rs`.

Not verified for multi-desktop: Android, notification delivery naming the desktop, two real
tailnet hosts. (iOS simulator: the switcher, the drawer gestures and `orochi://pair?...&id=` through
the OS are verified, see above.)
Direct loads of `/conversations` on web land on Home (tab clicks work).

## Faces in the conversation (2026-11-18)

The letter-in-a-circle placeholders (`Face.tsx`) are gone. Everywhere a person or agent is drawn outside the Office it is the
Office's character, from the same pure function: `lookFor(seedOf({ role, agent }), kindOf(...))` in `packages/core/src/avatar.ts`.
`packages/core/src/people.ts` is the only new core code (`whoOf`, `whoNamed`, `lookOfWho`, `personStateOf`, `agentNamed`, tested in
`packages/core/test/people.test.ts`): the lead is recognised by the thread's own lead role, so `lead|claude` is the same face as in
the Office, and a `Voice`, a member, a mention (through `NeedItem.from`) and a seat all resolve to one `Who`.

Where they appear:

- Messages (`PostView`): 34 px, on the first message of a group only (a run of one speaker has none, as before), for the lead,
  members, `@channel` posts, a mention-bearing post and you. Text moved from a 54 to a 56 px indent (`INDENT`).
- Assignment posts and thread bars (`BarView`): the member's face (30 px) plus up to two other agents that replied under the same role.
- Thread panel (`member/[name]`): a head row with the member at 44 px and `agent · model`; its reply rows are ordinary posts.
- "reports from": stacked 18 px faces before the line; the names stay text.
- `@` completion: 30 px per row (`@channel` keeps its icon); a live member has the working expression.
- Threads strip above the conversation (26 px beside each chip), the drawer's Threads list (30 px), the working-seat line under the
  channel (20 px).
- Approval card in a conversation and in Activity: the asker at 28 px with the asking expression.
- Conversations list: the thread's agents (22 px, overlapped).
- Home: the speaker of a mention card. Activity: each live seat (30 px, working or asking), each sub-agent (the Office's
  `MiniAvatar`), the speaker of a mention.
- `/avatars` shows you, the lead, a member, a reviewer and an unplaced speaker at 34 and 22 px.
- Text only, on purpose: Activity's chatter and usage tabs, Home's approval cards (the prompt names no agent), Settings, the
  file, Git and diff screens.

**You** are not an agent look: a solid figure on a solid disc in the text colour, with no face and no provider badge, the same drawing
as the desktop's (`ICONS.you` in `desktop/src/app.js`; change both). A speaker with no role and no agent (a system line) is an initial on a plain circle.

State: only where a live state exists. A member's state maps onto the Office's (`personStateOf`: working, asking, reported, idle) and
`faceOf` gives the expression; messages always use the smile. **Motion:** none in the message list; faces there are
`Character still`, which has no reanimated hooks at all (`Character.tsx` got a `still` path; the Office's own drawing is unchanged).
Motion is allowed only for `LiveFace` (a thread bar while its member works, the thread panel head), which is the Office's own
`Avatar` (pulse, bob, blink) and stops under reduced motion. `WhoFace` is `React.memo`ed on identity, size, state and name, so a
long conversation does not redraw faces; `FlatList` now keeps about seven screens mounted (`windowSize 7`) instead of 21.

Accessibility: a face is hidden from the accessibility tree where the name is written next to it (every place above); with
`decorative={false}` it is an image named for the person. i18n: no new strings.

Colour: no new colour literal anywhere. `WhoFace` imports `Character` and `ProviderBadge` (extracted from `Avatar.tsx`, drawing
unchanged) and never the palette, so the palette test's allow-lists are unchanged; `apps/app/test/chatAvatars.test.ts` adds that the
placeholder is gone, that the chat faces use no reanimated, and that the lists never import the moving avatar.

Long thread: `node tools/mock-long-thread.mjs [--turns 100] [--port N] [--code C]` runs the mock desktop with about 300 more posts in the
team channel. It does not edit `mock-server.mjs`: it reads it, splices the rows in after the channel fixture is loaded, runs the copy
(`tools/.long-thread.gen.mjs`, removed on exit) and passes every other argument on.

Measured on the web build (headless Chrome, software rendering, 390x844, 100 turns = about 300 posts, a scripted scroll of 40 px per frame
for 4 s over about 9,500 px, a second pass with faces replaced by empty boxes, windowSize 21 for both):
the faces cost 4.7k DOM nodes (7.8k against 3.1k for 238 mounted faces) and p95 frame time went from 29.5 to 31.3 ms, p50 16.6 ms
either way, worst frame about 86 ms in both (the first frame). After `windowSize 7` the same scroll mounts 44 faces at rest and 88 at the
end (not 120 and 238), 2.9k nodes, p95 20-21 ms, worst frame 38-45 ms. That is a software-rendered browser; a phone's frame rate was
not measured (see "Verified here, and not").

Offline reading, work cards and wide screens (2026-12-15): `npm run check` only, plus the web build
with agent-browser against `tools/mock-server.mjs --tokens` (390x844, 1100x800 and 1440x900; dark
and English, light and Japanese). Seen there: a draft back in the field after a reload; with the
mock stopped, the kept conversation under the offline banner with the read-only bar, and the
composer back with its draft after the mock returned and Retry; Home's "Unreachable desktops"
section; an unkept conversation's error state; the work card closed, open, a plan, a failed call's
output folded and unfolded, a file opened from a read; the empty Threads tab and gallery, files,
details; the list beside a conversation and switching from it. **Not run on iOS or Android**: the
document-folder file for drafts and the cache file for conversations (web uses `localStorage`),
haptics, pull to refresh, VoiceOver and TalkBack, real touch-target sizes, the side pane on a real
tablet or with a split-screen window, rotation. Git's list was not seen (the mock does not answer
`git_overview`; its error state was).

## Known gaps

- A phone paired by an older app version has no `device_id`; its row stays until revoked or until it
  pairs again with the new version (the next re-pair then has an id to replace by).
- Other desktops are polled, not subscribed; the combined view can lag by up to 20 s and is paused
  in the background.

- Offline, the lists are the last known ones and only the 6 conversations opened most recently
  can be read; images, audio and files in them are not kept, so they draw as empty frames. A
  message cannot be written to send later. No project-level actions.
- The side-by-side layout has no search or filters of its own, and screens outside a conversation
  (lists, Home, Settings, Office) are not constrained in width.
- Touch-target sizes are not checked by a test; `test/a11y.test.ts` checks roles and names only.
- Dev dependencies include `react-native-gesture-handler`/`reanimated`/`worklets` only because the
  router stack expects them; the app's own gestures use the core PanResponder.

## Threads like Slack's (2026-11-18)

Members' threads are drawn the way Slack's iOS app draws threads, **inside the existing data model**: a thread is a member's
conversation hanging from the lead's assignment post (`Said` rows with `member`/`parent`), "also send to channel" is the row's
`broadcast`, and the person can only reply in a thread that exists (`say` with `member`). There is no way to start a thread on an
arbitrary message (the server has no such operation), so a message that is not part of a member thread shows no thread affordance.
Pure logic is `packages/core/src/threads.ts` (tests: `packages/core/test/threads.test.ts`); screens are `src/ui/Threads.tsx`,
`app/thread/[id]/member/[name].tsx` (the thread) and `app/thread/[id]/threads.tsx` (the list).

- Channel: under an assignment post, a **thread footer** replaces the bordered member bar: up to three distinct repliers (20 px static
  faces, overlapping), "N replies", "Last reply 4m ago", a chevron, the whole row tappable. Unread is a dot and heavier text; a thread
  that asks you or mentioned you shows a "Needs you" chip on the second line, beside the member's work caption ("working — ...",
  "trial clean", "failed"; "done" is left out). Label for a screen reader: "Thread implementer: 6 replies, last reply 4 minutes ago,
  Needs you, unread". A reply also sent to the channel appears in the body under a "Replied to a thread" caption that opens the thread.
- Unread: kept on the phone only, per machine, conversation and member (`src/state/threadSeen.ts`, the time of the newest reply seen, in
  the secure store the app already uses; AsyncStorage was not added because it needs a new native build). Your own replies are never
  unread. Opening a thread marks it seen; `see_mentions` is still called after a reply.
- Thread screen: header "Thread" with the conversation title under it; the parent post in full; "N replies" with a hairline; the
  replies as ordinary messages (with "Today" / "Yesterday" / date dividers); the member's live work as a quiet folded line and a quiet
  "working" row at the end; a sticky composer "Reply..." with the **"Also send to the channel" checkbox**, which applies to one message
  and resets after sending. The draft is kept per thread, across restarts (`src/state/drafts.ts`). Opening lands on the first unread
  reply (or the bottom; or the top when almost everything is unread); a "New replies" pill appears when replies arrive while scrolled up.
- Threads view (full screen): cards with the repliers' faces, the parent's first line, the latest reply and its time, the unread dot and
  "Needs you"; unread or needing you first, then by latest reply. Opened from the conversation menu’s "Threads (N)" entry (with a dot when something is
  unread), and from a long press’s "Reply in thread". The horizontal chip
  strip and the drawer's member list are gone.
- Messages: day dividers; a tap shows the time on each message (in the face column for a message that continues a run); a long press
  opens "Copy text" and, only on a message that belongs to a member thread, "Reply in thread".
- Chosen deviations: ticking "Also send to the channel" still sends through `send` as a message to the lead (`name: text`), as before,
  since `say` has no broadcast argument; so your own reply is not itself drawn with the "Replied to a thread" caption. The header has the
  pill under it rather than a fourth header button. On iOS a long press on selectable text also raises the system "Copy" callout.
- Mock: `node tools/mock-threads.mjs [--port N] [--code C] [--drip SECONDS]` (a wrapper like `mock-long-thread.mjs`; `mock-server.mjs` is not
  edited): the channel moved to now with an earlier turn from yesterday, a reviewer thread with six replies from three people, a reply
  also sent to the channel, a third member `docs` that asks you, and optionally a reply every N seconds.
- Verified (web, agent-browser, 390x844, `e2e/screenshots/threads-NN-*.png`: footers with unread and needs-you, thread, checkbox ticked,
  after sending, Threads list, drawer entry, day dividers, long-press sheet, "New replies" pill, light, Japanese); `npm run check`;
  `expo export --platform ios`; iPhone 17 simulator, `ONLY=threads e2e/run-ios.sh` (flow `8-threads.yaml`, `ios-threads-NN-*.png`) and the
  whole `e2e/run-ios.sh`. Flow 2 now opens the demo's alice thread through its footer. **Not verified:** VoiceOver reading, a physical
  device, Android, the "New replies" pill and first-unread jump on the iOS simulator (web only), the checkbox state is read from screenshots
  (maestro cannot read it), real replies arriving from a real desktop. Metro on the external volume did not see file changes: the web
  checks needed a restart with `--clear` after each edit.

### Opening links and switching tools

Tap a web link in a message or a GitHub issue to choose the system browser or a new Orochi tab.
Orochi opens the URL on the paired desktop. Each new page has a separate history and input target.
Update the desktop alongside the app for the `browser_tab` command. The original `browser` command
still serves the single tab of older clients. Simulator tabs select from running devices and remember
which one they show. Closing a simulator tab leaves the device running.


### Shared browser tabs

Members can list the same conversation's open mobile and desktop browser pages with
`browser_tabs` and target one by passing its `shared_tab` id to page tools. Browser URL
policy and read-only permissions still apply. File previews and other conversations stay
outside the list. Closing a member's tab closes its current page. On older desktop builds
that lack this operation the phone explains that only its local preview was hidden.

On mobile the live preview floats over the conversation. Drag to reposition, minimize to
stop requesting frames, or open the page to interact with it. The browser strip has a close
button per page. Closing the current page selects its neighbor or returns to chat. Empty
address fields are temporary and blank sessions do not appear as shared tabs.
