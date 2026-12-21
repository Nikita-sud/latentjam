// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The in-memory vector tables (`InMemoryVectorIndex` over the phone's row stores): rows in
//! insertion order, normalized once more on the way in, and — for the audio and the semantic-text
//! tables — kept as half floats, so what is read back (by SMART, by the semantic head, by a save)
//! is exactly what the phone reads back.

use std::collections::HashMap;
use std::sync::Arc;

use crate::half;

/// `InMemoryVectorIndex.normalizeInPlace`: a float32 sum of squares (no finiteness check), a
/// float32 square root, a zero vector left as it is, then a division per component.
pub fn index_normalize_in_place(v: &mut [f32]) {
    let mut sum = 0f32;
    for &c in v.iter() {
        sum += c * c;
    }
    let norm = sum.sqrt();
    if norm == 0.0 {
        return;
    }
    for c in v.iter_mut() {
        *c /= norm;
    }
}

/// Why a vector was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub String);

/// One table of unit vectors keyed by track id, in insertion order (a replaced id keeps its place).
#[derive(Debug, Clone)]
pub struct VectorTable {
    dim: usize,
    half: bool,
    slots: Vec<Option<String>>,
    /// Row data per slot, flat: `dim` halves in a half table (two bytes each: at 100,000 tracks
    /// the 960-wide sound table is 192 MB, not the 384 MB of halves widened to four bytes), else
    /// `dim` floats. Either is shared (copy on write) with the SMART snapshot built over it,
    /// which reads the rows in place instead of keeping a copy of its own
    /// ([`Self::shared_halves`], [`Self::shared_floats`]).
    halves: Arc<Vec<u16>>,
    floats: Arc<Vec<f32>>,
    by_id: HashMap<String, usize>,
    dead: usize,
}

impl VectorTable {
    /// A table of `dim`-wide rows, stored as halves when `half`.
    pub fn new(dim: usize, half: bool) -> VectorTable {
        assert!(dim > 0, "Embedding dimension must be positive, got {dim}");
        VectorTable {
            dim,
            half,
            slots: Vec::new(),
            halves: Arc::new(Vec::new()),
            floats: Arc::new(Vec::new()),
            by_id: HashMap::new(),
            dead: 0,
        }
    }

    /// Row width.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Rows held.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// No rows.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Whether `id` has a row.
    pub fn contains(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    fn validate(&self, id: &str, v: &[f32]) -> Result<(), Rejected> {
        if v.len() != self.dim {
            return Err(Rejected(format!(
                "Vector for {id} has dimension {}, expected {}",
                v.len(),
                self.dim
            )));
        }
        if v.iter().any(|c| !c.is_finite()) {
            return Err(Rejected(format!(
                "Vector for {id} contains a non-finite component"
            )));
        }
        Ok(())
    }

    /// Whether [`Self::upsert`] would take `vector` (the right width, every value finite).
    pub fn accepts(&self, vector: &[f32]) -> bool {
        self.validate("", vector).is_ok()
    }

    /// `upsert` (a normalized copy) and `adopt` (normalized in place) store the same values.
    pub fn upsert(&mut self, id: &str, vector: &[f32]) -> Result<(), Rejected> {
        self.validate(id, vector)?;
        let mut v = vector.to_vec();
        index_normalize_in_place(&mut v);
        self.put(id, &v);
        Ok(())
    }

    fn put(&mut self, id: &str, normalized: &[f32]) {
        let slot = match self.by_id.get(id) {
            Some(&s) => s,
            None => {
                let s = self.slots.len();
                self.slots.push(Some(id.to_string()));
                if self.half {
                    let halves = Arc::make_mut(&mut self.halves);
                    halves.resize(halves.len() + self.dim, 0);
                } else {
                    let floats = Arc::make_mut(&mut self.floats);
                    floats.resize(floats.len() + self.dim, 0.0);
                }
                self.by_id.insert(id.to_string(), s);
                s
            }
        };
        let rows = slot * self.dim..(slot + 1) * self.dim;
        if self.half {
            for (r, &c) in Arc::make_mut(&mut self.halves)[rows]
                .iter_mut()
                .zip(normalized)
            {
                *r = half::to_half(c);
            }
        } else {
            Arc::make_mut(&mut self.floats)[rows].copy_from_slice(normalized);
        }
    }

    fn read(&self, slot: usize) -> Vec<f32> {
        let rows = slot * self.dim..(slot + 1) * self.dim;
        if self.half {
            self.halves[rows]
                .iter()
                .map(|&b| half::to_float(b))
                .collect()
        } else {
            self.floats[rows].to_vec()
        }
    }

    /// The stored vector of `id`, as the phone reads it back.
    pub fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self.by_id.get(id).map(|&s| self.read(s))
    }

