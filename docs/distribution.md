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
- Give reviewers a working paired environment with sample data and an end-to-end
  video. Document the desktop dependency and the Tailscale requirement in the
  listing and review notes. [Apple App Review information](https://developer.apple.com/help/app-review/before-submitting-for-review/complete-review/)
- Finalize the publisher's public privacy policy and link it from the mobile
  app and both listings. Reconcile the App Privacy and Play Data safety forms
  with the release build, including Expo Updates, OneSignal, APNs/FCM,
  OS dictation, and the user's selected agent providers. Confirm notification
  payload content, data retention and deletion procedures, and support contact
  details with the publisher. [Apple App Review guidelines](https://developer.apple.com/app-store/review/guidelines/#privacy)
- Review the iOS transport-security exception for tailnet HTTP and the existing
  export-compliance declaration against the shipping build before completing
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
