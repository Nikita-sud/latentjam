// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Small pictures laid over the window by the system's compositor.
//!
//! The graphics driver of Apple's chips keeps a block of 110 MB and more in the program's name
//! for about a second after any work it is given, however small (measured on plain Metal,
//! 2026-12-14: a 4 KB copy, a cleared 256 px target, the Metal 4 path, any queue size). A window
//! that redraws itself twice a second to move a seek line therefore holds the block for as long
//! as music plays. A picture drawn by the processor and handed to a layer over the window costs
//! none of it: the compositor, another process, puts it on screen.
//!
//! So what moves with the music can be drawn into a patch, and the window itself left alone.
//! The functions can be called from any thread; the work is done on the main thread, at once
//! when they are called there (so that a patch moves in the same turn as the frame that moved
//! its place), else as soon as the main thread is free.

use std::cell::RefCell;
use std::ffi::c_void;

use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, MainThreadMarker};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::window::{on_main, window_of};

/// A picture and where in the window it goes.
pub struct WindowPatch {
    /// The left edge, in points from the left of the window's content.
    pub x: f32,
    /// The top edge, in points from the top of the window's content.
    pub y: f32,
    /// The width on screen, in points.
    pub width: f32,
    /// The height on screen, in points.
    pub height: f32,
    /// The width of the picture, in pixels.
    pub pixel_width: u32,
    /// The height of the picture, in pixels.
    pub pixel_height: u32,
    /// The picture, top row first: red, green, blue, alpha, a byte each, the colours already
    /// multiplied by the alpha; `pixel_width * pixel_height * 4` bytes. The numbers mean what
    /// they mean in the window's own drawing.
    pub rgba: Vec<u8>,
    /// Whether the patch lies under the window's own drawing, to be seen only where that
    /// drawing leaves a hole (alpha 0): then what the window draws later over the place, a menu
    /// or a hint, covers the patch by itself. Otherwise the patch lies over everything.
    pub under: bool,
}

/// Lays `patch` over the window, in place of the patch `slot` held before. A patch whose picture
/// is not of the size it states, or an id that is not one of the app's windows, does nothing.
/// See [`hide_window`](super::hide_window) for `raw_id`.
pub fn set_window_patch(raw_id: u64, slot: u32, patch: WindowPatch) {
    set_window_patch_if(raw_id, slot, patch, || true);
}

/// As [`set_window_patch`], but `still` is asked first, on the main thread, and the patch is laid
/// only if it answers true: a patch drawn on another thread can be overtaken there by a newer one
/// before the main thread gets to it.
pub fn set_window_patch_if(
    raw_id: u64,
    slot: u32,
    patch: WindowPatch,
    still: impl FnOnce() -> bool + Send + 'static,
) {
    if !fits(&patch) {
        return;
    }
    now_or_on_main(move |mtm| {
        if !still() {
            return;
        }
        let Some(window) = window_of(mtm, raw_id) else {
            return;
        };
        let Some(layer) = layer_of(mtm, &window, raw_id, slot) else {
            return;
        };
        // SAFETY: documented AppKit and QuartzCore calls with the types they take, on the main
        // thread; the bitmap copies the picture, and the layer keeps the image it is given.
        unsafe {
            let Some(image) = image_of(&patch) else {
                return;
            };
            let view: Option<Retained<AnyObject>> = msg_send![&*window, contentView];
            let Some(view) = view else {
                return;
            };
            let bounds: NSRect = msg_send![&*view, bounds];
            let flipped: bool = msg_send![&*view, isFlipped];
            let frame = frame_of(&patch, bounds.size.height, flipped);
            let scale = f64::from(patch.pixel_width) / f64::from(patch.width.max(1.0));
            without_animation(|| {
                let _: () = msg_send![&*layer, setZPosition: depth(patch.under)];
                let _: () = msg_send![&*layer, setFrame: frame];
                let _: () = msg_send![&*layer, setContentsScale: scale];
                let _: () = msg_send![&*layer, setContents: image.cast::<AnyObject>()];
                let _: () = msg_send![&*layer, setHidden: false];
            });
        }
    });
}

/// Takes the patch in `slot` off the window.
pub fn clear_window_patch(raw_id: u64, slot: u32) {
    now_or_on_main(move |_| {
        let layer = LAYERS.with(|l| {
            let l = l.borrow();
            l.iter()
                .find(|k| k.0 == raw_id && k.1 == slot)
                .map(|k| k.2.clone())
        });
        if let Some(layer) = layer {
            // SAFETY: plain CALayer setters on the main thread.
            unsafe {
                without_animation(|| {
                    let _: () = msg_send![&*layer, setHidden: true];
                    let _: () = msg_send![&*layer, setContents: std::ptr::null::<AnyObject>()];
                });
            }
        }
    });
}

/// Runs `work` now when this is the main thread, else on the main thread later.
fn now_or_on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    match MainThreadMarker::new() {
        Some(mtm) => work(mtm),
        None => on_main(work),
    }
}

fn fits(patch: &WindowPatch) -> bool {
    let bytes = patch.pixel_width as usize * patch.pixel_height as usize * 4;
    bytes > 0 && patch.rgba.len() == bytes && patch.width > 0.0 && patch.height > 0.0
}

/// Where the layer goes in its parent: a view that counts from the bottom needs the top edge
/// turned over.
fn frame_of(patch: &WindowPatch, view_height: f64, flipped: bool) -> NSRect {
    let (y, height) = (f64::from(patch.y), f64::from(patch.height));
    let y = if flipped { y } else { view_height - y - height };
    NSRect::new(
        NSPoint::new(f64::from(patch.x), y),
        NSSize::new(f64::from(patch.width), height),
    )
}

