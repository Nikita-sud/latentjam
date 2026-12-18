# Stand-ins for two crates.io crates

winit (with its `wayland` feature) and smithay-client-toolkit 0.20 depend on
`wayland-protocols-plasma` and `wayland-protocols-misc`. Both crates declare MIT, but besides the
one protocol each of them is used for here they compile protocol descriptions (XML files that
`wayland-scanner` turns into Rust code) that declare LGPL-2.1-or-later: 17 of the 30 in
`wayland-protocols-plasma` 0.3.12, including `blur.xml`, the one winit uses, and
`server-decoration.xml` in `wayland-protocols-misc` 0.3.12.

The `[patch.crates-io]` table of `desktop/Cargo.toml` puts the two crates of this folder in their
place. Each has the same name, version 0.3.12+latentjam (which the dependents' `^0.3.8` and
`^0.3.6` accept), the same `client` feature, and the same Rust paths for the one protocol its
dependent uses; nothing else. They build only for Linux (as the crates they replace), so they are
excluded from the workspace rather than members of it.

## wayland-protocols-plasma: KWin's blur, from our own description

| File | Where it comes from |
|---|---|
| `Cargo.toml`, `src/lib.rs` | written here; Apache-2.0 |
| `protocols/blur.xml` | written here; Apache-2.0 |

winit uses `blur::client::org_kde_kwin_blur::OrgKdeKwinBlur` and
`blur::client::org_kde_kwin_blur_manager::OrgKdeKwinBlurManager` (to ask KWin to blur behind a
transparent window). `protocols/blur.xml` is our own description of that protocol's wire format.
Only the facts a client needs to talk to a compositor that speaks it were taken from KWin's
`blur.xml`: the protocol's and the two interfaces' names and versions, the names and order of the
requests (the order gives the opcodes), the names and types of their arguments, which argument may
be null, and which request is the destructor. The text of the descriptions in it is ours; none of
KWin's is copied. `wayland-scanner` generates the Rust code from it when the crate is compiled.

## wayland-protocols-misc: input-method-unstable-v2, an unchanged MIT copy

| File | Where it comes from |
|---|---|
| `Cargo.toml`, `src/lib.rs` | written here; Apache-2.0 |
| `protocols/input-method-unstable-v2.xml` | copied byte for byte from `wayland-protocols-misc` 0.3.12; MIT, the licence and copyright lines in its `<copyright>` block |

smithay-client-toolkit uses `zwp_input_method_v2::client::...` (and re-exports the crate as
`reexports::protocols_misc`). The protocol refers to text-input-unstable-v3, whose code comes from
the `wayland-protocols` crate, as in the original. The copyright block of the XML file is printed in
`THIRD-PARTY-NOTICES.txt`.

## Checks

`tools/third_party_licenses.py --check` fails if a protocol description that a crate of the
build compiles, a licence the crate declares, or a licence text it ships names a copyleft licence
(GPL, LGPL, AGPL, MPL, EPL, CDDL, EUPL and the like), except where the script names the exception
and why.
