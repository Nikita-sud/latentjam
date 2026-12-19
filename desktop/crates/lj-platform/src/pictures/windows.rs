// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system's Windows Imaging Component decodes the picture: its first frame, converted to
//! 32-bit RGBA with straight alpha (a GIF's first image then placed on its logical screen, which
//! WIC leaves to the caller). WIC has BMP and GIF always; WebP and HEIC only when their
//! codecs are installed, else the decoder is not found and the picture is `None`. The size is
//! read before the pixels are asked for: a picture past [`MAX_SOURCE_EDGE`](super::MAX_SOURCE_EDGE)
//! is refused, and one larger than [`MAX_EDGE`](super::MAX_EDGE) is read through WIC's scaler at
//! that size, which asks the decoder for its pixels a few rows at a time (a JPEG's at a reduced
//! size where the codec can), so the full-size pixels never exist here.

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapSource, IWICImagingFactory,
    IWICPalette, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows_core::Interface as _;

use super::{fits, scaled_size, Picture};

/// Ends this thread's use of COM when it was this call that began it.
struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with the successful CoInitializeEx on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

pub fn decode(bytes: &[u8]) -> Option<Picture> {
    let picture = decode_first_frame(bytes)?;
    // WIC gives a GIF's first image at its own size; the picture is the GIF's logical screen,
    // with the image at its place in it (as the phone and the other systems show it). A first
    // image scaled down (larger than MAX_EDGE) is shown alone, filling the picture.
    match super::gif::layout(bytes) {
        Some(layout)
            if (layout.image_width, layout.image_height) == (picture.width, picture.height)
                && (layout.width, layout.height) != (picture.width, picture.height) =>
        {
            super::gif::place(&layout, &picture.rgba)
        }
        _ => Some(picture),
    }
}

fn decode_first_frame(bytes: &[u8]) -> Option<Picture> {
    // A thread already in an apartment of the other kind (RPC_E_CHANGED_MODE) can still make
    // WIC's objects, which work in either; only a successful call is paired with an uninit.
    // SAFETY: no pointers are passed; the result is checked.
    let began = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let _apartment = Apartment(began);
    // SAFETY: the system's own objects, made, used and released within this call on this thread.
    // The stream reads `bytes` in place and is dropped (with the decoder and frame reading
    // through it) before this function returns; `rgba` is exactly `height` rows of `stride`.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut sw, mut sh) = (0u32, 0u32);
        frame.GetSize(&mut sw, &mut sh).ok()?;
        let (w, h) = scaled_size(sw.into(), sh.into())?;
        if !fits(w.into(), h.into()) {
            return None;
        }
        let source: IWICBitmapSource = if (w, h) == (sw, sh) {
            frame.cast().ok()?
        } else {
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, w, h, WICBitmapInterpolationModeFant)
                .ok()?;
            scaler.cast().ok()?
        };
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let stride = w.checked_mul(4)?;
        let mut rgba = vec![0u8; (stride as usize).checked_mul(h as usize)?];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .ok()?;
        Some(Picture {
            width: w,
            height: h,
            rgba,
        })
    }
}