/// The window's own drawing is a layer beside the patch, at depth 0, under the same parent.
fn depth(under: bool) -> f64 {
    if under {
        -1000.0
    } else {
        1000.0
    }
}

thread_local! {
    /// The layers made so far, by window and slot; main thread only.
    static LAYERS: RefCell<Vec<(u64, u32, Retained<AnyObject>)>> = const { RefCell::new(Vec::new()) };
}

/// The layer of this slot, made and put over the window's content on first use.
fn layer_of(
    _mtm: MainThreadMarker,
    window: &Retained<AnyObject>,
    raw_id: u64,
    slot: u32,
) -> Option<Retained<AnyObject>> {
    let known = LAYERS.with(|l| {
        let l = l.borrow();
        l.iter()
            .find(|k| k.0 == raw_id && k.1 == slot)
            .map(|k| k.2.clone())
    });
    if known.is_some() {
        return known;
    }
    let class = AnyClass::get(c"CALayer")?;
    // SAFETY: `contentView`, `layer`, `new`, `addSublayer:` and the setters are documented calls
    // with the types they take, on the main thread.
    unsafe {
        let view: Option<Retained<AnyObject>> = msg_send![&**window, contentView];
        let parent: Option<Retained<AnyObject>> = msg_send![&*view?, layer];
        let parent = parent?;
        let layer: Retained<AnyObject> = msg_send![class, new];
        let _: () = msg_send![&*layer, setOpaque: false];
        let _: () = msg_send![&*parent, addSublayer: &*layer];
        LAYERS.with(|l| l.borrow_mut().push((raw_id, slot, layer.clone())));
        Some(layer)
    }
}

/// Runs `work` with the layers' own fades and slides turned off: a patch changes at once.
unsafe fn without_animation(work: impl FnOnce()) {
    let Some(class) = AnyClass::get(c"CATransaction") else {
        work();
        return;
    };
    let _: () = msg_send![class, begin];
    let _: () = msg_send![class, setDisableActions: true];
    work();
    let _: () = msg_send![class, commit];
}

/// Core Graphics' image, which the layer takes as its contents.
#[repr(C)]
struct CGImage {
    _private: [u8; 0],
}

// SAFETY: the type is only ever behind a pointer, and this is the encoding of `CGImageRef`.
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

/// The picture as an sRGB image: that is how the compositor reads the window's own drawing, so
/// the same numbers give the same colour in both (seen on a P3 screen, 2026-12-14: tagged with
/// the screen's own space the patch stood out from the bar around it; as sRGB it does not).
unsafe fn image_of(patch: &WindowPatch) -> Option<*const CGImage> {
    let class = AnyClass::get(c"NSBitmapImageRep")?;
    let (w, h) = (patch.pixel_width as isize, patch.pixel_height as isize);
    let space = NSString::from_str("NSDeviceRGBColorSpace");
    let rep: Option<Retained<AnyObject>> = msg_send![
        msg_send![class, alloc],
        initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
        pixelsWide: w,
        pixelsHigh: h,
        bitsPerSample: 8_isize,
        samplesPerPixel: 4_isize,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: &*space,
        bytesPerRow: w * 4,
        bitsPerPixel: 32_isize,
    ];
    let rep = rep?;
    let data: *mut u8 = msg_send![&*rep, bitmapData];
    let stride: isize = msg_send![&*rep, bytesPerRow];
    if data.is_null() || stride < w * 4 {
        return None;
    }
    let row = patch.pixel_width as usize * 4;
    for (i, line) in patch.rgba.chunks_exact(row).enumerate() {
        std::ptr::copy_nonoverlapping(line.as_ptr(), data.add(i * stride as usize), row);
    }
    let srgb: Option<Retained<AnyObject>> = match AnyClass::get(c"NSColorSpace") {
        Some(class) => msg_send![class, sRGBColorSpace],
        None => None,
    };
    let tagged: Option<Retained<AnyObject>> = match &srgb {
        Some(s) => msg_send![&*rep, bitmapImageRepByRetaggingWithColorSpace: &**s],
        None => None,
    };
    let rep = tagged.unwrap_or(rep);
    let image: *const CGImage = msg_send![&*rep, CGImage];
    // The image belongs to the bitmap, which lives until the pool of this turn of the run loop
    // is emptied; the layer retains it when it is given it, before that.
    let _keep: *const c_void = Retained::autorelease_ptr(rep).cast();
    (!image.is_null()).then_some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(pw: u32, ph: u32, bytes: usize) -> WindowPatch {
        WindowPatch {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 30.0,
            pixel_width: pw,
            pixel_height: ph,
            rgba: vec![0; bytes],
            under: false,
        }
    }

    #[test]
    fn a_patch_must_hold_the_picture_it_states() {
        assert!(fits(&patch(200, 60, 200 * 60 * 4)));
        assert!(!fits(&patch(200, 60, 200 * 60 * 4 - 1)));
        assert!(!fits(&patch(0, 60, 0)));
        let mut flat = patch(2, 2, 16);
        flat.height = 0.0;
        assert!(!fits(&flat));
    }

    #[test]
    fn a_patch_goes_under_or_over_the_window_drawing() {
        assert!(depth(true) < 0.0 && depth(false) > 0.0);
    }

    #[test]
    fn the_top_edge_is_turned_over_for_a_view_that_counts_from_the_bottom() {
        let p = patch(200, 60, 200 * 60 * 4);
        let down = frame_of(&p, 600.0, true);
        assert_eq!((down.origin.x, down.origin.y), (10.0, 20.0));
        assert_eq!((down.size.width, down.size.height), (100.0, 30.0));
        let up = frame_of(&p, 600.0, false);
        assert_eq!(up.origin.y, 550.0);
    }
}
