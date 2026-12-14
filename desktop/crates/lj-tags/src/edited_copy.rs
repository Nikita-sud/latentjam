// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: EditedCopy.kt

//! Writes a file with an edit applied to a sink, byte for byte what saving the edit into the file
//! itself would leave. The source is only read, so this is how a file that is not in its place
//! yet (an import still being staged) gets its tags on the way there.

use crate::tag_codec;
use crate::tag_io::{RandomAccessSource, Reader, Source};
use crate::tag_model::{TagEdits, TagRefusal};
use crate::write_plan::{self, ByteSink, InPlacePatch, StreamError, WritePlan, COPY_CHUNK};

/// `Ok(false)`, with nothing written, when no codec knows the container or its codec refuses the
/// edit: the caller still has the untouched source to copy. A source that turns out truncated
/// while it is being read is `Err(Refused(Truncated))` and a read failure `Err(Io)`, after which
/// whatever `sink` received is to be thrown away.
pub fn write_edited_copy(
    source: &dyn RandomAccessSource,
    edits: &TagEdits,
    sink: &mut dyn ByteSink,
) -> Result<bool, StreamError> {
    let Some(codec) = tag_codec::for_source(source)? else {
        return Ok(false);
    };
    let plan = tag_codec::plan_safely(codec, source, edits);
    let reader = Reader::new(source);
    let result = match &plan {
        WritePlan::Refused(_) => Ok(false),
        WritePlan::NoChange => copy_range(&reader, 0, reader.length(), sink).map(|()| true),
        WritePlan::InPlacePatch(patch) => stream_patched(&reader, patch, sink),
        WritePlan::StreamingRewrite(segments) => {
            write_plan::stream(&reader, segments, sink).map(|()| true)
        }
    };
    // Kotlin's source throws its I/O error; here the reader kept it.
    match reader.take_error() {
        Some(e) => Err(StreamError::Io(e)),
        None => result,
    }
}

/// The file `plan` would leave of `source`, written front to back: its writes in file order, the
/// source between them, zeros where the file grows past what either holds (as a file extended in
/// place reads). `Ok(false)`, with nothing written, when two writes overlap, which no codec plans
/// and which has no single reading in a stream.
pub fn stream_patched(
    source: &dyn Source,
    plan: &InPlacePatch,
    sink: &mut dyn ByteSink,
) -> Result<bool, StreamError> {
    let mut writes: Vec<_> = plan
        .writes()
        .iter()
        .filter(|w| !w.bytes.is_empty())
        .collect();
    // Kotlin's sortedBy is stable, as is this.
    writes.sort_by_key(|w| w.offset);
    for pair in writes.windows(2) {
        if pair[1].offset < pair[0].offset + pair[0].bytes.len() as i64 {
            return Ok(false);
        }
    }
    let mut position = 0i64;
    for write in writes {
        fill_to(source, position, write.offset, sink)?;
        sink.write(&write.bytes)?;
        position = write.offset + write.bytes.len() as i64;
    }
    fill_to(source, position, plan.new_length(), sink)?;
    Ok(true)
}

/// Bytes `from` until `until` of the patched file where no write lands: the source's, then zeros
/// past its end.
fn fill_to(
    source: &dyn Source,
    from: i64,
    until: i64,
    sink: &mut dyn ByteSink,
) -> Result<(), StreamError> {
    let source_end = until.min(source.length());
    if source_end > from {
        copy_range(source, from, source_end - from, sink)?;
    }
    let mut zeros = until - from.max(source_end);
    if zeros <= 0 {
        return Ok(());
    }
    let chunk = vec![0u8; zeros.min(i64::from(COPY_CHUNK)) as usize];
    while zeros > 0 {
        let count = zeros.min(chunk.len() as i64) as usize;
        sink.write(&chunk[..count])?;
        zeros -= count as i64;
    }
    Ok(())
}

fn copy_range(
    source: &dyn Source,
    offset: i64,
    length: i64,
    sink: &mut dyn ByteSink,
) -> Result<(), StreamError> {
    let mut position = offset;
    let end = offset + length;
    while position < end {
        let count = i64::from(COPY_CHUNK).min(end - position);
        let chunk = source
            .read(position, count)
            .ok_or(StreamError::Refused(TagRefusal::Truncated))?;
        sink.write(&chunk)?;
        position += count;
    }
    Ok(())
}
