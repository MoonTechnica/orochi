# Orochi distribution

## Desktop landing page

The static landing page lives in `site/`. English is the default (`index.html`),
and the Japanese page is `ja.html`. Both use the same styles and interaction code.
From the repo root, use
`python3 -m http.server 8793 --directory site` for a local preview. It links to
the stable installer names on GitHub Releases. Keep the names in sync with the
**Gather what was bundled** step in `.github/workflows/release.yml`.

Before the first deploy, set **Settings → Pages → Build and deployment → Source**
to **GitHub Actions**. Run the **Landing page** workflow manually on `main`
to publish `site/`. Start with the project Pages URL. A custom domain can be configured
in Pages once a domain is approved. [GitHub Pages setup](https://docs.github.com/en/pages/getting-started-with-github-pages/configuring-a-publishing-source-for-your-github-pages-site)

The published desktop release at preparation time was `v0.1.74`. Its universal
DMG contains a stapled, Developer ID-signed app that passed Gatekeeper assessment.
The release workflow also submits and staples the DMG itself for future tags.
For the first LP-linked rollout, test the public URL and each installer on a
clean machine or VM, including Windows SmartScreen, Linux prerequisites, and
the in-app update from the previous desktop release.

When each mobile listing is public, open it in a signed-out browser, then add its
HTTPS storefront URL to `storeUrls` in `site/site.js`. Use an App Store product
URL with its numeric Apple ID and a Play Store product URL with
`id=dev.orochi.mobile`. Each configured store gets a localized link on both
pages, and the other store can show its own release status independently.

## Mobile store builds

The existing EAS project is `@moon-technica/orochi-mobile`. iOS and Android both
use `dev.orochi.mobile`. The user-facing version is set in `mobile/apps/app/app.json`.
EAS manages both build counters and increments them per production build. Check the
highest numbers in the stores or any prior non-EAS artifacts before seeding the
remote counters. Use `eas build:version:set` for a platform only if its counter
needs to catch up. [Expo version management](https://docs.expo.dev/build-reference/app-versions/)

The OneSignal plugin registers the iOS notification extension and its app group
for EAS signing. App configuration defaults to production push mode so EAS Build
and EAS Update resolve the same runtime fingerprint. The local development script
selects development push mode when it generates the iOS project.

Run from `mobile/apps/app` after the store records and distribution credentials
are available. Build iOS and Android independently so either can be tested as soon
as its build finishes.

```sh
npx eas-cli build --platform ios --profile production
npx eas-cli build --platform android --profile production
npx eas-cli submit --platform ios --profile production --id <ios-eas-build-id>
npx eas-cli submit --platform android --profile production --id <android-eas-build-id>
```

Use the iOS candidate in TestFlight and the Android candidate on the Play internal
track. Select the existing store record for iOS when prompted. If Google Play
requires the first AAB to be uploaded directly, upload that EAS artifact to the
internal track in Play Console. Confirm the Play service account for subsequent
API uploads. [Expo store submission](https://docs.expo.dev/deploy/submit-to-app-stores/)

- iOS needs App Store distribution signing and provisioning for both the app
  and its OneSignal notification service extension, including their app group.
- For Android production push, provide the Firebase configuration as the EAS
  production file variable `OROCHI_GOOGLE_SERVICES_JSON` and configure FCM
  credentials in OneSignal. Check APNs credentials in OneSignal for iOS.
- Verify on real devices with release builds on each OS. Pair via Tailscale,
  send a message and photo, approve a request, save a photo and a video, revoke
  the pairing, and test enabled and disabled push plus cold-start navigation.
- Give reviewers the steps for opening the in-app sample workspace. Document the desktop
  dependency and the Tailscale requirement for live projects. [Apple App Review information](https://developer.apple.com/help/app-review/before-submitting-for-review/complete-review/)
- Finalize the publisher's public privacy policy and link it from the mobile
  app and both listings. Reconcile the App Privacy and Play Data safety forms
  with the release build, including Expo Updates, OneSignal, APNs/FCM,
  OS dictation, and the user's selected agent providers. Confirm notification
  payload content, data retention and deletion procedures, and support contact
  details with the publisher. [Apple App Review guidelines](https://developer.apple.com/app-store/review/guidelines/#privacy)
- Check the transport-security settings and the export-compliance declaration
  against the shipping build before completing
  the store forms. Confirm the final merged Android manifest leaves out broad
  media-read permissions and complete any declarations for remaining permissions.
  [Google Play permissions guidance](https://support.google.com/googleplay/android-developer/answer/16935362)

## Mobile store copy

**Name** — Orochi

**Short description (JA)** — PCで動くAIエージェントの会話、進捗、承認をスマートフォンから。

**Description (JA)**

Orochiのデスクトップ版で進めているAIエージェントの作業を、スマートフォンから確認できます。
会話を読み、メッセージや写真を送り、判断が必要なリクエストに応答できます。
複数のデスクトップを登録すると、それぞれの作業状況をまとめて確認できます。

最初にデスクトップ版の設定からモバイル接続を有効にして、表示されたQRコードをスキャンしてください。
スマートフォンとデスクトップを同じTailscaleネットワークに接続する必要があります。

**Subtitle (EN)** — Your coding agents, anywhere

**Short description (EN)** — Follow coding agents, send messages, and respond to approvals from your phone.

**Description (EN)**

Orochi is the mobile companion to Orochi Desktop. Follow your coding agents' conversations and work in progress, send messages and photos, and respond when an agent needs a decision. Pair more than one desktop to see activity across projects from your phone.

To get started, enable mobile access in Orochi Desktop and scan its pairing QR code. Your phone and desktop must be connected to the same Tailscale network. Coding agents run on the paired desktop.

## Mobile review materials

**Review notes draft (EN)**

On the first screen, tap **Try a sample workspace**. Send a sample message,
choose **Allow once** or **Reject** on the request to run tests, and tap **Open review notes**
to inspect the sample Artifact. The demo runs on the device and uses scripted responses.
It needs no account, desktop, or Tailscale connection. To return to the demo on a paired
device, open **Settings → Try a sample workspace**.

For live projects, Orochi Mobile connects to the user's own Orochi Desktop over private
Tailscale HTTPS. The desktop runs the configured coding agents. Set up private HTTPS and
create a one-time QR code from **Settings → Mobile** on the desktop.
[Apple App Review information](https://developer.apple.com/help/app-review/before-submitting-for-review/complete-review/) · [Google Play App access](https://support.google.com/googleplay/android-developer/answer/9859455)

**Data handling to verify for the privacy policy and store forms**

- Pairing records and credentials let the phone reach a desktop. The phone stores connection settings, local drafts and a conversation cache for offline use. Removing a desktop clears its associated cache, drafts and tabs on the phone. Revoke the device from the desktop to withdraw its access.
- Messages and selected attachments go to the paired desktop. The desktop can pass submitted content to the coding agent configured for the conversation. Its project history and artifacts remain subject to the settings and retention practices of that desktop and agent provider.
- Camera access is used for pairing QR codes and user-initiated photos. Photo and file pickers provide the items the user selects. The app can save selected media to the device library. Dictation requests on-device recognition.
- If push notifications are enabled, the app uses OneSignal and the platform's push service. Depending on the event, a payload can contain device or conversation identifiers, project or conversation names, and an excerpt. Confirm the production SDK's collection and retention settings and document the steps to disable push and request deletion.
- If enabled in the shipping build, Expo Updates delivers app updates and receives update requests. Confirm the production project's data handling, the publisher's privacy contact, and how to request deletion.
- Publish the reviewed privacy policy at a stable public URL, link it in the app and both store listings, and check it while signed out. Confirm all final disclosures against the signed candidates and production provider settings. [Apple privacy requirements](https://developer.apple.com/app-store/review/guidelines/#privacy) · [Google Play user data requirements](https://support.google.com/googleplay/android-developer/answer/10144311)

The app displays [the mobile privacy policy](mobile-privacy.md) from pairing and from Settings → Privacy. Before the phone sends conversation content, attachments or a command that authorizes an agent to work, it asks for sharing permission for that desktop. Removing or re-pairing the desktop clears this permission. Push has a separate opt-in and disclosure. Release builds use HTTPS for desktop pairing and secure WebSockets for events.

**Before production submission**

- Test a fresh install and an upgrade on physical iOS and Android devices. Decline AI sharing and verify drafts and attachments remain unsent, then allow sharing and verify the configured desktop agent receives them. Withdraw permission, disconnect a desktop, and check that neither action deletes the desktop's own project files. Verify notification opt-in, opt-out, and the available controls for previews.
- Inspect the signed artifacts for embedded privacy manifests, requested-reason APIs and all SDKs, actual Android permissions and target API, and the network access required by pairing. Verify production data collection and retention with each enabled SDK. Use the signed candidate and its actual data flows to complete Apple App Privacy and Google Play Data safety.
- Check the store toolchain requirements against those artifacts. As of December 2026, new Google Play submissions require Android API 36 or newer, and Apple uploads require Xcode 26 with the iOS/iPadOS 26 SDK or newer. Check 16 KB alignment and runtime behavior for Android native libraries. [Google Play target API policy](https://support.google.com/googleplay/android-developer/answer/11926878) · [Android page size guidance](https://developer.android.com/guide/practices/page-sizes) · [Apple submission requirements](https://developer.apple.com/support/upcoming-requirements/)
- Describe the desktop companion and the editable request flow in Review Notes. Google's guidance lists limited-scope productivity apps and apps that only display existing AI-generated content as examples outside the policy's intended scope. Orochi Mobile can forward new requests to the user's own desktop, so review the actual flow against that guidance. Follow up with Google if the review flags AI content generation. [Google Play AI-generated content policy guidance](https://support.google.com/googleplay/android-developer/answer/14094294)
- Verify the public privacy URL and store support contact. On each signed artifact, check that a fresh install can open the sample workspace and complete the review steps with airplane mode enabled.
