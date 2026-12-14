// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: WritePlan.kt (TagSpace, ByteWrite, OutputSegment, StreamTransform,
// StreamRefusedException, WritePlan), WritePlans.kt (WritePlans, ByteDiff), TagIo.kt (ByteSink),
// TagCodec.kt (EditChecks, Digests)
//
// Kotlin throws `StreamRefusedException` (and lets an I/O failure of the sink unwind); here both are
// a `StreamError`. Kotlin's `require` in `InPlacePatch`'s constructor is `InPlacePatch::new`
// answering `None`, which a codec turns into the refusal `planSafely` would have made of the throw.

use std::fmt;
use std::io;
use std::rc::Rc;

use crate::checksums::Crc32;
use crate::pictures::CoverTarget;
use crate::tag_io::Source;
use crate::tag_model::{CoverEdit, TagEdits, TagRefusal};

/// Space a codec leaves for later edits whenever it has to lay a structure out anew.
pub const SPARE_BYTES: i32 = 16 * 1024;

/// Copy granularity: large enough to amortise calls, small enough to never hold a file.
pub const COPY_CHUNK: i32 = 1 << 20;

/// Sequential output of a streaming rewrite.
pub trait ByteSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
}

impl ByteSink for Vec<u8> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.extend_from_slice(bytes);
        Ok(())
    }
}

/// Why a stream stopped: Kotlin's `StreamRefusedException`, or an I/O failure of the sink.
#[derive(Debug)]
pub enum StreamError {
    /// The stream turned out, mid-copy, to be something the plan cannot honour.
    Refused(TagRefusal),
    Io(io::Error),
}

