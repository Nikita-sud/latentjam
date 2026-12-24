import { pickDownload } from "./pick-download.js";

const $ = (id) => document.getElementById(id);

const ANDROID = { label: "Download for Android", other: ["Or use F-Droid", "fdroid"] };

// What the button says, the line under it, and the neighbour worth offering.
const OFFERS = {
  "android-arm64": { ...ANDROID, note: "Android 7 or newer, arm64: right for almost any phone. If it refuses to install, take the 32-bit file from the list. Beta." },
  "android-armv7": { ...ANDROID, note: "Android 7 or newer, the file for 32-bit phones. Beta." },
  iphone: { label: "Install on your iPhone", href: "#iphone-help", note: "Not on the App Store: you sideload it with your Apple ID." },
  "macos-arm64": { label: "Download for Mac", note: "Apple silicon only (M1 or newer), macOS 14.2+. Early alpha." },
  "windows-x64": { label: "Download for Windows", note: "For Intel and AMD processors. Early alpha.", other: ["ARM processor? Get the arm64 version", "windows-arm64"] },
  "windows-arm64": { label: "Download for Windows on ARM", note: "The arm64 version. Early alpha.", other: ["Intel or AMD? Get the x64 version", "windows-x64"] },
  "linux-x64": { label: "Download for Linux", note: "x86-64, glibc 2.35 or newer. Early alpha." },
};

// Shown when there is no file that would certainly run.
const REASONS = {
  ipad: "This looks like an iPad, which has no version of its own. If it is an iPhone showing the desktop site, choose iPhone from the list.",
  "ios-old": "LatentJam needs iOS 15.1 or newer.",
  "android-old": "LatentJam needs Android 7 or newer.",
  "android-x86": "There is no ready APK for Android on an Intel or AMD processor. F-Droid may have one that fits.",
  "mac-intel": "This looks like an Intel Mac. The Mac version needs Apple silicon (M1 or newer).",
  "mac-old": "The Mac version needs macOS 14.2 or newer.",
  "windows-old": "The Windows version needs Windows 10 version 1809 or newer.",
  "windows-32": "The Windows version needs 64-bit Windows.",
  "linux-arm": "This looks like Linux on ARM. The Linux version is for x86-64 only.",
  "maybe-android": "This looks like an Android phone showing the desktop site, or Linux on ARM. There are files for Android, but none for Linux on ARM.",
  "linux-other": "The Linux version is for x86-64 only.",
  chromeos: "There is no version for ChromeOS.",
  unknown: "",
};

const row = (name) => document.querySelector(`[data-file="${name}"], [data-link="${name}"]`);
const link = (name) => row(name).querySelector("a").href;

async function hints() {
  const data = navigator.userAgentData;
  if (!data?.getHighEntropyValues) return {};
  // Chromium answers at once; the timer is for browsers that never do.
  const asked = data.getHighEntropyValues(["architecture", "bitness", "platformVersion", "wow64"]).catch(() => ({}));
  return Promise.race([asked, new Promise((done) => setTimeout(done, 700, {}))]);
}

async function offer() {
  const { userAgent, platform, maxTouchPoints } = navigator;
  const { file, reason } = pickDownload({ userAgent, platform, maxTouchPoints, hints: await hints() });

  if (!file) {
    if (REASONS[reason]) {
      $("get-note").textContent = REASONS[reason];
      $("fit").textContent = REASONS[reason];
      $("fit").hidden = false;
    }
    return;
  }
  const { label, note, href, other } = OFFERS[file];
  $("get-label").textContent = label;
  $("get").href = href ?? link(file);
  const about = document.createElement("span");
  about.className = "nobr";
  about.textContent = row(file).dataset.about;
  $("get-note").replaceChildren(`${note} `, about);
  if (other) {
    const [text, target] = other;
    const extra = document.createElement("a");
    extra.className = "more";
    extra.textContent = text;
    extra.href = link(target);
    $("get-other").before(extra);
  }
  const tag = document.createElement("span");
  tag.className = "yours";
  tag.textContent = "Looks like yours";
  row(file).append(tag);
  row(file).classList.add("is-yours");
}

// A link to installation help opens it.
function openTarget() {
  const target = location.hash.length > 1 && $(location.hash.slice(1));
  if (target instanceof HTMLDetailsElement) target.open = true;
}
addEventListener("hashchange", openTarget);
$("get").addEventListener("click", () => setTimeout(openTarget));

// The chosen record colours the page.
const theme = document.querySelector('meta[name="theme-color"]');
$("wall").disabled = false;
$("wall-hint").hidden = false;
$("wall").addEventListener("change", ({ target: cover }) => {
  document.documentElement.style.setProperty("--field", cover.dataset.field);
  document.documentElement.style.setProperty("--ink", cover.dataset.ink);
  theme.content = cover.dataset.field;
});

openTarget();
offer();
