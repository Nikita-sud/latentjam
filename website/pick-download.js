/* Which download fits this visitor? A pure function, so that test/ can run it on real browser strings.
 * It answers { file } with an id from releases.json, or { reason } when nothing fits for certain:
 * the page then shows the full list instead of a guess. */

const major = (version) => parseInt(String(version), 10);
const older = (version, wantedMajor, wantedMinor) => {
  const [a, b = 0] = String(version).split(/[._]/).map(Number);
  return Number.isFinite(a) && (a < wantedMajor || (a === wantedMajor && b < wantedMinor));
};

/**
 * @param {object} browser
 * @param {string} browser.userAgent
 * @param {string} [browser.platform] navigator.platform
 * @param {number} [browser.maxTouchPoints]
 * @param {object} [browser.hints] userAgentData.getHighEntropyValues(): architecture, bitness, platformVersion, wow64
 */
export function pickDownload({ userAgent = "", platform = "", maxTouchPoints = 0, hints = {} }) {
  const ua = userAgent;
  const architecture = hints.architecture || "";

  // Systems whose strings contain the name of another one. ("Cubot" is a phone, not a crawler.)
  if (/Windows Phone|Xbox|Tizen|Web0S|webOS|SmartTV|SMART-TV|OpenHarmony|KAIOS|PlayStation|Nintendo/i.test(ua)) return { reason: "unknown" };
  if (/(^|[^u])bot\b|crawler|spider/i.test(ua)) return { reason: "unknown" };
  if (/\bCrOS\b/.test(ua)) return { reason: "chromeos" };

  if (/\bAndroid\b/.test(ua)) {
    const version = /Android (\d+)/.exec(ua);
    if (version && major(version[1]) < 7) return { reason: "android-old" };
    // armv7l is a 32-bit system; a 32-bit browser on a 64-bit phone says armv8l.
    if (/armv7/i.test(platform)) return { file: "android-armv7" };
    if (/x86_64|i686/i.test(platform)) return { reason: "android-x86" };
    return { file: "android-arm64" };
  }

  if (/iPad/.test(ua)) return { reason: "ipad" };
  if (/iPhone|iPod/.test(ua)) {
    const version = /OS (\d+[_\d]*) like Mac/.exec(ua);
    if (version && older(version[1], 15, 1)) return { reason: "ios-old" };
    return { file: "iphone" };
  }

  if (/Macintosh/.test(ua)) {
    // An iPad asks for desktop pages under the name of a Mac, but no Mac has a touch screen.
    if (maxTouchPoints > 1) return { reason: "ipad" };
    // The string itself says "Intel" on every Mac; only the hint tells them apart.
    if (architecture === "x86") return { reason: "mac-intel" };
    if (hints.platformVersion && older(hints.platformVersion, 14, 2)) return { reason: "mac-old" };
    return { file: "macos-arm64" };
  }

  if (/Windows/.test(ua)) {
    const nt = /Windows NT (\d+)/.exec(ua);
    if (!nt || major(nt[1]) < 10) return { reason: "windows-old" };
    // Chromium numbers Windows releases by API contract: 7 is Windows 10 version 1809.
    if (hints.platformVersion && major(hints.platformVersion) < 7) return { reason: "windows-old" };
    if (architecture === "arm" || /\bARM(64)?\b/.test(ua)) return { file: "windows-arm64" };
    if (hints.bitness === "32" && hints.wow64 === false) return { reason: "windows-32" };
    if (!/Win64|WOW64|x64/.test(ua)) return { reason: "windows-32" };
    return { file: "windows-x64" };
  }

  if (/\bLinux\b/.test(ua) && /X11|Wayland/.test(ua)) {
    // Chrome on Android asks for desktop pages as "X11; Linux x86_64" and keeps this platform.
    if (platform === "Linux armv81" || (/^Linux armv8/.test(platform) && maxTouchPoints > 0)) return { file: "android-arm64" };
    if (maxTouchPoints > 0 && /aarch64|arm/i.test(platform)) return { reason: "maybe-android" };
    if (architecture === "arm" || /aarch64|arm/i.test(ua + platform)) return { reason: "linux-arm" };
    if (/x86_64/.test(ua)) return { file: "linux-x64" };
    return { reason: "linux-other" };
  }

  return { reason: "unknown" };
}