impl From<io::Error> for StreamError {
    fn from(e: io::Error) -> Self {
        StreamError::Io(e)
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamError::Refused(reason) => write!(f, "{reason:?}"),
            StreamError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Overwrite the file at `offset` with `bytes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteWrite {
    pub offset: i64,
    pub bytes: Vec<u8>,
}

impl ByteWrite {
    pub fn new(offset: i64, bytes: Vec<u8>) -> ByteWrite {
        ByteWrite { offset, bytes }
    }
}

/// A length-preserving, streaming rewrite of a run of source bytes.
pub trait StreamTransform {
    /// Fresh state for one pass.
    fn start(&self) -> Box<dyn StreamPass>;
}

/// One pass of a [`StreamTransform`].
pub trait StreamPass {
    /// The next chunk of input; may hold bytes back until a whole unit (a page) has arrived.
    fn process(&mut self, chunk: &[u8], sink: &mut dyn ByteSink) -> Result<(), StreamError>;

    /// Emits what is held back; a refusal when input ended mid-unit.
    fn finish(&mut self, sink: &mut dyn ByteSink) -> Result<(), StreamError>;
}

/// One piece of a rewritten file, in output order.
#[derive(Clone)]
pub enum OutputSegment {
    Bytes(Vec<u8>),
    /// `length` bytes of the original, starting at `source_offset`, unchanged.
    Copy {
        source_offset: i64,
        length: i64,
    },
    /// `length` bytes of the original passed through `transform`, which emits exactly as many
    /// bytes as it receives.
    Transformed {
        source_offset: i64,
        length: i64,
        transform: Rc<dyn StreamTransform>,
    },
}

impl OutputSegment {
    /// Bytes this segment contributes to the output.
    pub fn length(&self) -> i64 {
        match self {
            OutputSegment::Bytes(bytes) => bytes.len() as i64,
            OutputSegment::Copy { length, .. } | OutputSegment::Transformed { length, .. } => {
                *length
            }
        }
    }
}

impl fmt::Debug for OutputSegment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputSegment::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
            OutputSegment::Copy {
                source_offset,
                length,
            } => write!(f, "Copy({source_offset}, {length})"),
            OutputSegment::Transformed {
                source_offset,
                length,
                ..
            } => write!(f, "Transformed({source_offset}, {length})"),
        }
    }
}

/// Overwrite `writes` and set the length to `new_length`. The audio is never read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InPlacePatch {
    writes: Vec<ByteWrite>,
    new_length: i64,
}

impl InPlacePatch {
    /// `None` for a write past the end the file is cut to, or before its start: a codec bug.
    pub fn new(writes: Vec<ByteWrite>, new_length: i64) -> Option<InPlacePatch> {
        if new_length < 0 {
            return None;
        }
        for write in &writes {
            if write.offset < 0 || write.bytes.len() as i64 > new_length - write.offset {
                return None;
            }
        }
        Some(InPlacePatch { writes, new_length })
    }

    pub fn writes(&self) -> &[ByteWrite] {
        &self.writes
    }

    pub fn new_length(&self) -> i64 {
        self.new_length
    }
}

/// What a codec decided to do with a file.
#[derive(Clone, Debug)]
pub enum WritePlan {
    /// The edit changes nothing; do not open the file for writing.
    NoChange,
    InPlacePatch(InPlacePatch),
    /// Build a new file from the segments; used only when spare space ran out.
    StreamingRewrite(Vec<OutputSegment>),
    Refused(TagRefusal),
}

impl WritePlan {
    /// An in-place patch, or the refusal `planSafely` makes of a patch that breaks its invariants.
    pub fn patch(writes: Vec<ByteWrite>, new_length: i64) -> WritePlan {
        match InPlacePatch::new(writes, new_length) {
            Some(patch) => WritePlan::InPlacePatch(patch),
            None => WritePlan::Refused(TagRefusal::PlanInconsistent),
        }
    }

    /// The length of a streaming rewrite's output.
    pub fn rewrite_length(segments: &[OutputSegment]) -> i64 {
        segments.iter().map(OutputSegment::length).sum()
    }
}

/// Counts what passes through to the sink.
struct CountingSink<'a> {
    sink: &'a mut dyn ByteSink,
    count: i64,
}

impl ByteSink for CountingSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.count += bytes.len() as i64;
        self.sink.write(bytes)
    }
}

/// Reads `length` bytes at `offset` in chunks; `Truncated` when the range is not readable.
fn copy(
    source: &dyn Source,
    offset: i64,
    length: i64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), StreamError>,
) -> Result<(), StreamError> {
    if offset < 0 || length < 0 || offset > source.length() || length > source.length() - offset {
        return Err(StreamError::Refused(TagRefusal::Truncated));
    }
    let mut position = offset;
    let end = offset + length;
    while position < end {
        let count = i64::from(COPY_CHUNK).min(end - position);
        let chunk = source
            .read(position, count)
            .ok_or(StreamError::Refused(TagRefusal::Truncated))?;
        emit(&chunk)?;
        position += count;
    }
    Ok(())
}

/// Writes the output of a streaming rewrite to `sink`, reading from `source`.
pub fn stream(
    source: &dyn Source,
    segments: &[OutputSegment],
    sink: &mut dyn ByteSink,
) -> Result<(), StreamError> {
    for segment in segments {
        match segment {
            OutputSegment::Bytes(bytes) => sink.write(bytes)?,
            OutputSegment::Copy {
                source_offset,
                length,
            } => copy(source, *source_offset, *length, &mut |chunk| {
                sink.write(chunk).map_err(StreamError::Io)
            })?,
            OutputSegment::Transformed {
                source_offset,
                length,
                transform,
            } => {
                // A transform must emit exactly what it reads; anything else breaks every later offset.
                let mut counted = CountingSink {
                    sink: &mut *sink,
                    count: 0,
                };
                let mut pass = transform.start();
                copy(source, *source_offset, *length, &mut |chunk| {
                    pass.process(chunk, &mut counted)
                })?;
                pass.finish(&mut counted)?;
                if counted.count != *length {
                    return Err(StreamError::Refused(TagRefusal::PlanInconsistent));
                }
            }
        }
    }
    Ok(())
}

/// The complete resulting file, or `None` for a refusal. For tests and small files.
pub fn apply_in_memory(original: &[u8], plan: &WritePlan) -> Result<Option<Vec<u8>>, StreamError> {
    match plan {
        WritePlan::NoChange => Ok(Some(original.to_vec())),
        WritePlan::Refused(_) => Ok(None),
        WritePlan::InPlacePatch(patch) => {
            let length = usize::try_from(patch.new_length)
                .map_err(|_| StreamError::Refused(TagRefusal::PlanInconsistent))?;
            let mut out = original.to_vec();
            out.resize(length, 0);
            for write in &patch.writes {
                let at = write.offset as usize;
                if let Some(target) = out.get_mut(at..at + write.bytes.len()) {
                    target.copy_from_slice(&write.bytes);
                }
            }
            Ok(Some(out))
        }
        WritePlan::StreamingRewrite(segments) => {
            let mut sink = Vec::new();
            stream(&crate::tag_io::Bytes(original), segments, &mut sink)?;
            Ok(Some(sink))
        }
    }
}

/// Differing runs closer than this merge: a few larger writes beat many tiny ones.
pub const MERGE_GAP: usize = 64;

/// Overwrites turning `old` into `new`, both starting at file offset `base`.
pub fn diff_writes(base: i64, old: &[u8], new: &[u8]) -> Vec<ByteWrite> {
    let mut out = Vec::new();
    let common = old.len().min(new.len());
    let mut start: Option<usize> = None;
    let mut last = 0usize;
    let run = |from: usize, to: usize| ByteWrite::new(base + from as i64, new[from..to].to_vec());
    for i in 0..common {
        if old[i] == new[i] {
            continue;
        }
        if let Some(s) = start {
            if i - last > MERGE_GAP {
                out.push(run(s, last + 1));
                start = None;
            }
        }
        if start.is_none() {
            start = Some(i);
        }
        last = i;
    }
    if new.len() > common {
        // Bytes past the old end are always written; a pending run close to them joins in.
        match start {
            Some(s) if common - last <= MERGE_GAP => out.push(run(s, new.len())),
            _ => {
                if let Some(s) = start {
                    out.push(run(s, last + 1));
                }
                out.push(run(common, new.len()));
            }
        }
    } else if let Some(s) = start {
        out.push(run(s, last + 1));
    }
    out
}

/// [`diff_writes`] as a plan: `NoChange` when nothing differs and the length stays.
pub fn patch_or_no_change(
    base: i64,
    old: &[u8],
    new: &[u8],
    new_length: i64,
    old_length: i64,
) -> WritePlan {
    let writes = diff_writes(base, old, new);
    if writes.is_empty() && new_length == old_length {
        WritePlan::NoChange
    } else {
        WritePlan::patch(writes, new_length)
    }
}

/// Checks that do not depend on the format, run before any format work.
pub fn edit_refusal(edits: &TagEdits) -> Option<TagRefusal> {
    if !edits.numbers_are_valid() {
        return Some(TagRefusal::InvalidNumber);
    }
    if matches!(edits.cover, CoverEdit::Replace { .. })
        && CoverTarget::replacement(&edits.cover).is_none()
    {
        return Some(TagRefusal::UnsupportedImage);
    }
    None
}

/// CRC-32 of `length` bytes at `offset`, read in chunks; `None` when the range is not readable.
pub fn crc32_range(source: &dyn Source, offset: i64, length: i64) -> Option<i64> {
    if offset < 0 || length < 0 || offset > source.length() || length > source.length() - offset {
        return None;
    }
    let mut crc = Crc32::new();
    let mut position = offset;
    let end = offset + length;
    while position < end {
        let count = i64::from(COPY_CHUNK).min(end - position);
        let chunk = source.read(position, count)?;
        crc.update(&chunk);
        position += count;
    }
    Some(crc.value())
}
