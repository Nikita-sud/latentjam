// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A single-producer, single-consumer ring of `f32` samples, built from atomics only (no lock, no
//! `unsafe`). A decoder thread pushes, the audio thread pops; neither allocates after creation.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

struct Shared {
    slots: Box<[AtomicU32]>,
    /// Samples ever written; only the writer stores it.
    head: AtomicUsize,
    /// Samples ever read; only the reader stores it.
    tail: AtomicUsize,
    /// The writer will push no more.
    closed: AtomicBool,
}

/// The pushing end.
pub struct RingWriter {
    shared: Arc<Shared>,
}

/// The popping end.
pub struct RingReader {
    shared: Arc<Shared>,
}

/// A ring holding up to `capacity` samples (at least 1).
pub fn sample_ring(capacity: usize) -> (RingWriter, RingReader) {
    let capacity = capacity.max(1);
    let slots: Box<[AtomicU32]> = (0..capacity).map(|_| AtomicU32::new(0)).collect();
    let shared = Arc::new(Shared {
        slots,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
        closed: AtomicBool::new(false),
    });
    (
        RingWriter {
            shared: shared.clone(),
        },
        RingReader { shared },
    )
}

impl RingWriter {
    /// Free room, in samples.
    pub fn space(&self) -> usize {
        let head = self.shared.head.load(Ordering::Relaxed);
        let tail = self.shared.tail.load(Ordering::Acquire);
        self.shared.slots.len() - head.wrapping_sub(tail)
    }

    /// Pushes as many of `samples` as fit; returns how many.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let count = samples.len().min(self.space());
        let capacity = self.shared.slots.len();
        let head = self.shared.head.load(Ordering::Relaxed);
        for (i, &sample) in samples[..count].iter().enumerate() {
            self.shared.slots[head.wrapping_add(i) % capacity]
                .store(sample.to_bits(), Ordering::Relaxed);
        }
        self.shared
            .head
            .store(head.wrapping_add(count), Ordering::Release);
        count
    }

    /// No more samples will come: the reader reports the end once it has read the rest.
    pub fn close(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
    }

    /// The reader is gone: pushing is pointless.
    pub fn abandoned(&self) -> bool {
        Arc::strong_count(&self.shared) == 1
    }
}

impl RingReader {
    /// Samples ready to read.
    pub fn available(&self) -> usize {
        let head = self.shared.head.load(Ordering::Acquire);
        let tail = self.shared.tail.load(Ordering::Relaxed);
        head.wrapping_sub(tail)
    }

    /// Pops up to `out.len()` samples; returns how many.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let count = out.len().min(self.available());
        let capacity = self.shared.slots.len();
        let tail = self.shared.tail.load(Ordering::Relaxed);
        for (i, slot) in out[..count].iter_mut().enumerate() {
            *slot = f32::from_bits(
                self.shared.slots[tail.wrapping_add(i) % capacity].load(Ordering::Relaxed),
            );
        }
        self.shared
            .tail
            .store(tail.wrapping_add(count), Ordering::Release);
        count
    }

    /// The writer closed the ring and every sample has been read.
    pub fn finished(&self) -> bool {
        // Closed is read first: a sample pushed before the close is then visible to `available`.
        self.shared.closed.load(Ordering::Acquire) && self.available() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_come_out_in_order_across_the_wrap() {
        let (mut writer, mut reader) = sample_ring(5);
        let mut out = [0f32; 3];
        let mut next = 0f32;
        let mut expected = 0f32;
        for _ in 0..20 {
            let chunk = [next, next + 1.0, next + 2.0];
            let pushed = writer.push(&chunk);
            next += pushed as f32;
            let popped = reader.pop(&mut out);
            for &sample in &out[..popped] {
                assert_eq!(sample, expected);
                expected += 1.0;
            }
        }
        assert!(expected > 30.0);
        assert!(!reader.finished());
        writer.close();
        let mut rest = [0f32; 8];
        let popped = reader.pop(&mut rest);
        assert_eq!(popped as f32, next - expected);
        assert!(reader.finished());
    }

    #[test]
    fn a_full_ring_takes_nothing_more() {
        let (mut writer, reader) = sample_ring(4);
        assert_eq!(writer.push(&[1.0; 6]), 4);
        assert_eq!(writer.space(), 0);
        assert_eq!(reader.available(), 4);
        assert!(!writer.abandoned());
        drop(reader);
        assert!(writer.abandoned());
    }

    #[test]
    fn threads_hand_over_every_sample() {
        let (mut writer, mut reader) = sample_ring(64);
        let total = 100_000usize;
        let producer = std::thread::spawn(move || {
            let mut sent = 0usize;
            while sent < total {
                let chunk: Vec<f32> = (sent..(sent + 37).min(total)).map(|v| v as f32).collect();
                let mut offset = 0;
                while offset < chunk.len() {
                    offset += writer.push(&chunk[offset..]);
                    std::thread::yield_now();
                }
                sent += chunk.len();
            }
            writer.close();
        });
        let mut expected = 0usize;
        let mut buffer = [0f32; 50];
        while !reader.finished() {
            let popped = reader.pop(&mut buffer);
            for &sample in &buffer[..popped] {
                assert_eq!(sample, expected as f32);
                expected += 1;
            }
            if popped == 0 {
                std::thread::yield_now();
            }
        }
        producer.join().unwrap();
        assert_eq!(expected, total);
    }
}
