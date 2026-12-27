// Run: node --test website/test/pick-download.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const source = readFileSync(new URL("../pick-download.js", import.meta.url), "utf8");
const { pickDownload } = await import(`data:text/javascript,${encodeURIComponent(source)}`);

const WEBKIT = "AppleWebKit/537.36 (KHTML, like Gecko)";
const chrome = (system, tail = "Chrome/143.0.0.0 Safari/537.36") => `Mozilla/5.0 (${system}) ${WEBKIT} ${tail}`;
const firefox = (system) => `Mozilla/5.0 (${system}; rv:146.0) Gecko/20100101 Firefox/146.0`;
const MAC = "Macintosh; Intel Mac OS X 10_15_7";
const SAFARI = `Mozilla/5.0 (${MAC}) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Safari/605.1.15`;
const WINDOWS = "Windows NT 10.0; Win64; x64";
const LINUX = "X11; Linux x86_64";
const iphone = (version) => `Mozilla/5.0 (iPhone; CPU iPhone OS ${version} like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1`;

const cases = [
  // Android
  ["Chrome on Android", { userAgent: chrome("Linux; Android 10; K", "Chrome/143.0.0.0 Mobile Safari/537.36"), platform: "Linux armv81", maxTouchPoints: 5 }, "android-arm64"],
  ["Samsung Internet", { userAgent: chrome("Linux; Android 10; K", "SamsungBrowser/29.0 Chrome/136.0.0.0 Mobile Safari/537.36"), platform: "Linux aarch64", maxTouchPoints: 5 }, "android-arm64"],
  ["Firefox on Android", { userAgent: "Mozilla/5.0 (Android 15; Mobile; rv:146.0) Gecko/146.0 Firefox/146.0", platform: "Linux aarch64", maxTouchPoints: 5 }, "android-arm64"],
  ["32-bit browser on a 64-bit phone", { userAgent: chrome("Linux; Android 9; SM-J600F", "Chrome/80.0.3987.99 Mobile Safari/537.36"), platform: "Linux armv8l", maxTouchPoints: 5 }, "android-arm64"],
  ["32-bit phone", { userAgent: "Mozilla/5.0 (Android 7.1.2; Mobile; rv:120.0) Gecko/120.0 Firefox/120.0", platform: "Linux armv7l", maxTouchPoints: 5 }, "android-armv7"],
  ["Android 6", { userAgent: chrome("Linux; Android 6.0.1; Nexus 5", "Chrome/90.0.4430.91 Mobile Safari/537.36"), platform: "Linux armv7l", maxTouchPoints: 5 }, null, "android-old"],
  ["Android on x86", { userAgent: "Mozilla/5.0 (Android 13; Mobile; rv:146.0) Gecko/146.0 Firefox/146.0", platform: "Linux x86_64", maxTouchPoints: 5 }, null, "android-x86"],
  ["Chrome on Android, desktop site", { userAgent: chrome(LINUX), platform: "Linux armv81", maxTouchPoints: 5 }, "android-arm64"],
  ["Desktop site on a phone that names its processor", { userAgent: chrome(LINUX), platform: "Linux aarch64", maxTouchPoints: 5 }, null, "maybe-android"],
  ["Desktop site on a 32-bit phone", { userAgent: chrome(LINUX), platform: "Linux armv7l", maxTouchPoints: 5 }, null, "maybe-android"],
  ["Cubot phone", { userAgent: chrome("Linux; Android 9; CUBOT"), platform: "Linux aarch64", maxTouchPoints: 5 }, "android-arm64"],
  // iPhone and iPad
  ["Safari on iPhone", { userAgent: iphone("18_6"), platform: "iPhone", maxTouchPoints: 5 }, "iphone"],
  ["Chrome on iPhone", { userAgent: iphone("18_7").replace("Version/26.0", "CriOS/143.0.7499.92"), platform: "iPhone", maxTouchPoints: 5 }, "iphone"],
  ["iOS 14", { userAgent: iphone("14_8_1"), platform: "iPhone", maxTouchPoints: 5 }, null, "ios-old"],
  ["iOS 15.0", { userAgent: iphone("15_0"), platform: "iPhone", maxTouchPoints: 5 }, null, "ios-old"],
  ["iOS 15.1", { userAgent: iphone("15_1"), platform: "iPhone", maxTouchPoints: 5 }, "iphone"],
  ["iPad, calling itself a Mac", { userAgent: SAFARI, platform: "MacIntel", maxTouchPoints: 5 }, null, "ipad"],
  ["iPad, mobile site", { userAgent: iphone("18_6").replace("iPhone; CPU iPhone", "iPad; CPU"), platform: "iPad", maxTouchPoints: 5 }, null, "ipad"],
  // Mac
  ["Safari on a Mac", { userAgent: SAFARI, platform: "MacIntel", maxTouchPoints: 0 }, "macos-arm64"],
  ["Firefox on a Mac", { userAgent: firefox("Macintosh; Intel Mac OS X 10.15"), platform: "MacIntel" }, "macos-arm64"],
  ["Chrome on Apple silicon", { userAgent: chrome(MAC), platform: "MacIntel", hints: { architecture: "arm", bitness: "64", platformVersion: "26.1.0" } }, "macos-arm64"],
  ["Chrome on macOS 14.2", { userAgent: chrome(MAC), platform: "MacIntel", hints: { architecture: "arm", platformVersion: "14.2.0" } }, "macos-arm64"],
  ["Chrome on macOS 14.1", { userAgent: chrome(MAC), platform: "MacIntel", hints: { architecture: "arm", platformVersion: "14.1.2" } }, null, "mac-old"],
  ["Chrome on an Intel Mac", { userAgent: chrome(MAC), platform: "MacIntel", hints: { architecture: "x86", platformVersion: "15.6.0" } }, null, "mac-intel"],
  // Windows
  ["Chrome on Windows 11", { userAgent: chrome(WINDOWS), platform: "Win32", hints: { architecture: "x86", bitness: "64", platformVersion: "19.0.0", wow64: false } }, "windows-x64"],
  ["Edge on ARM", { userAgent: chrome(WINDOWS, "Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0"), platform: "Win32", hints: { architecture: "arm", bitness: "64", platformVersion: "19.0.0" } }, "windows-arm64"],
  ["Firefox on Windows", { userAgent: firefox(WINDOWS), platform: "Win32" }, "windows-x64"],
  ["Windows with a touch screen", { userAgent: chrome(WINDOWS), platform: "Win32", maxTouchPoints: 10 }, "windows-x64"],
  ["32-bit Firefox on 64-bit Windows", { userAgent: firefox("Windows NT 10.0; WOW64"), platform: "Win32" }, "windows-x64"],
  ["32-bit Windows 10, Chrome", { userAgent: chrome(WINDOWS), platform: "Win32", hints: { architecture: "x86", bitness: "32", platformVersion: "10.0.0", wow64: false } }, null, "windows-32"],
  ["32-bit Windows 10, Firefox", { userAgent: firefox("Windows NT 10.0"), platform: "Win32" }, null, "windows-32"],
  ["Windows 10 before 1809", { userAgent: chrome(WINDOWS), platform: "Win32", hints: { architecture: "x86", bitness: "64", platformVersion: "6.0.0" } }, null, "windows-old"],
  ["Windows 7", { userAgent: firefox("Windows NT 6.1; Win64; x64"), platform: "Win32" }, null, "windows-old"],
  // Linux and ChromeOS
  ["Firefox on Linux", { userAgent: firefox(LINUX), platform: "Linux x86_64" }, "linux-x64"],
  ["Firefox on Ubuntu", { userAgent: firefox("X11; Ubuntu; Linux x86_64"), platform: "Linux x86_64" }, "linux-x64"],
  ["Chrome on Linux", { userAgent: chrome(LINUX), platform: "Linux x86_64", hints: { architecture: "x86", bitness: "64" } }, "linux-x64"],
  ["Chrome on Linux arm64, which claims x86_64", { userAgent: chrome(LINUX), platform: "Linux x86_64", hints: { architecture: "arm", bitness: "64" } }, null, "linux-arm"],
  ["Firefox on Linux arm64", { userAgent: firefox("X11; Linux aarch64"), platform: "Linux aarch64" }, null, "linux-arm"],
  ["32-bit Linux", { userAgent: firefox("X11; Linux i686"), platform: "Linux i686" }, null, "linux-other"],
  ["Chromebook", { userAgent: chrome("X11; CrOS x86_64 14541.0.0"), platform: "Linux x86_64" }, null, "chromeos"],
  ["ARM Chromebook with touch", { userAgent: chrome("X11; CrOS aarch64 14541.0.0"), platform: "Linux armv8l", maxTouchPoints: 10 }, null, "chromeos"],
  // Everything else
  ["FreeBSD", { userAgent: firefox("X11; FreeBSD amd64"), platform: "FreeBSD amd64" }, null, "unknown"],
  ["LG television", { userAgent: "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/108.0.5359.211 Safari/537.36", platform: "Linux armv7l" }, null, "unknown"],
  ["Samsung television", { userAgent: "Mozilla/5.0 (SMART-TV; LINUX; Tizen 8.0) AppleWebKit/537.36 (KHTML, like Gecko) 108.0.5359.1/8.0 TV Safari/537.36" }, null, "unknown"],
  ["Xbox", { userAgent: chrome("Windows NT 10.0; Win64; x64; Xbox; Xbox One", "Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0"), platform: "Win32" }, null, "unknown"],
  ["Windows Phone", { userAgent: chrome("Windows Phone 10.0; Android 6.0.1; Microsoft; Lumia 950", "Chrome/52.0.2743.116 Mobile Safari/537.36 Edge/15.15063") }, null, "unknown"],
  ["Googlebot", { userAgent: "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; Googlebot/2.1; +http://www.google.com/bot.html) Chrome/143.0.0.0 Safari/537.36" }, null, "unknown"],
  ["empty string", { userAgent: "" }, null, "unknown"],
];

for (const [name, browser, file, reason] of cases) {
  test(name, () => assert.deepEqual(pickDownload(browser), file ? { file } : { reason }));
}

const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
const script = readFileSync(new URL("../script.js", import.meta.url), "utf8");
const releases = JSON.parse(readFileSync(new URL("../releases.json", import.meta.url), "utf8"));

test("every file the picker names is released and has a row on the page", () => {
  for (const [name, , file] of cases) {
    if (!file) continue;
    assert.ok(releases.files[file], `${name}: ${file} is missing from releases.json`);
    assert.ok(html.includes(`data-file="${file}"`), `${name}: no row for ${file}`);
  }
});

test("every reason has an explanation on the page", () => {
  const texts = JSON.parse(readFileSync(new URL("../text/en.json", import.meta.url), "utf8"));
  for (const [, reason] of source.matchAll(/reason: "([\w-]+)"/g)) assert.ok(reason === "unknown" || texts[`no-${reason}`], `no text for ${reason}`);
});
