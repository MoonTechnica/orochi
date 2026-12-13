const { withAppBuildGradle } = require('expo/config-plugins');

module.exports = ({ config }) => {
  const appId = process.env.OROCHI_ONESIGNAL_APP_ID?.trim() || config.extra.oneSignalAppId;
  const mode = process.env.EAS_BUILD_PROFILE === 'production' ? 'production' : 'development';
  const googleServicesFile =
    process.env.OROCHI_GOOGLE_SERVICES_JSON?.trim() || config.android?.googleServicesFile;
  const app = {
    ...config,
    extra: { ...config.extra, oneSignalAppId: appId },
    android: { ...config.android, ...(googleServicesFile ? { googleServicesFile } : {}) },
    plugins: config.plugins.map((plugin) =>
      Array.isArray(plugin) && plugin[0] === 'onesignal-expo-plugin'
        ? [
            plugin[0],
            {
              ...plugin[1],
              mode,
              ...(googleServicesFile ? { enableFirebaseInstallationId: true } : {}),
            },
          ]
        : plugin,
    ),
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
