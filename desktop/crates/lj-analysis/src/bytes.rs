// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Read-only bytes that parsed assets read in place, shared rather than copied: the knowledge
//! pack is read by two parsers (its records and its descriptors), and an asset may be a buffer
//! read into memory or a file the caller mapped (`lj_platform::mapped`), whose pages the system
//! can drop and read again instead of the program holding a copy.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

/// Bytes shared by every clone; never written.
#[derive(Clone)]
pub struct SharedBytes(Arc<dyn AsRef<[u8]> + Send + Sync>);

impl SharedBytes {
    /// Any owner of bytes: a vector, a mapped file.
    pub fn new(bytes: impl AsRef<[u8]> + Send + Sync + 'static) -> SharedBytes {
        SharedBytes(Arc::new(bytes))
    }

    /// Whether `self` and `other` are the same bytes (not a copy).
    pub fn same(&self, other: &SharedBytes) -> bool {
        std::ptr::eq(self.as_ptr(), other.as_ptr()) && self.len() == other.len()
    }
}

impl Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        (*self.0).as_ref()
    }
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl From<Vec<u8>> for SharedBytes {
    fn from(v: Vec<u8>) -> SharedBytes {
        SharedBytes::new(v)
    }
}

impl fmt::Debug for SharedBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SharedBytes({} bytes)", self.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_the_bytes() {
        let a = SharedBytes::from(vec![1u8, 2, 3]);
        let b = a.clone();
        assert!(a.same(&b));
        assert_eq!(&b[..], &[1, 2, 3]);
        assert!(!a.same(&SharedBytes::from(vec![1u8, 2, 3])));
    }
}
