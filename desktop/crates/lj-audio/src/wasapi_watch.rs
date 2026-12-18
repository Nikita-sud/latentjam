// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Windows' notice of endpoint changes: an `IMMNotificationClient` registered with the endpoint
//! enumerator moves the device-list count on when an output is added, removed, enabled,
//! disabled, unplugged or made the default. The registration lives on a thread of its own in the
//! multithreaded apartment, which then waits for nothing (parked) for the life of the process:
//! Windows calls the client from its own threads, and only when something changed.

use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

#[implement(IMMNotificationClient)]
struct Watch;

impl IMMNotificationClient_Impl for Watch_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        crate::device_watch::bump();
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        crate::device_watch::bump();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        crate::device_watch::bump();
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
        if flow == eRender {
            crate::device_watch::bump();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        // Fires for volume and many other properties: not a change of the list.
        Ok(())
    }
}

fn register() -> Result<(IMMDeviceEnumerator, IMMNotificationClient)> {
    // SAFETY: plain COM calls on this thread, which initialises its own apartment first.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IMMNotificationClient = Watch.into();
        enumerator.RegisterEndpointNotificationCallback(&client)?;
        Ok((enumerator, client))
    }
}

pub(crate) fn watch_devices() -> bool {
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let spawned = std::thread::Builder::new()
        .name("audio-device-watch".into())
        .spawn(move || match register() {
            Ok(registered) => {
                let _ = tx.send(true);
                // Kept registered for the life of the process; the thread costs nothing parked.
                let _keep = registered;
                loop {
                    std::thread::park();
                }
            }
            Err(e) => {
                eprintln!("[audio] no notice of device changes: {e}");
                let _ = tx.send(false);
            }
        });
    spawned.is_ok() && rx.recv().unwrap_or(false)
}
