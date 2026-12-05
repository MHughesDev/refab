// Config plugin: builds expo-camera without its barcode scanner and its
// document scanner, so no Google Play services or ML Kit module is in the APK
// (ADR-0051). expo-camera's build reads two Gradle properties and, when they
// are "false", declares those libraries compileOnly. Its own plugin option
// (`barcodeScannerEnabled: false` in app.json) sets only the first; this sets
// both, so neither depends on the other's order in `plugins`.
//
// The pairing code is read by our own module instead (modules/refab-qr-scan).

const { withGradleProperties } = require('expo/config-plugins');

const PROPERTIES = {
  'expo.camera.barcode-scanner-enabled': 'false',
  'expo.camera.document-scanner-enabled': 'false',
};

/** gradle.properties' entries with both properties set to "false" (pure; tested). */
function setNoGoogleScanners(entries) {
  const out = entries.filter(e => !(e.type === 'property' && Object.hasOwn(PROPERTIES, e.key)));
  for (const [key, value] of Object.entries(PROPERTIES)) out.push({ type: 'property', key, value });
  return out;
}

function withNoGoogleScanners(config) {
  return withGradleProperties(config, c => {
    c.modResults = setNoGoogleScanners(c.modResults);
    return c;
  });
}

module.exports = withNoGoogleScanners;
module.exports.setNoGoogleScanners = setNoGoogleScanners;
module.exports.PROPERTIES = PROPERTIES;
