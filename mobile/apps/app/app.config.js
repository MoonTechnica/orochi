const { withAppBuildGradle } = require('expo/config-plugins');

module.exports = ({ config }) => {
  const appId = process.env.OROCHI_ONESIGNAL_APP_ID?.trim() || config.extra.oneSignalAppId;
  // EAS resolves the update fingerprint before EAS_BUILD_PROFILE is available.
  const mode = process.env.OROCHI_ONESIGNAL_MODE === 'development' ? 'development' : 'production';
  const localDevelopment = process.env.OROCHI_MOBILE_DEV_NETWORK === '1';
  if (localDevelopment && process.env.EAS_BUILD_PROFILE === 'production') {
    throw new Error('The store build requires HTTPS for desktop connections.');
  }
  const googleServicesFile =
    process.env.OROCHI_GOOGLE_SERVICES_JSON?.trim() || config.android?.googleServicesFile;
  const app = {
    ...config,
    extra: { ...config.extra, oneSignalAppId: appId },
    ios: {
      ...config.ios,
      ...(localDevelopment
        ? {
            infoPlist: {
              ...config.ios.infoPlist,
              NSAppTransportSecurity: { NSAllowsLocalNetworking: true },
            },
          }
        : {}),
    },
    android: { ...config.android, ...(googleServicesFile ? { googleServicesFile } : {}) },
    plugins: config.plugins.map((plugin) => {
      if (Array.isArray(plugin) && plugin[0] === 'expo-build-properties' && localDevelopment) {
        return [
          plugin[0],
          { ...plugin[1], android: { ...plugin[1].android, usesCleartextTraffic: true } },
        ];
      }
      return Array.isArray(plugin) && plugin[0] === 'onesignal-expo-plugin'
        ? [
            plugin[0],
            {
              ...plugin[1],
              mode,
              ...(googleServicesFile ? { enableFirebaseInstallationId: true } : {}),
            },
          ]
        : plugin;
    }),
  };
  if (!googleServicesFile) return app;

  // OneSignal's installation-ID registration requires this Messaging API.
  return withAppBuildGradle(app, (config) => {
    const dependency = 'implementation("com.google.firebase:firebase-messaging:25.1.2")';
    const { contents } = config.modResults;
    if (contents.includes(dependency)) return config;
    if (!/^dependencies\s*\{/m.test(contents)) {
      throw new Error('Could not find the Android app dependencies for Firebase Messaging.');
    }
    config.modResults.contents = contents.replace(/^dependencies\s*\{/m, (header) => {
      return `${header}\n    ${dependency}`;
    });
    return config;
  });
};
