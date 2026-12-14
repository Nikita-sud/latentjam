// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FaultFiles.kt
//
// An in-memory file system for crash testing.
//
// Model:
// - Every file has durable bytes (what storage holds) and current bytes (what reads see).
// - `force()` makes current durable.
// - Directory entries created or deleted since the last `sync()` are not durable.
// - `set_crash_at(n)` loses power (a `PowerLoss` panic) at the Nth mutating operation.
// - `power_loss(keep)` keeps, per file, the first `keep` bytes of its unforced writes in order (a
//   torn write at any byte); `power_loss_select` and `power_loss_subset(seed)` keep an arbitrary
//   subset of the unforced changes, in or out of order.
// - `process_death` instead keeps everything visible and unforced, as a killed process leaves it.
// - Track files (made with `put`) are always durable entries; store files live in `directory`.
//
// Kotlin's `Random(seed: Long)` is the facts group's port of Kotlin's XorWow (`KtRandom`), which
// takes an Int seed. For a seed in 0 until 2^31 Kotlin's Long and Int constructors seed XorWow
// identically, so the draws are Kotlin's; a seed outside that range is refused.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::rc::Rc;

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{storage_full, AtomicReplacer, RecoveryDirectory, TargetFile};

use super::facts::KtRandom;
use super::power_loss::lose_power;

enum Change {
    Write(u64, Vec<u8>),
    Length(u64),
}

struct Node {
    durable: Vec<u8>,
    current: Vec<u8>,
    pending: Vec<Change>,
}

type NodeRef = Rc<RefCell<Node>>;

fn node(bytes: Vec<u8>) -> NodeRef {
    Rc::new(RefCell::new(Node {
        current: bytes.clone(),
        durable: bytes,
        pending: Vec::new(),
    }))
}

/// Kotlin's `LinkedHashMap<String, Node>`: insertion order, and a put over an existing key keeps
/// that key's place.
#[derive(Clone, Default)]
struct Entries(Vec<(String, NodeRef)>);

impl Entries {
    fn get(&self, name: &str) -> Option<NodeRef> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }

    fn put(&mut self, name: &str, value: NodeRef) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = value,
            None => self.0.push((name.to_string(), value)),
        }
    }

    fn remove(&mut self, name: &str) -> Option<NodeRef> {
        let at = self.0.iter().position(|(n, _)| n == name)?;
        Some(self.0.remove(at).1)
    }

    fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(n, _)| n.clone()).collect()
    }
}

struct Inner {
    tracks: Entries,
    store: Entries,
    synced_store: Entries,
    store_capacity: i64,
    crash_at: i32,
    operations: i32,
    reported_free: Option<i64>,
    crash_at_track_write: i32,
    track_writes: i32,
}

impl Inner {
    fn store_size(&self) -> i64 {
        self.store
            .0
            .iter()
            .map(|(_, n)| n.borrow().current.len() as i64)
            .sum()
    }

    fn reset_counters(&mut self) {
        self.crash_at = 0;
        self.operations = 0;
        self.crash_at_track_write = 0;
        self.track_writes = 0;
    }
}

type Shared = Rc<RefCell<Inner>>;

/// One mutating operation; the power goes at the `crash_at`th.
fn tick(inner: &Shared) {
    let crash = {
        let mut i = inner.borrow_mut();
        i.operations += 1;
        i.operations == i.crash_at
    };
    if crash {
        lose_power();
    }
}

fn splice(data: &[u8], offset: u64, chunk: &[u8]) -> Vec<u8> {
    let offset = offset as usize;
    let end = offset + chunk.len();
    let mut out = data.to_vec();
    if end > out.len() {
        out.resize(end, 0);
    }
    out[offset..end].copy_from_slice(chunk);
    out
}

fn resized(data: &[u8], length: u64) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(length as usize, 0);
    out
}

pub struct FaultFiles {
    inner: Shared,
    pub directory: FaultDirectory,
}

impl Default for FaultFiles {
    fn default() -> Self {
        FaultFiles::new()
    }
}

