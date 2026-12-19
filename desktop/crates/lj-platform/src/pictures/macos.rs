// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system's ImageIO decodes the picture (its first image: a GIF's first frame, a HEIC's
//! primary image); Core Graphics draws it into RGBA of our own in sRGB. The size is read before
//! anything is drawn, so a picture past [`MAX_PIXELS`](super::MAX_PIXELS) is refused before its
//! pixels exist (ImageIO decodes when the image is drawn, not when it is made).

use std::ffi::c_void;

use super::{fits, Picture};

type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, length: isize) -> CFTypeRef;
    fn CFRelease(value: CFTypeRef);
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(data: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    fn CGImageSourceGetCount(source: CFTypeRef) -> usize;
    fn CGImageSourceCreateImageAtIndex(
        source: CFTypeRef,
        index: usize,
        options: CFTypeRef,
    ) -> CFTypeRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGColorSpaceCreateWithName(name: CFTypeRef) -> CFTypeRef;
    static kCGColorSpaceSRGB: CFTypeRef;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        bitmap_info: u32,
    ) -> CFTypeRef;
    fn CGContextDrawImage(context: CFTypeRef, rect: CGRect, image: CFTypeRef);
    fn CGContextRelease(context: CFTypeRef);
    fn CGColorSpaceRelease(space: CFTypeRef);
}

/// `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`: bytes R, G, B, A in memory.
const RGBA_PREMULTIPLIED: u32 = 1 | (4 << 12);

/// Releases a Core Foundation object when dropped.
struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the object was returned by a Create function and is released once.
            unsafe { CFRelease(self.0) }
        }
    }
}

pub fn decode(bytes: &[u8]) -> Option<Picture> {
    let length = isize::try_from(bytes.len()).ok()?;
    // SAFETY: the data object is a copy of `bytes` (so nothing the system keeps can point into
    // our slice), and our references to it, the source and the image are each checked for null
    // before use and released once. The context draws into `rgba`, which is exactly
    // `height` rows of `stride` bytes and outlives the context.
    unsafe {
        let data = Owned(CFDataCreate(std::ptr::null(), bytes.as_ptr(), length));
        if data.0.is_null() {
            return None;
        }
        let source = Owned(CGImageSourceCreateWithData(data.0, std::ptr::null()));
        if source.0.is_null() || CGImageSourceGetCount(source.0) == 0 {
            return None;
        }
        let image = Owned(CGImageSourceCreateImageAtIndex(
            source.0,
            0,
            std::ptr::null(),
        ));
        if image.0.is_null() {
            return None;
        }
        let (w, h) = (CGImageGetWidth(image.0), CGImageGetHeight(image.0));
        if !fits(w as u64, h as u64) {
            return None;
        }
        let stride = w.checked_mul(4)?;
        let mut rgba = vec![0u8; stride.checked_mul(h)?];
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if space.is_null() {
            return None;
        }
        let context = CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            w,
            h,
            8,
            stride,
            space,
            RGBA_PREMULTIPLIED,
        );
        CGColorSpaceRelease(space);
        if context.is_null() {
            return None;
        }
        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: w as f64,
                height: h as f64,
            },
        };
        CGContextDrawImage(context, rect, image.0);
        CGContextRelease(context);
        unpremultiply(&mut rgba);
        Some(Picture {
            width: u32::try_from(w).ok()?,
            height: u32::try_from(h).ok()?,
            rgba,
        })
    }
}

/// Core Graphics draws only premultiplied alpha; the covers' code takes it straight.
fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a == 0 || a == 255 {
            continue;
        }
        for c in &mut p[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
        }
    }
}
