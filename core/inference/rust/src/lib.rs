// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Synchronous CPU inference on the three bundled graphs. Input and output
//! buffers belong to the caller. Each handle owns its model and scratch space.
use lj_infer::{DType, Dim, Model, Options, OwnedSession, TensorView, ValueInfo};
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr, slice,
    sync::Mutex,
};

#[cfg(target_arch = "aarch64")]
mod smart;

const AUDIO: i32 = 1;
const TEXT: i32 = 2;
const HEAD: i32 = 3;
const SAMPLES: usize = 320_000;
const WIDTH: usize = 384;
const SCORES: usize = 27;
const MAX_TOKENS: usize = 48;
const MAX_ROWS: usize = 4096;
const MAX_BYTES: usize = 16 << 20;

struct Handle {
    kind: i32,
    session: Mutex<OwnedSession>,
}

fn guarded<T: Default>(f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_default()
}

// A zero in the schema denotes a dynamic axis, never a zero-length tensor.
fn matches_io(io: &ValueInfo, name: &str, dtype: DType, shape: &[usize]) -> bool {
    io.name == name
        && io.dtype == Some(dtype)
        && io.shape.as_deref().is_some_and(|actual| {
            actual.len() == shape.len()
                && actual.iter().zip(shape).all(|(dim, size)| match dim {
                    Dim::Fixed(n) => *size != 0 && n == size,
                    Dim::Dynamic(_) => *size == 0,
                })
        })
}

fn matches_model(model: &Model, kind: i32) -> bool {
    let inputs = model.inputs();
    let outputs = model.outputs();
    let [out] = outputs.as_slice() else {
        return false;
    };
    match (kind, inputs.as_slice()) {
        (AUDIO, [wave]) => {
            matches_io(wave, "waveform", DType::F32, &[1, SAMPLES])
                && matches_io(out, "embedding", DType::F32, &[1, WIDTH])
        }
        (TEXT, [_, _, _]) => {
            ["input_ids", "attention_mask", "token_type_ids"]
                .iter()
                .all(|name| {
                    inputs
                        .iter()
                        .any(|io| matches_io(io, name, DType::I64, &[0, 0]))
                })
                && matches_io(out, "last_hidden_state", DType::F32, &[0, 0, WIDTH])
        }
        (HEAD, [e]) => {
            matches_io(e, "embedding", DType::F32, &[0, WIDTH])
                && matches_io(out, "semantic_scores", DType::F32, &[0, SCORES])
        }
        _ => false,
    }
}

/// # Safety
/// Supply a trusted bundled model of len readable bytes for the duration of this
/// call. On success the handle owns all state independently of the asset bytes.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_open(bytes: *const u8, len: usize, kind: i32) -> *mut c_void {
    unsafe { open(bytes, len, kind, 1) }
}

/// # Safety
/// Supply a readable, trusted audio graph as for lj_infer_open. A helper
/// thread joins the caller for parallel operations. It parks between
/// operators, stays with this handle and joins on close.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_open_audio_parallel(bytes: *const u8, len: usize) -> *mut c_void {
    unsafe { open(bytes, len, AUDIO, 2) }
}

unsafe fn open(bytes: *const u8, len: usize, kind: i32, threads: usize) -> *mut c_void {
    guarded(|| {
        if bytes.is_null()
            || !(1..=MAX_BYTES).contains(&len)
            || !matches!(kind, AUDIO | TEXT | HEAD)
        {
            return ptr::null_mut();
        }
        // SAFETY: caller guarantees the byte range, bounded above.
        let data = unsafe { slice::from_raw_parts(bytes, len) };
        let Ok(model) = Model::from_bytes(data) else {
            return ptr::null_mut();
        };
        if !matches_model(&model, kind) {
            return ptr::null_mut();
        }
        Box::into_raw(Box::new(Handle {
            kind,
            session: Mutex::new(OwnedSession::new(model, Options { threads })),
        }))
        .cast()
    })
}

