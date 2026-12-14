// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CrashHarness.kt (FlippingFile), and the `TargetFile by delegate` /
// `RecoveryDirectory by delegate` objects of the tests
//
// Kotlin overrides one member of a delegating object; here a wrapper takes a closure per member
// it changes and forwards the rest.

use std::cell::Cell;
use std::io;

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{RecoveryDirectory, TargetFile};

type WriteHook<'a> = Box<dyn Fn(&dyn TargetFile, u64, &[u8]) -> io::Result<()> + 'a>;
type FileHook<'a> = Box<dyn Fn(&dyn TargetFile) -> io::Result<()> + 'a>;
type LenHook<'a> = Box<dyn Fn(&dyn TargetFile) -> u64 + 'a>;

/// A [`TargetFile`] that forwards to `inner`, except for the members given a hook.
pub struct HookedFile<'a> {
    inner: Box<dyn TargetFile + 'a>,
    write: Option<WriteHook<'a>>,
    force: Option<FileHook<'a>>,
    len: Option<LenHook<'a>>,
}

impl<'a> HookedFile<'a> {
    pub fn new(inner: impl TargetFile + 'a) -> HookedFile<'a> {
        HookedFile::boxed(Box::new(inner))
    }

    pub fn boxed(inner: Box<dyn TargetFile + 'a>) -> HookedFile<'a> {
        HookedFile {
            inner,
            write: None,
            force: None,
            len: None,
        }
    }

    pub fn on_write(
        mut self,
        f: impl Fn(&dyn TargetFile, u64, &[u8]) -> io::Result<()> + 'a,
    ) -> Self {
        self.write = Some(Box::new(f));
        self
    }

    pub fn on_force(mut self, f: impl Fn(&dyn TargetFile) -> io::Result<()> + 'a) -> Self {
        self.force = Some(Box::new(f));
        self
    }

    pub fn on_len(mut self, f: impl Fn(&dyn TargetFile) -> u64 + 'a) -> Self {
        self.len = Some(Box::new(f));
        self
    }
}

impl RandomAccessSource for HookedFile<'_> {
    fn len(&self) -> u64 {
        match &self.len {
            Some(f) => f(&*self.inner),
            None => self.inner.len(),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_at(offset, buf)
    }
}

impl TargetFile for HookedFile<'_> {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        match &self.write {
            Some(f) => f(&*self.inner, offset, bytes),
            None => self.inner.write_at(offset, bytes),
        }
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.inner.set_len(length)
    }

    fn force(&self) -> io::Result<()> {
        match &self.force {
            Some(f) => f(&*self.inner),
            None => self.inner.force(),
        }
    }
}

type CreateHook<'a> =
    Box<dyn Fn(&dyn RecoveryDirectory, &str) -> io::Result<Box<dyn TargetFile>> + 'a>;
type OpenHook<'a> =
    Box<dyn Fn(&dyn RecoveryDirectory, &str) -> io::Result<Option<Box<dyn TargetFile>>> + 'a>;
type DeleteHook<'a> = Box<dyn Fn(&dyn RecoveryDirectory, &str) -> io::Result<()> + 'a>;
type NamesHook<'a> = Box<dyn Fn(&dyn RecoveryDirectory) -> io::Result<Vec<String>> + 'a>;
type SyncHook<'a> = Box<dyn Fn(&dyn RecoveryDirectory) -> io::Result<()> + 'a>;

/// A [`RecoveryDirectory`] that forwards to `inner`, except for the members given a hook.
pub struct HookedDirectory<'a> {
    inner: &'a dyn RecoveryDirectory,
    create: Option<CreateHook<'a>>,
    open: Option<OpenHook<'a>>,
    delete: Option<DeleteHook<'a>>,
    names: Option<NamesHook<'a>>,
    sync: Option<SyncHook<'a>>,
}

impl<'a> HookedDirectory<'a> {
    pub fn new(inner: &'a dyn RecoveryDirectory) -> HookedDirectory<'a> {
        HookedDirectory {
            inner,
            create: None,
            open: None,
            delete: None,
            names: None,
            sync: None,
        }
    }

    pub fn on_create(
        mut self,
        f: impl Fn(&dyn RecoveryDirectory, &str) -> io::Result<Box<dyn TargetFile>> + 'a,
    ) -> Self {
        self.create = Some(Box::new(f));
        self
    }

    pub fn on_open(
        mut self,
        f: impl Fn(&dyn RecoveryDirectory, &str) -> io::Result<Option<Box<dyn TargetFile>>> + 'a,
    ) -> Self {
        self.open = Some(Box::new(f));
        self
    }

    pub fn on_delete(
        mut self,
        f: impl Fn(&dyn RecoveryDirectory, &str) -> io::Result<()> + 'a,
    ) -> Self {
        self.delete = Some(Box::new(f));
        self
    }

    pub fn on_names(
        mut self,
        f: impl Fn(&dyn RecoveryDirectory) -> io::Result<Vec<String>> + 'a,
    ) -> Self {
        self.names = Some(Box::new(f));
        self
    }

    pub fn on_sync(mut self, f: impl Fn(&dyn RecoveryDirectory) -> io::Result<()> + 'a) -> Self {
        self.sync = Some(Box::new(f));
        self
    }
}

impl RecoveryDirectory for HookedDirectory<'_> {
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>> {
        match &self.create {
            Some(f) => f(self.inner, name),
            None => self.inner.create(name),
        }
    }

    fn open(&self, name: &str) -> io::Result<Option<Box<dyn TargetFile>>> {
        match &self.open {
            Some(f) => f(self.inner, name),
            None => self.inner.open(name),
        }
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        match &self.delete {
            Some(f) => f(self.inner, name),
            None => self.inner.delete(name),
        }
    }

    fn names(&self) -> io::Result<Vec<String>> {
        match &self.names {
            Some(f) => f(self.inner),
            None => self.inner.names(),
        }
    }

    fn sync(&self) -> io::Result<()> {
        match &self.sync {
            Some(f) => f(self.inner),
            None => self.inner.sync(),
        }
    }

    fn free_bytes(&self) -> i64 {
        self.inner.free_bytes()
    }
}

/// Kotlin's `FlippingFile`: flips the high bit of the first byte written, a write that does not
/// read back. Not the low bit, which turns the fixtures' first new byte back into the old one
/// ('N' and 'O' in "Old" to "New").
pub struct FlippingFile<'a> {
    delegate: Box<dyn TargetFile + 'a>,
    flipped: Cell<bool>,
}

pub const MASK: u8 = 0x80;

impl<'a> FlippingFile<'a> {
    pub fn new(delegate: impl TargetFile + 'a) -> FlippingFile<'a> {
        FlippingFile {
            delegate: Box::new(delegate),
            flipped: Cell::new(false),
        }
    }
}

impl RandomAccessSource for FlippingFile<'_> {
    fn len(&self) -> u64 {
        self.delegate.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.delegate.read_at(offset, buf)
    }
}

impl TargetFile for FlippingFile<'_> {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let mut copy = bytes.to_vec();
        if !self.flipped.get() && !copy.is_empty() {
            copy[0] ^= MASK;
            self.flipped.set(true);
        }
        self.delegate.write_at(offset, &copy)
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.delegate.set_len(length)
    }

    fn force(&self) -> io::Result<()> {
        self.delegate.force()
    }
}
