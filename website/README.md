# LatentJam website

The static site at https://latentjam.com, published with GitHub Pages. No framework, no trackers,
nothing loaded from other sites.

| File | What it is |
|---|---|
| `index.html` | the page, with `{{…}}` places that the build fills in |
| `styles.css`, `script.js` | look and behaviour |
| `pick-download.js` | which file fits the visitor's system; a pure function |
| `releases.json` | versions, sizes and links of every download; written by a script |
| `media/` | screenshots (WebP), named as in `SHOTS` in `tools/build_site.py` |
| `covers/` | the invented album covers |
| `fonts/` | Roboto, the app's own typeface, cut down to Latin, with its licence |
| `altstore.json` | the AltStore/SideStore source. The iPhone app's users subscribe to this file by its address, so it must not move. `tools/release/altstore-source.py` writes it |

## Preview

From the repository root:

```sh
python3 tools/build_site.py
python3 -m http.server 4173 --bind 127.0.0.1 --directory build/site
```

Open http://127.0.0.1:4173/ and build again after a change. A missing screenshot shows as a dashed
frame, and the build lists it.

Tests:

```sh
node --test website/test/pick-download.test.mjs
python3 -m unittest discover -s tools/site -p "test_*.py"
```

## Releases

The page never asks GitHub anything: links are written into it when it is built. After a phone or a
desktop release is published:

1. `python3 tools/site_releases.py` rewrites `releases.json` from the newest `v*` release and the
   newest `desktop-v*` release (`releases/latest` is always the phone app, so it can't be used for both).
2. Read what the numbers don't cover, in `index.html` and `script.js`: system requirements, "beta" and
   "alpha", installation warnings, the sentence about what has been tried by hand. The same
   requirements are in `pick-download.js` and its tests.
3. Commit to `main` and publish.

Publishing stops if `releases.json` is behind GitHub or a screenshot is missing.

## Publish

Actions → Publish website → Run workflow on `main`. It only runs by hand. Settings → Pages → Source is
GitHub Actions, and only `build/site` is uploaded. The custom domain is set in Settings → Pages; the
email records of the domain are separate.

## How a download is chosen

`pick-download.js` names a file only when it would run, and otherwise gives a reason; the page then
says why and points to the list. The full list is plain HTML and works without JavaScript. Known limits:

- Every Mac says "Intel". Chromium browsers tell the truth when asked, Safari and Firefox don't, so
  the button always says "Apple silicon only".
- Windows on ARM shows up only in Chromium browsers; elsewhere the button offers x64 with a link to arm64.
- An iPad calls itself a Mac and is recognised by its touch screen. The iOS app is built for iPhone only.
- Chrome on Linux says x86-64 even on ARM; the processor hint corrects it.

What the browser says stays in the browser.

## Content

- Every claim comes from the main `README.md`, a release page, `PRIVACY.md` or the code. The phone's
  features are not the desktop's: check the desktop branch before writing about them.
- Screenshots show the real app with the invented library of `tools/readme/generate_demo_catalogue.py`.
  Screenshots of the desktop program are published only with the owner's yes.
- Contact: founder@latentjam.com.