/// All callers bound input_len and the shape product before entering.
unsafe fn run<T>(
    raw: *mut c_void,
    kind: i32,
    input: *const T,
    input_len: usize,
    target: (*mut f32, &str, &[usize]),
    invoke: impl FnOnce(&mut OwnedSession, &[T]) -> Option<lj_infer::Outputs>,
) -> bool {
    let (output, name, shape) = target;
    let state = raw.cast::<Handle>();
    if state.is_null()
        || !state.is_aligned()
        || input.is_null()
        || !input.is_aligned()
        || output.is_null()
        || !output.is_aligned()
    {
        return false;
    }
    // SAFETY: The caller defers close until all runs have returned.
    let handle = unsafe { &*state };
    if handle.kind != kind {
        return false;
    }
    let Ok(mut session) = handle.session.lock() else {
        return false;
    };
    // SAFETY: the public ABI requires a complete, readable input buffer.
    let data = unsafe { slice::from_raw_parts(input, input_len) };
    let Some(outputs) = invoke(&mut session, data) else {
        return false;
    };
    let [(label, tensor)] = outputs.as_slice() else {
        return false;
    };
    if label != name || tensor.shape != shape {
        return false;
    }
    let Some(values) = tensor.as_f32() else {
        return false;
    };
    if values.len() != shape.iter().product::<usize>() || !values.iter().all(|x| x.is_finite()) {
        return false;
    }
    // SAFETY: the caller supplies the full destination. The private result
    // does not alias it. Output is written only after every check succeeded.
    unsafe { ptr::copy_nonoverlapping(values.as_ptr(), output, values.len()) };
    true
}

/// # Safety
/// A live handle, 320000 readable and 384 writable disjoint floats.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_audio(
    handle: *mut c_void,
    input: *const f32,
    output: *mut f32,
) -> bool {
    unsafe { audio(handle, input, output, false) }
}

/// Run a single window on the caller even on a parallel-capable handle.
/// # Safety
/// Same handle lifetime and disjoint buffer contracts as lj_infer_audio.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_audio_serial(
    handle: *mut c_void,
    input: *const f32,
    output: *mut f32,
) -> bool {
    unsafe { audio(handle, input, output, true) }
}

unsafe fn audio(
    handle: *mut c_void,
    input: *const f32,
    output: *mut f32,
    caller_only: bool,
) -> bool {
    guarded(|| unsafe {
        run(
            handle,
            AUDIO,
            input,
            SAMPLES,
            (output, "embedding", &[1, WIDTH]),
            |s, wave| {
                if !wave.iter().all(|x| x.is_finite()) {
                    return None;
                }
                s.run_with_pacing(
                    &[("waveform", TensorView::f32(&[1, SAMPLES], wave))],
                    caller_only,
                )
                .ok()
            },
        )
    })
}

/// # Safety
/// A live handle and disjoint buffers of count readable i64 token IDs and
/// count * 384 writable floats. All tokens participate in attention.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_text(
    handle: *mut c_void,
    ids: *const i64,
    count: usize,
    tokens: *mut f32,
) -> bool {
    if !(1..=MAX_TOKENS).contains(&count) {
        return false;
    }
    guarded(|| unsafe {
        run(
            handle,
            TEXT,
            ids,
            count,
            (tokens, "last_hidden_state", &[1, count, WIDTH]),
            |s, ids| {
                if ids.iter().any(|&id| id < 0 || id > i32::MAX as i64) {
                    return None;
                }
                let shape = [1, count];
                s.run(&[
                    ("input_ids", TensorView::i64(&shape, ids)),
                    (
                        "attention_mask",
                        TensorView::i64(&shape, &[1; MAX_TOKENS][..count]),
                    ),
                    (
                        "token_type_ids",
                        TensorView::i64(&shape, &[0; MAX_TOKENS][..count]),
                    ),
                ])
                .ok()
            },
        )
    })
}

/// # Safety
/// A live handle, rows * 384 readable and rows * 27 writable disjoint floats.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_semantic(
    handle: *mut c_void,
    input: *const f32,
    rows: usize,
    output: *mut f32,
) -> bool {
    if !(1..=MAX_ROWS).contains(&rows) {
        return false;
    }
    guarded(|| unsafe {
        run(
            handle,
            HEAD,
            input,
            rows * WIDTH,
            (output, "semantic_scores", &[rows, SCORES]),
            |s, embeddings| {
                if !embeddings.iter().all(|x| x.is_finite()) {
                    return None;
                }
                s.run(&[("embedding", TensorView::f32(&[rows, WIDTH], embeddings))])
                    .ok()
            },
        )
    })
}

/// # Safety
/// Supply null or a live handle returned by open, exactly once and after
/// all run calls have finished. Never reuse a closed handle.
#[no_mangle]
pub unsafe extern "C" fn lj_infer_close(handle: *mut c_void) {
    guarded(|| {
        if !handle.is_null() {
            // SAFETY: ownership of this Box returns from the caller exactly once.
            unsafe { drop(Box::from_raw(handle.cast::<Handle>())) }
        }
    });
}
