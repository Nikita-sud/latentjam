// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// The range split is derived from subpar (include/subpar/range.hpp, parallelize_range),
// Copyright (c) 2021 Aaron Lun, MIT License.

//! subpar's `parallelize_range` on `std::thread::scope`: `num_tasks` tasks are cut into at most
//! `workers` contiguous ranges, the first `remainder` ranges one task longer; range 0 runs on
//! the calling thread. Every caller writes only its own slice of the output, so no `unsafe` and
//! no locks; and every task's result is independent of the split, so the thread count never
//! changes a value.

/// The `(start, length)` of every range, as subpar computes them.
pub fn ranges(workers: usize, num_tasks: usize) -> Vec<(usize, usize)> {
    if num_tasks == 0 {
        return Vec::new();
    }
    if workers <= 1 || num_tasks == 1 {
        return vec![(0, num_tasks)];
    }
    let (count, per, remainder) = if workers >= num_tasks {
        (num_tasks, 1, 0)
    } else {
        (workers, num_tasks / workers, num_tasks % workers)
    };
    (0..count)
        .map(|w| (w * per + w.min(remainder), per + usize::from(w < remainder)))
        .collect()
}

/// Splits `data` (`per_task` elements per task) along `ranges`.
pub fn split<'a, T>(
    mut data: &'a mut [T],
    ranges: &[(usize, usize)],
    per_task: usize,
) -> Vec<&'a mut [T]> {
    let mut out = Vec::with_capacity(ranges.len());
    for &(_, len) in ranges {
        let (head, tail) = data.split_at_mut(len * per_task);
        out.push(head);
        data = tail;
    }
    out
}

/// Runs `job(start, chunk)` for every chunk, chunk 0 on this thread.
pub fn run<C: Send, F: Fn(usize, C) + Sync>(ranges: &[(usize, usize)], chunks: Vec<C>, job: F) {
    let mut chunks = chunks.into_iter();
    let Some(first) = chunks.next() else { return };
    if ranges.len() == 1 {
        job(ranges[0].0, first);
        return;
    }
    let job = &job;
    std::thread::scope(|scope| {
        for (chunk, &(start, _)) in chunks.zip(&ranges[1..]) {
            scope.spawn(move || job(start, chunk));
        }
        job(ranges[0].0, first);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpar_split() {
        assert!(ranges(4, 0).is_empty());
        assert_eq!(ranges(1, 10), vec![(0, 10)]);
        assert_eq!(ranges(8, 1), vec![(0, 1)]);
        assert_eq!(ranges(8, 3), vec![(0, 1), (1, 1), (2, 1)]);
        assert_eq!(ranges(3, 10), vec![(0, 4), (4, 3), (7, 3)]);
        for w in 1..20 {
            for n in 0..100 {
                let r = ranges(w, n);
                assert_eq!(r.iter().map(|x| x.1).sum::<usize>(), n);
                let mut next = 0;
                for (s, l) in r {
                    assert_eq!(s, next);
                    assert!(l > 0);
                    next = s + l;
                }
            }
        }
    }
}