impl FaultFiles {
    pub fn new() -> FaultFiles {
        FaultFiles::with_capacity(i64::MAX)
    }

    pub fn with_capacity(store_capacity: i64) -> FaultFiles {
        FaultFiles::over(Rc::new(RefCell::new(Inner {
            tracks: Entries::default(),
            store: Entries::default(),
            synced_store: Entries::default(),
            store_capacity,
            crash_at: 0,
            operations: 0,
            reported_free: None,
            crash_at_track_write: 0,
            track_writes: 0,
        })))
    }

    fn over(inner: Shared) -> FaultFiles {
        FaultFiles {
            directory: FaultDirectory {
                inner: inner.clone(),
            },
            inner,
        }
    }

    pub fn set_store_capacity(&self, capacity: i64) {
        self.inner.borrow_mut().store_capacity = capacity;
    }

    /// 0 = never.
    pub fn set_crash_at(&self, n: i32) {
        self.inner.borrow_mut().crash_at = n;
    }

    pub fn operations(&self) -> i32 {
        self.inner.borrow().operations
    }

    /// When set, the store reports this much free space whatever it holds (a store that lies).
    pub fn set_reported_free(&self, free: Option<i64>) {
        self.inner.borrow_mut().reported_free = free;
    }

    /// 0 = never. Power is lost right after the Nth write to any track (that write done, unforced).
    pub fn set_crash_at_track_write(&self, n: i32) {
        self.inner.borrow_mut().crash_at_track_write = n;
    }

    pub fn put(&self, name: &str, bytes: &[u8]) {
        self.inner
            .borrow_mut()
            .tracks
            .put(name, node(bytes.to_vec()));
    }

    pub fn track(&self, name: &str) -> NodeFile {
        let node = self
            .inner
            .borrow()
            .tracks
            .get(name)
            .unwrap_or_else(|| panic!("no track {name}"));
        NodeFile {
            inner: self.inner.clone(),
            node,
            store: false,
        }
    }

    pub fn track_bytes(&self, name: &str) -> Vec<u8> {
        let node = self.inner.borrow().tracks.get(name).expect("track");
        let bytes = node.borrow().current.clone();
        bytes
    }

    pub fn store_names(&self) -> BTreeSet<String> {
        self.inner.borrow().store.keys().into_iter().collect()
    }

    /// Bytes written since the last force, across all files: the range of useful `keep` values.
    pub fn pending_bytes(&self) -> i64 {
        let inner = self.inner.borrow();
        inner
            .tracks
            .0
            .iter()
            .chain(inner.store.0.iter())
            .map(|(_, n)| {
                n.borrow()
                    .pending
                    .iter()
                    .map(|c| match c {
                        Change::Write(_, b) => b.len() as i64,
                        Change::Length(_) => 0,
                    })
                    .sum::<i64>()
            })
            .sum()
    }

    /// Rebuilds what storage holds after a power loss. `landed` gives, per file, the bytes that
    /// survived; the store falls back to its last synced directory listing.
    fn lose(&self, mut landed: impl FnMut(&str, &Node) -> Vec<u8>) {
        let files: Vec<(String, NodeRef)> = {
            let mut inner = self.inner.borrow_mut();
            inner.store = inner.synced_store.clone();
            inner
                .tracks
                .0
                .iter()
                .chain(inner.store.0.iter())
                .cloned()
                .collect()
        };
        for (name, n) in files {
            let data = landed(&name, &n.borrow());
            let mut n = n.borrow_mut();
            n.current = data.clone();
            n.durable = data;
            n.pending.clear();
        }
        self.inner.borrow_mut().reset_counters();
    }

    /// The process is killed but the machine keeps running: every write and directory change so
    /// far stays visible and unforced, so a later power loss can still drop it. Only the crash
    /// counters reset.
    pub fn process_death(&self) {
        self.inner.borrow_mut().reset_counters();
    }

