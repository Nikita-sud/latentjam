/* Should the visitor be told that the page exists in their language? A pure function, tested in test/.
 * `wanted` is navigator.languages, best first; `offered` the codes of the site. Answers a code or null. */

// Browsers may still use the old codes of these languages.
const RENAMED = { iw: "he", in: "id" };

export function pickLanguage(wanted, offered, current) {
  for (const tag of wanted) {
    const base = tag.toLowerCase().split("-")[0];
    const code = RENAMED[base] ?? base;
    if (code === current) return null;
    if (offered.includes(code)) return code;
  }
  return null;
}
