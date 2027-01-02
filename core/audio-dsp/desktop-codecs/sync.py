# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Refresh project-owned source at a pinned git revision. Not needed during builds."""
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PIN = "cc465cecb1d5308adb4fddd7d1be786194c0b498"
REPO = Path(sys.argv[1]).resolve()
NOTICE = "// Android subset modified by LatentJam. See desktop-codecs/README.md.\n"


def git(*args):
    return subprocess.check_output(["git", "-C", REPO, *args]).decode()


def source(name):
    return git("show", f"{PIN}:desktop/crates/{name}")


def part(s, start, end):
    return s[s.index(start):s.index(end, s.index(start))]


def replace(s, old, new):
    assert s.count(old) == 1, old
    return s.replace(old, new)


def write(p, text):
    path = HERE / p
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(text)


# Keep the original decoder traits but omit unrelated library, tags, and serde.
core = "vendor/lj-core/"
write(core + "Cargo.toml", """# SPDX-License-Identifier: Apache-2.0
[package]
name = "lj-core"
edition.workspace = true
version.workspace = true
license.workspace = true
publish.workspace = true
""")
for name in ("channel_layout.rs", "error.rs"):
    write(core + "src/" + name, source("lj-core/src/" + name))
traits = source("lj-core/src/traits.rs")
write(core + "src/lib.rs", traits[:traits.index("//!")] + NOTICE + """
use std::path::Path;
pub mod channel_layout;
mod error;

pub use channel_layout::{ChannelLayout, MatrixMixdown};
pub use error::{Error, Result};

""" + part(traits, "/// The shape of decoded", "/// The audio-thread").rstrip() + "\n")