    /// An independent copy of everything: both views of every file, the pending changes, the
    /// synced listing and the counters.
    pub fn copy(&self) -> FaultFiles {
        let inner = self.inner.borrow();
        let mut copies: HashMap<*const RefCell<Node>, NodeRef> = HashMap::new();
        let mut copied = |n: &NodeRef| -> NodeRef {
            copies
                .entry(Rc::as_ptr(n))
                .or_insert_with(|| {
                    let n = n.borrow();
                    Rc::new(RefCell::new(Node {
                        durable: n.durable.clone(),
                        current: n.current.clone(),
                        pending: n
                            .pending
                            .iter()
                            .map(|c| match c {
                                Change::Write(o, b) => Change::Write(*o, b.clone()),
                                Change::Length(l) => Change::Length(*l),
                            })
                            .collect(),
                    }))
                })
                .clone()
        };
        let mut map =
            |e: &Entries| Entries(e.0.iter().map(|(k, v)| (k.clone(), copied(v))).collect());
        let tracks = map(&inner.tracks);
        let store = map(&inner.store);
        let synced_store = map(&inner.synced_store);
        FaultFiles::over(Rc::new(RefCell::new(Inner {
            tracks,
            store,
            synced_store,
            store_capacity: inner.store_capacity,
            crash_at: inner.crash_at,
            operations: inner.operations,
            reported_free: inner.reported_free,
            crash_at_track_write: inner.crash_at_track_write,
            track_writes: inner.track_writes,
        })))
    }

    /// A power loss where each file keeps its durable bytes plus, in order, the unforced changes
    /// that fit in the first `keep` bytes of its pending writes: a torn write at any byte. A length
    /// change lands when every write before it landed whole; nothing after a torn write lands.
    pub fn power_loss(&self, keep: i64) {
        self.lose(|_, n| {
            let mut budget = keep;
            let mut data = n.durable.clone();
            for change in &n.pending {
                match change {
                    Change::Write(offset, bytes) => {
                        let k = budget.min(bytes.len() as i64) as usize;
                        if k > 0 {
                            data = splice(&data, *offset, &bytes[..k]);
                        }
                        budget -= k as i64;
                        if k < bytes.len() {
                            break;
                        }
                    }
                    Change::Length(length) => data = resized(&data, *length),
                }
            }
            data
        });
    }

    /// A power loss where storage keeps an arbitrary subset of each file's unforced changes.
    /// `select` is asked once per pending change, with the file's name and the change's index among
    /// that file's changes since its last force.
    pub fn power_loss_select(&self, mut select: impl FnMut(&str, usize) -> bool) {
        self.lose(|name, n| {
            let mut data = n.durable.clone();
            for (index, change) in n.pending.iter().enumerate() {
                if !select(name, index) {
                    continue;
                }
                data = match change {
                    Change::Write(offset, bytes) => splice(&data, *offset, bytes),
                    Change::Length(length) => resized(&data, *length),
                };
            }
            data
        });
    }

    /// A seed-determined subset: each pending change lands with probability 1/2, and a landed write
    /// is torn to a random prefix one time in four. The same seed always gives the same outcome.
    pub fn power_loss_subset(&self, seed: i64) {
        assert!(
            (0..=i64::from(i32::MAX)).contains(&seed),
            "seed {seed}: the Int-seeded KtRandom equals Kotlin's Random(Long) only in 0 until 2^31"
        );
        let mut random = KtRandom::new(seed as i32);
        self.lose(|_, n| {
            let mut data = n.durable.clone();
            for change in &n.pending {
                // Kotlin's nextBoolean() is nextBits(1) != 0, which nextInt(2) is for a power of two.
                if random.next_int_until(2) != 0 {
                    continue;
                }
                data = match change {
                    Change::Write(offset, bytes) => {
                        let k = if random.next_int_until(4) == 0 {
                            random.next_int_until(bytes.len() as i32 + 1) as usize
                        } else {
                            bytes.len()
                        };
                        splice(&data, *offset, &bytes[..k])
                    }
                    Change::Length(length) => resized(&data, *length),
                };
            }
            data
        });
    }