    /// The stored halves of `id` in a half table (each the float [`Self::vector`] reads back,
    /// exactly); `None` in a float table or for an id without a row.
    pub fn halves_of(&self, id: &str) -> Option<&[u16]> {
        if !self.half {
            return None;
        }
        let &slot = self.by_id.get(id)?;
        Some(&self.halves[slot * self.dim..(slot + 1) * self.dim])
    }

    /// The half table's whole buffer, shared: the row of `id` starts at
    /// [`Self::half_row_start`]. `None` for a float table. While a clone is held, the next
    /// write to the table copies the buffer first (`Arc::make_mut`).
    pub fn shared_halves(&self) -> Option<Arc<Vec<u16>>> {
        self.half.then(|| Arc::clone(&self.halves))
    }

    /// The float table's whole buffer, shared: the row of `id` starts at
    /// [`Self::float_row_start`]. `None` for a half table. While a clone is held, the next write
    /// to the table copies the buffer first (`Arc::make_mut`).
    pub fn shared_floats(&self) -> Option<Arc<Vec<f32>>> {
        (!self.half).then(|| Arc::clone(&self.floats))
    }

    /// Where the row of `id` starts in [`Self::shared_floats`]; `None` in a half table or for an
    /// id without a row.
    pub fn float_row_start(&self, id: &str) -> Option<usize> {
        if self.half {
            return None;
        }
        self.by_id.get(id).map(|&slot| slot * self.dim)
    }

    /// Where the row of `id` starts in [`Self::shared_halves`]; `None` in a float table or for
    /// an id without a row.
    pub fn half_row_start(&self, id: &str) -> Option<usize> {
        if !self.half {
            return None;
        }
        self.by_id.get(id).map(|&slot| slot * self.dim)
    }

    /// [`Self::vector`] into `out` (`dim` long), without allocating; false (and `out` untouched)
    /// when `id` has no row or `out` is not `dim` long.
    pub fn copy_into(&self, id: &str, out: &mut [f32]) -> bool {
        let Some(&slot) = self.by_id.get(id) else {
            return false;
        };
        if out.len() != self.dim {
            return false;
        }
        let rows = slot * self.dim..(slot + 1) * self.dim;
        if self.half {
            for (o, &b) in out.iter_mut().zip(&self.halves[rows]) {
                *o = half::to_float(b);
            }
        } else {
            out.copy_from_slice(&self.floats[rows]);
        }
        true
    }

    /// Room for `rows` more rows, exactly: a table grown row by row doubles its buffer, which
    /// at 100,000 sound rows held up to twice the 192 MB the rows need.
    pub fn reserve(&mut self, rows: usize) {
        if self.half {
            Arc::make_mut(&mut self.halves).reserve_exact(rows * self.dim);
        } else {
            Arc::make_mut(&mut self.floats).reserve_exact(rows * self.dim);
        }
        self.slots.reserve_exact(rows);
        self.by_id.reserve(rows);
    }

    /// Gives back what a table grown row by row holds beyond its rows: a buffer doubles as it
    /// grows, so a table restored from a store kept up to twice its rows (at 100,000 tracks, some
    /// 190 MB more over the sound and text tables). A half buffer a snapshot still shares is left
    /// as it is (shrinking it would copy it).
    pub fn shrink_to_fit(&mut self) {
        if let Some(halves) = Arc::get_mut(&mut self.halves) {
            halves.shrink_to_fit();
        }
        if let Some(floats) = Arc::get_mut(&mut self.floats) {
            floats.shrink_to_fit();
        }
        self.slots.shrink_to_fit();
        self.by_id.shrink_to_fit();
    }