for package in ("lj-mp4", "lj-codec-mp3", "lj-codec-aac", "lj-codecs", "lj-codec-alac", "lj-codec-opus", "lj-codec-vorbis"):
    files = git("ls-tree", "-r", "--name-only", PIN, "desktop/crates/" + package).splitlines()
    for entry in files:
        file = entry[len("desktop/crates/"):]
        rel = file[len(package) + 1:]
        if package == "lj-codecs" and rel in ("src/aiff.rs", "src/mp4flac.rs", "src/oggflac.rs"):
            continue
        if rel == "COPYING.libopus":
            write("vendor/" + file, source(file))
            continue
        if rel == "Cargo.toml":
            s = source(file).split("[features]")[0].rstrip()
            if "[dependencies]" not in s:
                s += "\n\n[dependencies]" + source(file).split("[dependencies]")[1].rstrip()
            s = s.replace("# SPDX-License-Identifier: Apache-2.0", "# SPDX-License-Identifier: Apache-2.0\n# Android subset: omit the desktop test harness.")
            if package == "lj-codecs":
                s = s.replace('lj-mp4 = { path = "../lj-mp4" }\n', "")
            if package in ("lj-codec-alac", "lj-codec-vorbis"):
                s += "\n\n[features]\ntestenc = []"
            if package == "lj-codec-opus":
                s = replace(s, "license.workspace = true", 'license = "Apache-2.0 AND BSD-3-Clause"')
            write("vendor/" + file, s + "\n\n[lib]\ntest = false\ndoctest = false\n")
            continue
        if not rel.startswith("src/") or not rel.endswith(".rs") or "test" in rel:
            continue
        original = s = source(file)
        if rel == "src/lib.rs" or file in ("lj-codecs/src/flac/mod.rs", "lj-codec-opus/src/celt/mod.rs", "lj-codec-opus/src/silk/mod.rs"):
            # External test modules and fixture writers are not required.
            s = re.sub(r'#\[cfg\(test\)\]\nmod \w+;\n', '', s)
            s = re.sub(r'#\[cfg\(any\(test, feature = "testenc"\)\)\]\n(?:#\[allow\(clippy::should_implement_trait(?:, clippy::new_without_default)?\)\]\n)?pub mod test\w+;\n', '', s)
        if file == "lj-codec-aac/src/reader.rs":
            s = replace(s, "#[cfg(test)]\nmod he_seek_tests;\n#[cfg(test)]\nmod noise_seek_tests;\n\n", "")
        if file == "lj-mp4/src/table.rs":
            s = replace(s, "MAX_PACKETS: usize = 1 << 24;", "MAX_PACKETS: usize = 1 << 16;")
        if file == "lj-mp4/src/lib.rs":
            s = replace(s, "MAX_MOOV: u64 = 128 << 20;", "MAX_MOOV: u64 = 2 << 20;")
            s = replace(s, "MAX_MOOF: u64 = 32 << 20;", "MAX_MOOF: u64 = 0;")
            s = replace(s, 'b"moof" => moofs.push(b.start),', 'b"moof" => return Err(corrupt("mobile: fragmented MP4")),')
            s = replace(s, 'let mut moofs: Vec<u64>', 'let moofs: Vec<u64>')
            s = replace(s, 'b"ftyp" => {', '''b"ftyp" => {
                    if info.major_brand.is_some() {
                        return Err(corrupt("mobile: repeated file type"));
                    }''')
            s = replace(s, "let mut picked = None;", """// Avoid selecting a different track from MediaExtractor.
        if children(&moov)
            .filter_map(Result::ok)
            .filter(|c| &c.kind == b"trak")
            .count()
            != 1
        {
            return Err(corrupt("mobile: expected one track"));
        }
        let mut picked = None;""")
        if file == "lj-codecs/src/lib.rs":
            s = s[:s.index("//!")] + part(s, "// Index loops", "use std::fs::File;") + "use std::io::{self, Read, Seek};\nuse source::Source;\n" + part(s, "pub const NOT_OUR_FORMAT", "/// The formats") + part(s, "/// Skips any ID3v2", "pub fn sniff_reader").rstrip()
            s = s[:s.rindex("\n}")] + "\n}\n"
            for mod in ("aiff", "mp4flac", "oggflac"):
                s = replace(s, f"pub mod {mod};\n", "")
        if file == "lj-codecs/src/flac/mod.rs":
            s = replace(s, "MAX_FRAME_BYTES: usize = 8 << 20;", "MAX_FRAME_BYTES: usize = 512 << 10;")
            s = replace(s, "MAX_SEEK_POINTS: usize = 65536;", "MAX_SEEK_POINTS: usize = 8192;")
            s = replace(s, "if sample_rate == 0 {", "if channels > 2 || max_block > 8192 || !(8000..=48000).contains(&sample_rate) {")
            s = replace(s, "FLAC: sample rate 0 in STREAMINFO", "FLAC: unsupported mobile format")
            # Frame numbers give a place only when STREAMINFO names one block size.
            s = replace(s, "                    let first = self.info.first_sample(&h)", """                    if !h.variable && (self.info.max_block == 0 || self.info.min_block != self.info.max_block) {
                        return Err(Error::Decode("mobile: unclear FLAC block size".into()));
                    }
                    let first = self.info.first_sample(&h)""")
        if file == "lj-codecs/src/wav.rs":
            s = replace(s, "    Ok(Fmt {", """    if usize::from(le16(b, 12)) != encoding.bytes() * usize::from(channels) {
        return Err(bad("mobile: inconsistent WAVE block alignment"));
    }
    Ok(Fmt {""")
            s = replace(s, "MAX_CHANNELS: u16 = 32;", "MAX_CHANNELS: u16 = 2;")
        if file == "lj-codecs/src/ogg.rs":
            s = replace(s, "use lj_core::{Error, Result};", "use lj_core::Result;")
            s = s[:s.index("/// One reassembled packet.")].rstrip() + "\n"
            s = s[:s.index("//! [`PacketReader`")] + s[s.index("use std::io::{Read, Seek};"):]

            s = replace(s, "MAX_PACKET: usize = 16 << 20;", "MAX_PACKET: usize = 1 << 20;")
        if file == "lj-mp4/src/lib.rs":
            s = replace(s, "buf.resize(p.size as usize, 0);", 'if p.size > 256 << 10 { return Err(corrupt("mobile: oversized packet")); }\n        buf.resize(p.size as usize, 0);')
        if file == "lj-codec-alac/src/config.rs":
            s = replace(s, "MAX_FRAME_LENGTH: u32 = 1 << 18;", "MAX_FRAME_LENGTH: u32 = 8192;")
            s = replace(s, "1..=8).contains(&cfg.num_channels)", "1..=2).contains(&cfg.num_channels)")
        if file == "lj-codec-vorbis/src/codebook.rs":
            s = replace(s, "MAX_SETUP_BYTES: u64 = 48 << 20;", "MAX_SETUP_BYTES: u64 = 4 << 20;")
        if file == "lj-codec-vorbis/src/header.rs":
            s = replace(s, "if channels == 0 || sample_rate == 0 {", "if !(1..=2).contains(&channels) || !(8000..=48000).contains(&sample_rate) {")
        if file == "lj-codec-opus/src/ogg/head.rs":
            s = replace(s, "let (streams, coupled, mapping) = if family == 0 {", 'if family != 0 { return Err(bad("mobile: mapped Opus channels")); }\n    let (streams, coupled, mapping) = if family == 0 {')
        if file in ("lj-codec-opus/src/ogg/reader.rs", "lj-codec-vorbis/src/reader.rs"):
            s = replace(s, "MAX_LINKS: usize = 65_536;", "MAX_LINKS: usize = 2;")
            s = replace(s, "let raw = find_links(ogg.pages())?;", 'let raw = find_links(ogg.pages())?;\n        if raw.len() != 1 { return Err(Error::Unsupported("mobile: expected one Ogg link".into())); }')
        if file == "lj-codec-alac/src/reader.rs":
            # Never replace damaged packets or missing channels with silence.
            s = replace(s, part(s, "    /// A packet with sound", "    buf: Vec<u8>,"), "")
            s = replace(s, "            proven: false,\n", "")
            s = replace(s, part(s, "    /// The frames of packet", "    pub fn read_i32"), """    /// Decode a block or report a corrupt packet. Never conceal damage for analysis.
""")
            s = replace(s, part(s, "            let n = match self.dec.decode", "            let lo = s.max"), """            let n = self.dec.decode(&self.buf, &mut self.raw)
                .map_err(|e| Error::Decode(format!("lj-codec-alac: packet {i}: {e}")))?;
            if n == 0 || !self.dec.found_sound() || self.dec.features().silent_channels != 0 {
                return Err(Error::Decode("mobile: incomplete ALAC packet".into()));
            }
""")
        if file == "lj-codecs/src/flac/frame.rs":
            s = replace(s, 'if sample_rate == 0 {\n        return Err(FrameError::Invalid("no sample rate"));', '''if sample_rate == 0 || sample_rate != sp.sample_rate || block_size > 8192 {
        return Err(FrameError::Invalid("mobile: unsupported FLAC block size or sample rate"));''')
        if file in ("lj-codec-opus/src/ogg/reader.rs", "lj-codec-vorbis/src/reader.rs"):
            s = replace(s, "let mut granule = None;", """let mut granule = None;
    // A single packet bound is insufficient for pages without a granule.
    let mut bytes_left: usize = 2 << 20;
    let mut packets_left: usize = 512;""")
            s = replace(s, "if p.after_gap {\n            list.clear();\n        }", """if p.after_gap || packets_left == 0 || p.data.len() > bytes_left {
            return Err(Error::Decode("mobile: damaged or oversized Ogg group".into()));
        }
        packets_left -= 1;
        bytes_left -= p.data.len();""")
            s = replace(s, "let lost = first.as_ref().is_some_and(|p| p.after_gap);", """let lost = first.as_ref().is_some_and(|p| p.after_gap);
    if lost { return Err(Error::Decode("mobile: gap in first Ogg packets".into())); }""")
            s = replace(s, "let end = link_end(pages, group_end, &serials, len)?;", """if serials.len() != 1 {
            return Err(Error::Decode("mobile: multiplexed Ogg".into()));
        }
        let end = link_end(pages, group_end, &serials, len)?;""")
        if file == "lj-codec-vorbis/src/codebook.rs":
            # The intermediate multiplicands are f64. The resulting lookup table is f32.
            s = replace(s, "budget.take(count * 4 + table_len * 4)?;", "budget.take(count * 8 + table_len * 4)?;")
        if file in ("lj-codec-opus/src/ogg/reader.rs", "lj-codec-vorbis/src/reader.rs"):
            counter = "bad" if package == "lj-codec-opus" else "dropped"
            mark = "let c = sp.map_or(0,"
            s = replace(s, mark, f'if {counter} != 0 {{ return Err(Error::Decode("mobile: invalid initial Ogg packet".into())); }}\n    ' + mark)
        if package in ("lj-mp4", "lj-codecs", "lj-codec-alac", "lj-codec-vorbis", "lj-codec-opus"):
            # Format edits without touching sibling modules or requiring test sources.
            if original != s:
                s = subprocess.run(["rustfmt", "--edition", "2021", "--config", "skip_children=true", "--emit", "stdout"], input=s, capture_output=True, text=True, check=True).stdout
        if package == "lj-codec-opus" and rel.endswith("tables.rs"):
            s = s.rstrip() + "\n"
        if original != s:
            s = replace(s, "// SPDX-License-Identifier: Apache-2.0\n", "// SPDX-License-Identifier: Apache-2.0\n" + NOTICE)
        write("vendor/" + file, s)

pcm = source("lj-analysis/src/audio/pcm.rs")
write("src/pcm.rs", pcm[:pcm.index("//!")] + NOTICE + "\n" +
      part(pcm, "/// A float sample as", "/// `resampleLinear`") +
      part(pcm, "/// `resampleLinear`", "#[cfg(test)]").rstrip() + "\n")
