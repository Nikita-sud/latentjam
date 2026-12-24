// Run: node --test website/test/pick-language.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const source = readFileSync(new URL("../pick-language.js", import.meta.url), "utf8");
const { pickLanguage } = await import(`data:text/javascript,${encodeURIComponent(source)}`);
const SITE = ["en", "ru", "pt", "zh", "he", "id"];

for (const [name, wanted, current, expected] of [
  ["Russian browser on the English page", ["ru-RU", "ru", "en-US"], "en", "ru"],
  ["English first, Russian second", ["en-US", "ru"], "en", null],
  ["already on the right page", ["ru"], "ru", null],
  ["English reader on the Russian page", ["en-GB"], "ru", "en"],
  ["a language the site lacks, then English", ["nb-NO", "en"], "en", null],
  ["a language the site lacks, then Portuguese", ["gl-ES", "pt-PT"], "en", "pt"],
  ["Chinese with script and region", ["zh-Hans-CN"], "en", "zh"],
  ["old code of Hebrew", ["iw-IL"], "en", "he"],
  ["old code of Indonesian", ["in-ID"], "en", "id"],
  ["nothing known", [], "en", null],
]) test(name, () => assert.equal(pickLanguage(wanted, SITE, current), expected));
