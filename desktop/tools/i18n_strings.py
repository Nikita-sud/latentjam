#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""The window's words in every language the phone speaks.

Reads crates/lj-ui/i18n/catalog.txt (which phone string each desktop key is, or its English when
the phone has none), the phone's resources (composeApp/src/commonMain/composeResources/values*/
*.xml) and the desktop's own translations (crates/lj-ui/i18n/desktop/<language>.txt), checks them,
and writes crates/lj-ui/src/i18n/table.rs: every text of every language as one static string per
language with offsets, so the program carries no XML and a lookup is an index.

    python3 tools/i18n_strings.py            write table.rs
    python3 tools/i18n_strings.py --check    fail when table.rs is not what it would write
    python3 tools/i18n_strings.py --template refresh the desktop translation files: a new key
                                             gets the English and an empty line per language

Run from desktop/ (or anywhere: the paths are taken from this file's place). Standard library only.
"""

import os
import re
import sys
import unicodedata
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
DESKTOP = os.path.dirname(HERE)
REPO = os.path.dirname(DESKTOP)
RES_REL = "composeApp/src/commonMain/composeResources"
RES = os.path.join(REPO, RES_REL)
UI = os.path.join(DESKTOP, "crates", "lj-ui")
CATALOG = os.path.join(UI, "i18n", "catalog.txt")
OWN = os.path.join(UI, "i18n", "desktop")
OUT = os.path.join(UI, "src", "i18n", "table.rs")

# The window's languages: code (BCP 47, also the settings value), the phone's folder, the
# folders that must be byte-for-byte the same resources (legacy codes, region-less copies).
LANGS = [
    ("en", "values", []),
    ("ar", "values-ar", []),
    ("de", "values-de", []),
    ("es", "values-es", []),
    ("fr", "values-fr", []),
    ("he", "values-he", ["values-iw"]),
    ("hi", "values-hi", []),
    ("id", "values-in", ["values-id"]),
    ("it", "values-it", []),
    ("ja", "values-ja", []),
    ("ko", "values-ko", []),
    ("pl", "values-pl", []),
    ("pt-PT", "values-pt", []),
    ("pt-BR", "values-pt-rBR", []),
    ("ro", "values-ro", []),
    ("ru", "values-ru", []),
    ("tr", "values-tr", []),
    ("uk", "values-uk", []),
    ("zh-Hans", "values-zh-rCN", ["values-zh"]),
]
NAMES = {
    "en": "English", "ar": "Arabic", "de": "German", "es": "Spanish", "fr": "French",
    "he": "Hebrew", "hi": "Hindi", "id": "Indonesian", "it": "Italian", "ja": "Japanese",
    "ko": "Korean", "pl": "Polish", "pt-PT": "European Portuguese", "pt-BR": "Brazilian Portuguese",
    "ro": "Romanian", "ru": "Russian", "tr": "Turkish", "uk": "Ukrainian",
    "zh-Hans": "Simplified Chinese",
}

CATEGORIES = ["zero", "one", "two", "few", "many", "other"]

# The CLDR plural categories a whole number reaches in each language (the "many" of Spanish,
# French, Italian and Portuguese, which only a multiple of a million reaches, is left to "other",
# as the phone does). A desktop plural must give each of these.
NEEDED = {
    "en": ["one", "other"], "de": ["one", "other"], "es": ["one", "other"],
    "fr": ["one", "other"], "it": ["one", "other"], "pt-PT": ["one", "other"],
    "pt-BR": ["one", "other"], "hi": ["one", "other"], "tr": ["one", "other"],
    "ar": ["zero", "one", "two", "few", "many", "other"], "he": ["one", "two", "other"],
    "pl": ["one", "few", "many"], "ru": ["one", "few", "many"], "uk": ["one", "few", "many"],
    "ro": ["one", "few", "other"], "id": ["other"], "ja": ["other"], "ko": ["other"],
    "zh-Hans": ["other"],
}

# "Tap" made "Click": the phone's touch words in the strings marked `click`, and what the desktop
# says instead. Longest first within a language; each key marked `click` must come out with none
# of TOUCH left.
ADAPT = {
    "en": [("Tap", "Click")],
    "ar": [("المس إحداها", "انقر على إحداها")],
    "de": [("Tippe eine an,", "Klicke auf eine,"), ("Tippe,", "Klicke,")],
    "es": [("Toca una para", "Haz clic en una para"), ("Toca para", "Haz clic para")],
    "fr": [("Touchez-en une pour", "Cliquez sur l’une d’elles pour"),
           ("Appuyez pour", "Cliquez pour")],
    "he": [("אפשר להקיש על", "אפשר ללחוץ על"), ("הקשה", "לחיצה")],
    "hi": [("टैप करें", "क्लिक करें"), ("टैप करके", "क्लिक करके")],
    "id": [("Ketuk", "Klik")],
    "it": [("Toccane una per", "Fai clic su una per"), ("Tocca per", "Fai clic per")],
    "ja": [("タップすると", "クリックすると")],
    "ko": [("탭하면", "클릭하면"), ("하나를 눌러", "하나를 클릭해")],
    "pl": [("Dotknij jednego,", "Kliknij jeden,"), ("Dotknij,", "Kliknij,")],
    "pt-PT": [("Toque numa", "Clique numa"), ("Toque para", "Clique para")],
    "pt-BR": [("Toque em uma", "Clique em uma"), ("Toque para", "Clique para")],
    "ro": [("Atinge una", "Dă clic pe una"), ("Atinge pentru", "Dă clic pentru")],
    "ru": [("Коснитесь любой", "Нажмите на любую")],
    "tr": [("birine dokun", "birine tıkla"), ("dokunun", "tıklayın")],
    "uk": [("Торкніться будь-якої", "Натисніть на будь-яку"), ("Торкніться,", "Натисніть,")],
    "zh-Hans": [("点按", "点击")],
}
# Words that only make sense on a touch screen, per language: patterns matched in lower case at
# the start of a word.
TOUCH = {
    "en": ["tap", "touch(?!ed)", "swipe", "two fingers"],
    "ar": ["المس(?!\\w)", "اسحب"],
    "de": ["tipp", "wisch", "zwei finger"],
    "es": ["toca", "desliza"],
    "fr": ["touchez", "appuyez", "balayez"],
    "he": ["הקשה", "להקיש", "החלק"],
    "hi": ["टैप", "स्वाइप"],
    "id": ["ketuk", "geser"],
    "it": ["tocca", "scorri"],
    "ja": ["タップ", "スワイプ"],
    "ko": ["탭", "스와이프"],
    "pl": ["dotknij", "przesuń"],
    "pt-PT": ["toque", "deslize"],
    "pt-BR": ["toque", "deslize"],
    "ro": ["atinge", "glisează"],
    "ru": ["коснитесь", "проведите"],
    "tr": ["dokun", "kaydır"],
    "uk": ["торкніться", "проведіть"],
    "zh-Hans": ["点按", "轻点", "滑动"],
}

PLACEHOLDER = re.compile(r"%(\d+)\$([sd])")


def fail(msg):
    sys.stderr.write(f"i18n_strings: {msg}\n")
    sys.exit(1)


def lf(path):
    with open(path, "rb") as f:
        return f.read().replace(b"\r\n", b"\n")


# ----- the phone's resources -----

def unescape(s):
    """Compose Multiplatform's rules: \\uXXXX, \\n, \\t and \\\\; everything else as written."""
    out, i = [], 0
    while i < len(s):
        c = s[i]
        if c == "\\" and i + 1 < len(s):
            n = s[i + 1]
            if n == "u":
                out.append(chr(int(s[i + 2:i + 6], 16)))
                i += 6
                continue
            out.append({"n": "\n", "t": "\t", "\\": "\\"}.get(n, "\\" + n))
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def folder_files(folder):
    d = os.path.join(RES, folder)
    return sorted(f for f in os.listdir(d) if f.endswith(".xml"))


def load_folder(folder):
    strings, plurals = {}, {}
    for name in folder_files(folder):
        root = ET.parse(os.path.join(RES, folder, name)).getroot()
        for e in root:
            key = e.get("name")
            if e.tag == "string":
                strings[key] = unescape("".join(e.itertext()))
            elif e.tag == "plurals":
                plurals[key] = {i.get("quantity"): unescape("".join(i.itertext())) for i in e}
    return strings, plurals


# ----- the catalog and the desktop's own translations -----

class Entry:
    def __init__(self, key, line):
        self.key = key
        self.line = line
        self.phone = None
        self.flags = []
        self.en = None  # the English written differently from the phone's
        self.own = None  # desktop words: text, or {form: text} for a plural
        self.notes = []


def parse_catalog():
    entries, by_key, notes = [], {}, []
    with open(CATALOG, encoding="utf-8") as f:
        for n, raw in enumerate(f, 1):
            line = raw.rstrip("\n")
            if line.startswith("## "):
                notes.append(line[3:])
                continue
            if not line.strip() or line.startswith("#"):
                if not line.strip():
                    notes = []
                continue
            m = re.match(r"^([a-z][a-z0-9_]*) (=|:one|:other|:) ?(.*)$", line)
            if not m:
                fail(f"catalog.txt:{n}: cannot read {line!r}")
            key, op, rest = m.groups()
            e = by_key.get(key)
            if e is None:
                e = Entry(key, n)
                by_key[key] = e
                entries.append(e)
            e.notes += notes
            notes = []
            if op == "=":
                if e.phone or e.own:
                    fail(f"catalog.txt:{n}: {key} twice")
                parts = rest.split(" ")
                e.phone = parts[0]
                for p in parts[1:]:
                    if p.startswith("en="):
                        e.en = rest.split(" en=", 1)[1]
                        break
                    if p not in ("upper", "click"):
                        fail(f"catalog.txt:{n}: unknown flag {p!r}")
                    e.flags.append(p)
            elif op == ":":
                if e.own is not None or e.phone:
                    fail(f"catalog.txt:{n}: {key} twice")
                e.own = rest
            else:
                form = op[1:]
                if e.own is None:
                    e.own = {}
                if not isinstance(e.own, dict) or form in e.own:
                    fail(f"catalog.txt:{n}: {key} mixes plain and plural, or repeats {form}")
                e.own[form] = rest
    return entries


def own_path(code):
    return os.path.join(OWN, f"{code}.txt")


def parse_own(code):
    """{key: {"en": text|{form: text}, code: text|{form: text}}} from i18n/desktop/<code>.txt."""
    path = own_path(code)
    out = {}
    if not os.path.exists(path):
        return out
    key = None
    with open(path, encoding="utf-8") as f:
        for n, raw in enumerate(f, 1):
            line = raw.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            m = re.match(r"^\[([a-z0-9_]+)\]$", line)
            if m:
                key = m.group(1)
                out.setdefault(key, {})
                continue
            m = re.match(r"^([A-Za-z-]+)(?:\.([a-z]+))?: ?(.*)$", line)
            if not m or key is None:
                fail(f"{os.path.relpath(path, DESKTOP)}:{n}: cannot read {line!r}")
            lang, form, text = m.groups()
            slot = out[key]
            if form:
                slot.setdefault(lang, {})
                if not isinstance(slot[lang], dict):
                    fail(f"{os.path.relpath(path, DESKTOP)}:{n}: {key} mixes plain and plural")
                slot[lang][form] = text
            else:
                slot[lang] = text
    return out


# ----- checks -----

def placeholders(text):
    return {(int(a), b) for a, b in PLACEHOLDER.findall(text)}


def check_placeholders(where, english, text, plural_form=None):
    want = placeholders(english)
    have = placeholders(text)
    if plural_form is not None:
        # A form may leave the count out ("Removed from this file"), never add one.
        if not have <= want:
            fail(f"{where}: placeholders {sorted(have)} not in the English {sorted(want)}")
        return
    if want != have:
        fail(f"{where}: placeholders {sorted(have)}, the English has {sorted(want)}")
    if re.search(r"%(?!\d+\$[sd])", text.replace("%%", "")) and "%" not in english:
        fail(f"{where}: a stray % in {text!r}")


def upper(code, text):
    """Capitals as the language writes them: outside placeholders only; Turkish dotted i."""
    def up(s):
        if code == "tr":
            s = s.replace("i", "İ").replace("ı", "I")
        return s.upper()
    parts = re.split(r"(%\d+\$[sd])", text)
    return "".join(p if PLACEHOLDER.fullmatch(p) else up(p) for p in parts)


def touch_words(code, text):
    low = text.lower()
    return [w for w in TOUCH.get(code, []) if re.search(r"(?<!\w)" + w, low)]


def adapt(code, key, text):
    for old, new in ADAPT.get(code, []):
        text = text.replace(old, new)
    left = touch_words(code, text)
    if left:
        fail(f"{key} ({code}) still speaks of touch ({left}) after adaptation: {text!r}")
    return text


# ----- building -----

def build():
    entries = parse_catalog()
    phone = {}
    for code, folder, twins in LANGS:
        phone[code] = load_folder(folder)
        for twin in twins:
            if load_folder(twin) != phone[code]:
                fail(f"{twin} differs from {folder}: the generator reads only {folder}")
    en_strings, en_plurals = phone["en"]

    own = {code: parse_own(code) for code, _, _ in LANGS if code != "en"}

    texts = []  # (key, [text per language], is_template)
    plurals = []  # (key, [{form: text} per language])
    warnings = []
    for e in entries:
        if e.phone:
            if e.phone in en_plurals:
                if e.flags or e.en:
                    fail(f"{e.key}: flags on a plural are not supported")
                per = []
                for code, _, _ in LANGS:
                    forms = phone[code][1].get(e.phone)
                    if forms is None:
                        fail(f"{e.key}: the phone's {code} has no plural {e.phone}")
                    eng_union = " ".join(en_plurals[e.phone].values())
                    for form, t in forms.items():
                        check_placeholders(f"{e.key} ({code}.{form})", eng_union, t, form)
                    per.append(dict(forms))
                plurals.append((e.key, per))
                continue
            if e.phone not in en_strings:
                fail(f"{e.key}: the phone has no string {e.phone}")
            english = en_strings[e.phone]
            per = []
            for code, _, _ in LANGS:
                t = phone[code][0].get(e.phone)
                if t is None:
                    fail(f"{e.key}: the phone's {code} has no {e.phone}")
                check_placeholders(f"{e.key} ({code})", english, t)
                if "click" in e.flags:
                    t = adapt(code, e.key, t)
                elif touch_words(code, t):
                    warnings.append(f"{e.key} ({code}) has a touch word: {t!r}")
                if "upper" in e.flags:
                    t = upper(code, t)
                if code == "en" and e.en is not None:
                    t = e.en
                per.append(t)
            texts.append((e.key, per, bool(placeholders(english))))
        elif isinstance(e.own, dict):
            for form in ("one", "other"):
                if form not in e.own:
                    fail(f"{e.key}: the English plural needs {form}")
            union = " ".join(e.own.values())
            per = [dict(e.own)]
            for code, _, _ in LANGS[1:]:
                slot = own[code].get(e.key)
                if slot is None or code not in slot:
                    fail(f"{e.key}: no {code} translation in i18n/desktop/{code}.txt")
                if slot.get("en") != e.own:
                    fail(f"{e.key}: the English in i18n/desktop/{code}.txt is out of date")
                forms = slot[code]
                if not isinstance(forms, dict):
                    fail(f"{e.key} ({code}): a plural needs forms ({code}.one: ...)")
                for form in NEEDED[code]:
                    if not forms.get(form):
                        fail(f"{e.key} ({code}): the form {form} is missing")
                for form, t in forms.items():
                    if form not in CATEGORIES:
                        fail(f"{e.key} ({code}): no plural form {form}")
                    check_placeholders(f"{e.key} ({code}.{form})", union, t, form)
                per.append(dict(forms))
            plurals.append((e.key, per))
        else:
            english = e.own
            per = [english]
            for code, _, _ in LANGS[1:]:
                slot = own[code].get(e.key)
                if slot is None or not slot.get(code):
                    fail(f"{e.key}: no {code} translation in i18n/desktop/{code}.txt")
                if slot.get("en") != english:
                    fail(f"{e.key}: the English in i18n/desktop/{code}.txt is out of date")
                t = slot[code]
                if isinstance(t, dict):
                    fail(f"{e.key} ({code}): plural forms for a plain text")
                check_placeholders(f"{e.key} ({code})", english, t)
                per.append(t)
            texts.append((e.key, per, bool(placeholders(english))))
    known = {e.key for e in entries}
    for code in own:
        for key in own[code]:
            if key not in known:
                fail(f"i18n/desktop/{code}.txt has {key}, which the catalog no longer has")
    return entries, texts, plurals, warnings


# ----- the stamp: what table.rs was made from -----

def inputs():
    """The files table.rs is made from, as (name, bytes), in a fixed order. The Rust test
    (src/i18n/mod.rs) reads the same files in the same order."""
    out = [("catalog.txt", lf(CATALOG))]
    for code, _, _ in LANGS[1:]:
        p = own_path(code)
        out.append((f"desktop/{code}.txt", lf(p) if os.path.exists(p) else b""))
    for _, folder, twins in LANGS:
        for f in [folder] + twins:
            for name in folder_files(f):
                out.append((f"{f}/{name}", lf(os.path.join(RES, f, name))))
    return out


def fnv1a64(data, h=0xCBF29CE484222325):
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def stamp():
    h = 0xCBF29CE484222325
    for name, data in inputs():
        h = fnv1a64(name.encode() + b"\0" + data + b"\0", h)
    return h


# ----- writing -----

def rust_str(s):
    out = []
    for c in s:
        if c == "\\":
            out.append("\\\\")
        elif c == '"':
            out.append('\\"')
        elif c == "\n":
            out.append("\\n")
        elif c == "\t":
            out.append("\\t")
        elif ord(c) < 0x20 or 0x7F <= ord(c) < 0xA0 or c in "‎‏؜‪‫‬‭‮⁦⁧⁨⁩   ​﻿­":
            out.append("\\u{%x}" % ord(c))
        else:
            out.append(c)
    return '"' + "".join(out) + '"'


def from_the_right(code, text):
    """A right-to-left language's line that starts with a name or a Latin word would be laid out
    left to right (a line goes by its first letter): RIGHT-TO-LEFT MARK in front says which way
    it reads. A line with no letter of the language ("SMART", "%1$s MB") stays as it is, unless
    it is only a frame for several pieces ("%1$s: %2$s")."""
    if code not in ("ar", "he"):
        return text

    def line(t):
        kinds = [unicodedata.bidirectional(c) for c in PLACEHOLDER.sub(
            lambda m: "A" if m.group(2) == "s" else "1", t)]
        first = next((k for k in kinds if k in ("L", "R", "AL")), None)
        own = "R" in kinds or "AL" in kinds
        frame = len(placeholders(t)) > 1 and not re.search(r"[^\W\d_]", PLACEHOLDER.sub("", t))
        return "\u200f" + t if first == "L" and (own or frame) else t

    return "\n".join(line(t) for t in text.split("\n"))


def doc(s):
    return s.replace("\n", " ").replace("*/", "* /")


def render(texts, plurals):
    n_texts = len(texts)
    n_plurals = len(plurals)
    n = n_texts + n_plurals * len(CATEGORIES)
    lines = []
    w = lines.append
    w("// Copyright (c) 2026 LatentJam Project")
    w("// SPDX-License-Identifier: Apache-2.0")
    w("")
    w("// @generated by desktop/tools/i18n_strings.py from crates/lj-ui/i18n/catalog.txt, the")
    w(f"// phone's {RES_REL}/values*/ and crates/lj-ui/i18n/desktop/. Do not edit:")
    w("// change those and run `python3 tools/i18n_strings.py` in desktop/.")
    w("")
    w("#![allow(clippy::all)]")
    w("")
    w("/// What this file was made from (FNV-1a 64 of the inputs; see `stamp` in the generator).")
    w("#[cfg(test)]")
    w(f"pub(super) const STAMP: u64 = 0x{stamp():016x};")
    w("")
    w("/// The languages, in the order of [`super::Lang`].")
    w("#[rustfmt::skip]")
    w(f"pub(super) const CODES: [&str; {len(LANGS)}] = [")
    for code, _, _ in LANGS:
        w(f'    "{code}",')
    w("];")
    w("")
    w(f"/// Texts, then {len(CATEGORIES)} plural forms (zero, one, two, few, many, other) per plural.")
    w("#[cfg(test)]")
    w(f"pub(super) const COUNT: usize = {n};")
    w(f"pub(super) const PLURAL_BASE: usize = {n_texts};")
    w("")
    blobs, offsets = [], []
    for li, (code, _, _) in enumerate(LANGS):
        pieces = [per[li] for _, per, _ in texts]
        for _, per in plurals:
            forms = per[li]
            pieces += [forms.get(c, "") for c in CATEGORIES]
        pieces = [from_the_right(code, p) for p in pieces]
        offs, total = [0], 0
        for p in pieces:
            total += len(p.encode("utf-8"))
            offs.append(total)
        if total >= 2 ** 32:
            fail("a language's texts do not fit u32 offsets")
        blobs.append(pieces)
        offsets.append(offs)
    w("/// Per language: its texts one after another.")
    w(f"pub(super) static BLOB: [&str; {len(LANGS)}] = [")
    for li, (code, _, _) in enumerate(LANGS):
        w(f"    // {code}")
        w("    concat!(")
        for p in blobs[li]:
            if p:
                w(f"        {rust_str(p)},")
        w("    ),")
    w("];")
    w("")
    w("/// Per language: where each text starts in its blob (and the end, last).")
    w("#[rustfmt::skip]")
    w(f"pub(super) static OFFSETS: [[u32; {n + 1}]; {len(LANGS)}] = [")
    for li in range(len(LANGS)):
        row = ", ".join(str(o) for o in offsets[li])
        w(f"    [{row}],")
    w("];")
    w("")
    w("/// The plain texts: no placeholders, the language's own words as they are.")
    w("pub mod text {")
    for i, (key, per, templ) in enumerate(texts):
        if templ:
            continue
        w(f"    /// {doc(per[0])}")
        w("    #[inline]")
        if key.startswith("menu_"):
            # The menu bar's words: only macOS has one.
            w('    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]')
        w(f"    pub fn {key}() -> &'static str {{")
        w(f"        super::super::get({i})")
        w("    }")
    w("}")
    w("")
    w("/// Texts with placeholders (`%1$s`, `%1$d`), for [`super::fmt`], and plurals by count.")
    w("pub mod tmpl {")
    for i, (key, per, templ) in enumerate(texts):
        if not templ:
            continue
        w(f"    /// {doc(per[0])}")
        w("    #[inline]")
        if key.startswith("menu_"):
            # The menu bar's words: only macOS has one.
            w('    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]')
        w(f"    pub fn {key}() -> &'static str {{")
        w(f"        super::super::get({i})")
        w("    }")
    for p, (key, per) in enumerate(plurals):
        w(f"    /// {doc(per[0].get('other', ''))}")
        w("    #[inline]")
        if key.startswith("menu_"):
            # The menu bar's words: only macOS has one.
            w('    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]')
        w(f"    pub fn {key}(n: u64) -> &'static str {{")
        w(f"        super::super::plural({p}, n)")
        w("    }")
    w("}")
    w("")
    w("/// Every key, for the tests: (name, index, is a plural).")
    w("#[cfg(test)]")
    w(f"pub(super) static KEYS: [(&str, usize, bool); {n_texts + n_plurals}] = [")
    for i, (key, _, _) in enumerate(texts):
        w(f'    ("{key}", {i}, false),')
    for p, (key, _) in enumerate(plurals):
        w(f'    ("{key}", {p}, true),')
    w("];")
    return "\n".join(lines) + "\n"


def template(entries):
    """Refreshes i18n/desktop/<code>.txt: every desktop key with its English, its notes and the
    translation kept (or an empty line for a new or changed one)."""
    for code, _, _ in LANGS[1:]:
        old = parse_own(code)
        out = [
            f"# LatentJam desktop: the window's own words in {NAMES[code]} ({code}).",
            "# Translated for the desktop, not reviewed by a native speaker.",
            "#",
            "# Each entry: [key], notes (##), the English (en:), then the translation; a plural",
            "# gives each form the language needs (" + ", ".join(NEEDED[code]) + ").",
            "# Placeholders (%1$s, %1$d) stay as they are. Regenerate with",
            "# `python3 tools/i18n_strings.py` in desktop/.",
            "",
        ]
        for e in entries:
            if e.own is None:
                continue
            slot = old.get(e.key, {})
            fresh = slot.get("en") == e.own
            out.append(f"[{e.key}]")
            for note in e.notes:
                out.append(f"## {note}")
            if isinstance(e.own, dict):
                for form in ("one", "other"):
                    out.append(f"en.{form}: {e.own[form]}")
                have = slot.get(code) if fresh and isinstance(slot.get(code), dict) else {}
                for form in NEEDED[code]:
                    out.append(f"{code}.{form}: {have.get(form, '')}".rstrip())
            else:
                out.append(f"en: {e.own}")
                have = slot.get(code) if fresh and isinstance(slot.get(code), str) else ""
                out.append(f"{code}: {have}".rstrip())
            out.append("")
        os.makedirs(OWN, exist_ok=True)
        with open(own_path(code), "w", encoding="utf-8") as f:
            f.write("\n".join(out))


def check_one(code):
    """Checks one language's desktop translations alone (for whoever translates them)."""
    entries = parse_catalog()
    own = parse_own(code)
    missing = []
    for e in entries:
        if e.own is None:
            continue
        slot = own.get(e.key, {})
        if slot.get("en") != e.own:
            missing.append(f"{e.key} (English out of date)")
            continue
        t = slot.get(code)
        if isinstance(e.own, dict):
            union = " ".join(e.own.values())
            if not isinstance(t, dict) or any(not t.get(f) for f in NEEDED[code]):
                missing.append(f"{e.key} (forms {NEEDED[code]})")
                continue
            for form, x in t.items():
                if form not in CATEGORIES:
                    fail(f"{e.key} ({code}): no plural form {form}")
                check_placeholders(f"{e.key} ({code}.{form})", union, x, form)
        else:
            if not t or isinstance(t, dict):
                missing.append(e.key)
                continue
            check_placeholders(f"{e.key} ({code})", e.own, t)
    if missing:
        fail(f"{code}: {len(missing)} to translate: " + ", ".join(missing))
    print(f"{code}: complete")


def main():
    args = sys.argv[1:]
    if args == ["--template"]:
        template(parse_catalog())
        return
    if len(args) == 2 and args[0] == "--check-lang":
        check_one(args[1])
        return
    entries, texts, plurals, warnings = build()
    for w in warnings:
        sys.stderr.write(f"i18n_strings: note: {w}\n")
    text = render(texts, plurals)
    if args == ["--check"]:
        have = open(OUT, encoding="utf-8").read() if os.path.exists(OUT) else ""
        if have != text:
            fail("src/i18n/table.rs is out of date: run `python3 tools/i18n_strings.py`")
        return
    if args:
        fail(f"unknown arguments {args}")
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    own = sum(1 for _, _, _ in texts) + len(plurals)
    print(f"wrote {os.path.relpath(OUT, DESKTOP)}: {len(texts)} texts, {len(plurals)} plurals, "
          f"{len(LANGS)} languages")


if __name__ == "__main__":
    main()
