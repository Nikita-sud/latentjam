// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whether the computer has a real graphics card. Windows always offers a card made of software
//! ("Microsoft Basic Render Driver") beside the real ones; on a machine with no real card (a
//! virtual machine, a server, a broken driver) it is the only one, and a window drawn through it
//! starts slower and costs more memory and processor time than one drawn by the processor
//! directly. The window's code is told before it starts, so it can take the direct way.
//!
//! The list is the one the system keeps for DirectX (DXGI), the same list the window toolkit
//! reads. Reading it makes no graphics device and wakes no card.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::card_memory;

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
};

/// Microsoft's own cards are software; this pair is the Basic Render Driver.
const MICROSOFT: u32 = 0x1414;
const BASIC_RENDER_DRIVER: u32 = 0x8c;

/// One line of the system's list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Card {
    name: String,
    vendor: u32,
    device: u32,
    flags: u32,
}

impl Card {
    fn is_software(&self) -> bool {
        self.flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (self.vendor == MICROSOFT && self.device == BASIC_RENDER_DRIVER)
    }
}

/// `Some(true)` with at least one card that is not software, `Some(false)` with software ones
/// only, `None` when the list is empty: then nothing is known, and the caller changes nothing.
fn real_among(cards: &[Card]) -> Option<bool> {
    if cards.is_empty() {
        return None;
    }
    Some(cards.iter().any(|c| !c.is_software()))
}

/// The system's list of graphics cards; `None` when it could not be read to its end.
fn cards() -> Option<Vec<Card>> {
    // SAFETY: plain calls into the system's DXGI library. The factory and each adapter are
    // reference-counted objects the binding releases when they go out of scope; `GetDesc1`
    // returns its record by value.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut found = Vec::new();
        for index in 0.. {
            let adapter = match factory.EnumAdapters1(index) {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(_) => return None,
            };
            let desc = adapter.GetDesc1().ok()?;
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            found.push(Card {
                name: String::from_utf16_lossy(&desc.Description[..end]),
                vendor: desc.VendorId,
                device: desc.DeviceId,
                flags: desc.Flags,
            });
        }
        Some(found)
    }
}

/// Whether a real graphics card is there; `None` when that could not be found out.
pub fn real_graphics_card() -> Option<bool> {
    real_among(&cards()?)
}

/// A start that went by a remembered answer: the cache folder and the answer, until the system
/// has been asked again.
static REMEMBERED: Mutex<Option<(PathBuf, bool)>> = Mutex::new(None);

/// [`real_graphics_card`] without the wait: the answer of the last start, from a file in `cache`
/// (see `card_memory`). Follow it with [`ask_graphics_card_again`] once the window is up.
pub fn real_graphics_card_remembered(cache: &Path) -> Option<bool> {
    let start = card_memory::at_start(cache, real_graphics_card);
    if let (true, Some(answer)) = (start.remembered, start.answer) {
        *REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((cache.to_path_buf(), answer));
    }
    start.answer
}

/// Asks the system once more, on a thread of its own, when this start went by a remembered
/// answer, and keeps a changed answer for the next start. Once per run; later calls do nothing.
pub fn ask_graphics_card_again() {
    let Some((cache, remembered)) = REMEMBERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    // No thread, no second question: the remembered answer then stays for another start.
    let _ = std::thread::Builder::new()
        .name("graphics-card".into())
        .spawn(move || {
            card_memory::ask_again(&cache, remembered, real_graphics_card);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, vendor: u32, device: u32, flags: u32) -> Card {
        Card {
            name: name.into(),
            vendor,
            device,
            flags,
        }
    }

    #[test]
    fn software_cards_alone_are_no_real_card() {
        let basic = card("Microsoft Basic Render Driver", 0x1414, 0x8c, 2);
        assert_eq!(real_among(std::slice::from_ref(&basic)), Some(false));
        // The same driver from a system that forgot the flag is still known by its numbers.
        let unflagged = card("Microsoft Basic Render Driver", 0x1414, 0x8c, 0);
        assert_eq!(real_among(&[unflagged]), Some(false));
        let nvidia = card("NVIDIA GeForce RTX 4070", 0x10de, 0x2786, 0);
        assert_eq!(real_among(&[nvidia.clone(), basic.clone()]), Some(true));
        assert_eq!(real_among(&[basic, nvidia]), Some(true));
        let intel = card("Intel(R) UHD Graphics", 0x8086, 0x9a60, 0);
        assert_eq!(real_among(&[intel]), Some(true));
    }

    #[test]
    fn an_empty_list_says_nothing() {
        assert_eq!(real_among(&[]), None);
    }

    /// The real list of the machine the test runs on. A GitHub runner has no graphics card, which
    /// the window test's own log shows as well ("Microsoft Basic Render Driver"), so the answer
    /// there is known; elsewhere only that there is one.
    #[test]
    fn the_systems_list_is_read() {
        let started = std::time::Instant::now();
        let found = cards().expect("the system's list of graphics cards is read");
        let took = started.elapsed();
        println!("graphics cards, read in {took:?}: {found:#?}");
        assert!(
            !found.is_empty(),
            "Windows lists its software card at least"
        );
        assert!(
            found.iter().any(Card::is_software),
            "the Basic Render Driver is in every list: {found:#?}"
        );
        let answer = real_graphics_card();
        assert_eq!(answer, real_among(&found));
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            assert_eq!(answer, Some(false), "a runner with a card? {found:#?}");
        }
    }
}