    /// Removes `id`; whether it had a row.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(slot) = self.by_id.remove(id) else {
            return false;
        };
        self.slots[slot] = None;
        self.dead += 1;
        if self.dead > 64 && self.dead * 2 > self.slots.len() {
            self.compact();
        }
        true
    }

    fn compact(&mut self) {
        let mut slots = Vec::with_capacity(self.by_id.len());
        let rows = if self.half { 0 } else { self.by_id.len() };
        let mut halves = Vec::with_capacity((self.by_id.len() - rows) * self.dim);
        let mut floats = Vec::with_capacity(rows * self.dim);
        for (s, id) in self.slots.iter().enumerate() {
            if let Some(id) = id {
                self.by_id.insert(id.clone(), slots.len());
                slots.push(Some(id.clone()));
                let row = s * self.dim..(s + 1) * self.dim;
                if self.half {
                    halves.extend_from_slice(&self.halves[row]);
                } else {
                    floats.extend_from_slice(&self.floats[row]);
                }
            }
        }
        self.slots = slots;
        self.halves = Arc::new(halves);
        self.floats = Arc::new(floats);
        self.dead = 0;
    }

    /// Every row in order, as stored.
    pub fn entries(&self) -> impl Iterator<Item = (&str, Vec<f32>)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(s, id)| id.as_deref().map(|id| (id, self.read(s))))
    }

    /// The slots that hold a row, in order: positions for [`Self::slot_row`].
    pub fn live_slots(&self) -> Vec<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(s, id)| id.as_ref().map(|_| s))
            .collect()
    }

    /// The id and vector in `slot` (one of [`Self::live_slots`]): a float table lends its row, a
    /// half table widens it.
    pub fn slot_row(&self, slot: usize) -> Option<(&str, std::borrow::Cow<'_, [f32]>)> {
        let id = self.slots.get(slot)?.as_deref()?;
        let vector = if self.half {
            std::borrow::Cow::Owned(self.read(slot))
        } else {
            std::borrow::Cow::Borrowed(&self.floats[slot * self.dim..(slot + 1) * self.dim])
        };
        Some((id, vector))
    }

    /// The id in `slot` (one of [`Self::live_slots`]).
    pub fn slot_id(&self, slot: usize) -> Option<&str> {
        self.slots.get(slot)?.as_deref()
    }

    /// The halves a half table holds in `slot` (one of [`Self::live_slots`]): [`Self::slot_row`]
    /// widens exactly these; `None` in a float table.
    pub fn slot_halves(&self, slot: usize) -> Option<&[u16]> {
        self.slots.get(slot)?.as_ref()?;
        self.half
            .then(|| &self.halves[slot * self.dim..(slot + 1) * self.dim])
    }

    /// The ids in order.
    pub fn ids(&self) -> Vec<String> {
        self.slots.iter().flatten().cloned().collect()
    }

    /// Drops every row.
    pub fn clear(&mut self) {
        self.slots.clear();
        // A snapshot may still hold the old rows: those stay with it.
        self.halves = Arc::new(Vec::new());
        self.floats = Arc::new(Vec::new());
        self.by_id.clear();
        self.dead = 0;
    }

    /// Bytes of row data held.
    pub fn row_bytes(&self) -> usize {
        self.halves.len() * 2 + self.floats.len() * 4
    }

    /// Bytes the row buffers occupy, room to grow included.
    pub fn buffer_bytes(&self) -> usize {
        self.halves.capacity() * 2 + self.floats.capacity() * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_table_gives_back_its_room_to_grow_but_never_copies_shared_rows() {
        for half in [false, true] {
            let mut t = VectorTable::new(8, half);
            for i in 0..1000 {
                t.upsert(
                    &format!("t{i}"),
                    &[1.0, i as f32, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                )
                .unwrap();
            }
            assert!(t.buffer_bytes() > t.row_bytes(), "grown by doubling");
            let before = t.vector("t500");
            t.shrink_to_fit();
            assert_eq!(t.buffer_bytes(), t.row_bytes());
            assert_eq!(t.vector("t500"), before);
        }
        // A half buffer a snapshot shares stays the snapshot's own, uncopied.
        let mut t = VectorTable::new(8, true);
        for i in 0..1000 {
            t.upsert(&format!("t{i}"), &[1.0; 8]).unwrap();
        }
        let shared = t.shared_halves().unwrap();
        t.shrink_to_fit();
        assert!(Arc::ptr_eq(&shared, &t.shared_halves().unwrap()));
    }

    #[test]
    fn a_float_table_lends_its_rows_and_copies_them_only_when_written_while_lent() {
        let mut t = VectorTable::new(4, false);
        assert!(t.shared_halves().is_none());
        for i in 0..10 {
            t.upsert(&format!("t{i}"), &[1.0, i as f32, 2.0, 0.5])
                .unwrap();
        }
        let lent = t.shared_floats().unwrap();
        let at = t.float_row_start("t7").unwrap();
        assert_eq!(lent[at..at + 4].to_vec(), t.vector("t7").unwrap());
        t.shrink_to_fit();
        assert!(
            Arc::ptr_eq(&lent, &t.shared_floats().unwrap()),
            "not copied"
        );
        // A write while lent goes to a copy: the lent rows stay as they were.
        let before = lent[at..at + 4].to_vec();
        t.upsert("t7", &[0.0, 0.0, 0.0, 1.0]).unwrap();
        assert_eq!(lent[at..at + 4].to_vec(), before);
        assert_ne!(t.vector("t7").unwrap(), before);
        assert!(!Arc::ptr_eq(&lent, &t.shared_floats().unwrap()));
        assert!(VectorTable::new(4, true).float_row_start("x").is_none());
    }

    #[test]
    fn rows_are_normalized_again_and_stored_as_halves() {
        let mut t = VectorTable::new(3, true);
        t.upsert("a", &[3.0, 4.0, 0.0]).unwrap();
        assert_eq!(
            t.vector("a").unwrap(),
            [half::round(0.6), half::round(0.8), 0.0]
        );
        let mut f = VectorTable::new(2, false);
        f.upsert("z", &[0.0, 0.0]).unwrap();
        assert_eq!(f.vector("z").unwrap(), [0.0, 0.0]);
        assert!(f.upsert("n", &[f32::NAN, 1.0]).is_err());
        assert!(f.upsert("w", &[1.0]).is_err());
    }

    #[test]
    fn a_replaced_row_keeps_its_place_and_removal_compacts() {
        let mut t = VectorTable::new(1, false);
        for i in 0..200 {
            t.upsert(&format!("t{i}"), &[1.0]).unwrap();
        }
        t.upsert("t0", &[-2.0]).unwrap();
        assert_eq!(t.ids()[0], "t0");
        assert_eq!(t.vector("t0").unwrap(), [-1.0]);
        for i in 0..150 {
            assert!(t.remove(&format!("t{i}")));
        }
        assert!(!t.remove("t0"));
        assert_eq!(t.len(), 50);
        assert_eq!(t.ids()[0], "t150");
        assert_eq!(t.entries().count(), 50);
        assert_eq!(t.vector("t199").unwrap(), [1.0]);
    }

    /// A restart reads the halves back, normalizes them again and stores them as halves (the
    /// phone's `adopt`): on 2,000 random unit vectors that leaves every row as it was, so the
    /// stored files do not drift from launch to launch.
    #[test]
    fn a_restart_leaves_half_rows_as_they_were() {
        let mut random = crate::kotlin_random::KotlinRandom::new(960);
        for _ in 0..2_000 {
            let mut v: Vec<f32> = (0..960).map(|_| random.next_float() - 0.5).collect();
            crate::audio::l2_normalize_in_place(&mut v);
            let mut t = VectorTable::new(960, true);
            t.upsert("a", &v).unwrap();
            let first = t.vector("a").unwrap();
            t.upsert("a", &first).unwrap();
            assert_eq!(t.vector("a").unwrap(), first);
        }
    }
}
