import { pickDownload } from "./pick-download.js";
import { pickLanguage } from "./pick-language.js";

const $ = (id) => document.getElementById(id);

const texts = JSON.parse($("texts").textContent);

// What the button says and the line under it are in website/text; here are the neighbours worth offering.
const ANDROID = { label: "js-android", other: [["js-play", "play"], ["js-fdroid", "fdroid"]] };
const OFFERS = {
  "android-arm64": { ...ANDROID, note: "js-arm64-note" },
  "android-armv7": { ...ANDROID, note: "js-armv7-note" },
  iphone: { label: "js-iphone", note: "js-iphone-note", href: "#iphone-help" },
  "macos-arm64": { label: "js-mac", note: "js-mac-note" },
  "windows-x64": { label: "js-windows-x64", note: "js-windows-x64-note", other: [["js-windows-x64-other", "windows-arm64"]] },
  "windows-arm64": { label: "js-windows-arm64", note: "js-windows-arm64-note", other: [["js-windows-arm64-other", "windows-x64"]] },
  "linux-x64": { label: "js-linux", note: "js-linux-note" },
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
    // Shown when there is no file that would certainly run. An unknown system has nothing to say.
    const why = texts[`no-${reason}`];
    if (why) {
      $("get-note").textContent = why;
      $("fit").textContent = why;
      $("fit").hidden = false;
    }
    return;
  }
  const { label, note, href, other = [] } = OFFERS[file];
  $("get-label").textContent = texts[label];
  $("get").href = href ?? link(file);
  const about = document.createElement("span");
  about.className = "nobr";
  about.textContent = row(file).dataset.about;
  $("get-note").replaceChildren(`${texts[note]} `, about);
  for (const [text, target] of other) {
    const extra = document.createElement("a");
    extra.className = "more";
    extra.textContent = texts[text];
    extra.href = link(target);
    $("get-other").before(extra);
  }
  const tag = document.createElement("span");
  tag.className = "yours";
  tag.textContent = texts.yours;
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

// The page never changes its language by itself. It says once that another one exists, and stays quiet
// after any choice; that choice is all this site stores, and only in the browser.
const languages = [...$("languages").querySelectorAll("a")];
const memory = {
  get asked() { try { return localStorage.getItem("language-chosen"); } catch { return null; } },
  keep() { try { localStorage.setItem("language-chosen", "yes"); } catch { /* private window */ } },
};
for (const item of languages) item.addEventListener("click", memory.keep);
addEventListener("click", (event) => { if (!$("languages").contains(event.target)) $("languages").open = false; });
addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || !$("languages").open) return;
  $("languages").open = false;
  $("languages").querySelector("summary").focus();
});

function offerLanguage() {
  if (memory.asked) return;
  const current = languages.find((item) => item.hasAttribute("aria-current"));
  const code = pickLanguage(navigator.languages ?? [], languages.map((item) => item.dataset.language), current.dataset.language);
  if (!code) return;
  const target = languages.find((item) => item.dataset.language === code);
  const link = document.createElement("a");
  link.href = target.href;
  link.textContent = target.dataset.offer;
  link.addEventListener("click", memory.keep);
  const close = document.createElement("button");
  close.type = "button";
  close.textContent = target.dataset.close;
  close.addEventListener("click", () => { memory.keep(); $("offer").hidden = true; });
  $("offer").lang = target.lang;
  $("offer").dir = ["ar", "he"].includes(code) ? "rtl" : "ltr";
  $("offer").append(link, close);
  $("offer").hidden = false;
}

openTarget();
offerLanguage();
offer();