    /// An [`AtomicReplacer`] renaming a store file over a track in one durable step, as iOS does.
    pub fn replacer(&self) -> FaultReplacer {
        FaultReplacer {
            inner: self.inner.clone(),
        }
    }
}

pub struct FaultReplacer {
    inner: Shared,
}

impl AtomicReplacer for FaultReplacer {
    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        tick(&self.inner);
        let mut inner = self.inner.borrow_mut();
        let n = inner
            .store
            .remove(staged_name)
            .ok_or_else(|| io::Error::other(format!("no {staged_name}")))?;
        inner.synced_store.remove(staged_name);
        {
            let mut b = n.borrow_mut();
            b.durable = b.current.clone();
            b.pending.clear();
        }
        inner.tracks.put(key, n.clone());
        Ok(Box::new(NodeFile {
            inner: self.inner.clone(),
            node: n,
            store: false,
        }))
    }
}

pub struct FaultDirectory {
    inner: Shared,
}

impl RecoveryDirectory for FaultDirectory {
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>> {
        tick(&self.inner);
        let n = node(Vec::new());
        self.inner.borrow_mut().store.put(name, n.clone());
        Ok(Box::new(NodeFile {
            inner: self.inner.clone(),
            node: n,
            store: true,
        }))
    }

    fn open(&self, name: &str) -> io::Result<Option<Box<dyn TargetFile>>> {
        let found = self.inner.borrow().store.get(name);
        Ok(found.map(|n| {
            Box::new(NodeFile {
                inner: self.inner.clone(),
                node: n,
                store: true,
            }) as Box<dyn TargetFile>
        }))
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        tick(&self.inner);
        self.inner.borrow_mut().store.remove(name);
        Ok(())
    }

    fn names(&self) -> io::Result<Vec<String>> {
        Ok(self.inner.borrow().store.keys())
    }

    fn sync(&self) -> io::Result<()> {
        tick(&self.inner);
        let mut inner = self.inner.borrow_mut();
        inner.synced_store = inner.store.clone();
        Ok(())
    }

    fn free_bytes(&self) -> i64 {
        let inner = self.inner.borrow();
        inner
            .reported_free
            .unwrap_or_else(|| inner.store_capacity - inner.store_size())
    }
}

/// A file of the fault file system: a track, or a store file.
pub struct NodeFile {
    inner: Shared,
    node: NodeRef,
    store: bool,
}

impl RandomAccessSource for NodeFile {
    fn len(&self) -> u64 {
        self.node.borrow().current.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let n = self.node.borrow();
        let start = offset as usize;
        let end = start
            .checked_add(buf.len())
            .filter(|&e| e <= n.current.len());
        match end {
            Some(end) => {
                buf.copy_from_slice(&n.current[start..end]);
                Ok(())
            }
            None => Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
        }
    }
}

impl TargetFile for NodeFile {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        tick(&self.inner);
        let current_len = self.node.borrow().current.len() as i64;
        let grows = (offset as i64 + bytes.len() as i64 - current_len).max(0);
        if self.store && grows > 0 {
            let inner = self.inner.borrow();
            if inner.store_size() + grows > inner.store_capacity {
                return Err(storage_full("store full"));
            }
        }
        {
            let mut n = self.node.borrow_mut();
            n.current = splice(&n.current, offset, bytes);
            n.pending.push(Change::Write(offset, bytes.to_vec()));
        }
        if !self.store {
            let crash = {
                let mut inner = self.inner.borrow_mut();
                inner.track_writes += 1;
                inner.track_writes == inner.crash_at_track_write
            };
            if crash {
                lose_power();
            }
        }
        Ok(())
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        tick(&self.inner);
        let mut n = self.node.borrow_mut();
        n.current = resized(&n.current, length);
        n.pending.push(Change::Length(length));
        Ok(())
    }

    fn force(&self) -> io::Result<()> {
        tick(&self.inner);
        let mut n = self.node.borrow_mut();
        n.durable = n.current.clone();
        n.pending.clear();
        Ok(())
    }
}
