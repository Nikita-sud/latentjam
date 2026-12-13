// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libc++ (LLVM 18) <__algorithm/nth_element.h>, <__algorithm/sort.h> and
// <__algorithm/min_element.h>: part of the LLVM Project, under the Apache License v2.0 with LLVM
// Exceptions (SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception).

//! `std::nth_element` exactly as libc++ does it.
//!
//! The C++ standard fixes only which element lands at `nth` and that the two sides are
//! partitioned; the order inside each side is the library's own. knncolle's VP-tree picks the
//! next vantage point by position inside those sides, so the tree depends on it. The app's
//! native code is built against libc++ (Android NDK and Apple), hence this port; libstdc++
//! arranges the sides differently (see the crate README for what that changes).

/// libc++ `__sort3`: sorts three positions, returns the number of swaps.
fn sort3<T, F: Fn(&T, &T) -> bool>(v: &mut [T], x: usize, y: usize, z: usize, less: &F) -> u32 {
    if !less(&v[y], &v[x]) {
        if !less(&v[z], &v[y]) {
            return 0;
        }
        v.swap(y, z);
        if less(&v[y], &v[x]) {
            v.swap(x, y);
            return 2;
        }
        return 1;
    }
    if less(&v[z], &v[y]) {
        v.swap(x, z);
        return 1;
    }
    v.swap(x, y);
    if less(&v[z], &v[y]) {
        v.swap(y, z);
        return 2;
    }
    1
}

/// libc++ `__selection_sort` with `__min_element` (the first of equal minima wins).
fn selection_sort<T, F: Fn(&T, &T) -> bool>(v: &mut [T], mut first: usize, last: usize, less: &F) {
    let lm1 = last - 1;
    while first != lm1 {
        let mut min = first;
        let mut i = first;
        loop {
            i += 1;
            if i == last {
                break;
            }
            if less(&v[i], &v[min]) {
                min = i;
            }
        }
        if min != first {
            v.swap(first, min);
        }
        first += 1;
    }
}

/// `std::nth_element(v.begin(), v.begin() + nth, v.end(), less)` with libc++'s arrangement.
/// `less` must be a strict weak order (a NaN-free comparison).
pub fn nth_element<T, F: Fn(&T, &T) -> bool>(v: &mut [T], nth: usize, less: F) {
    let less = &less;
    let mut first = 0usize;
    let mut last = v.len();
    if nth >= last {
        return;
    }
    const LIMIT: usize = 7;
    loop {
        if nth == last {
            return;
        }
        let len = last - first;
        match len {
            0 | 1 => return,
            2 => {
                if less(&v[last - 1], &v[first]) {
                    v.swap(first, last - 1);
                }
                return;
            }
            3 => {
                sort3(v, first, first + 1, last - 1, less);
                return;
            }
            _ => {}
        }
        if len <= LIMIT {
            selection_sort(v, first, last, less);
            return;
        }
        let mut m = first + len / 2;
        let lm1 = last - 1;
        let mut n_swaps = sort3(v, first, m, lm1, less);
        let mut i = first;
        let mut j = lm1;
        if !less(&v[i], &v[m]) {
            // *first == *m: __nth_element_find_guard.
            let found = loop {
                j -= 1;
                if i == j {
                    break false;
                }
                if less(&v[j], &v[m]) {
                    break true;
                }
            };
            if found {
                v.swap(i, j);
                n_swaps += 1;
            } else {
                // *first == *m and *m <= everything: partition into == *first and > *first.
                i += 1;
                j = last - 1;
                if !less(&v[first], &v[j]) {
                    loop {
                        if i == j {
                            return;
                        } else if less(&v[first], &v[i]) {
                            v.swap(i, j);
                            n_swaps += 1;
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
                if i == j {
                    return;
                }
                loop {
                    while !less(&v[first], &v[i]) {
                        i += 1;
                    }
                    loop {
                        j -= 1;
                        if !less(&v[first], &v[j]) {
                            break;
                        }
                    }
                    if i >= j {
                        break;
                    }
                    v.swap(i, j);
                    n_swaps += 1;
                    i += 1;
                }
                if nth < i {
                    return;
                }
                first = i;
                continue;
            }
        }
        i += 1;
        if i < j {
            loop {
                while less(&v[i], &v[m]) {
                    i += 1;
                }
                loop {
                    j -= 1;
                    if less(&v[j], &v[m]) {
                        break;
                    }
                }
                if i >= j {
                    break;
                }
                v.swap(i, j);
                n_swaps += 1;
                if m == i {
                    m = j;
                }
                i += 1;
            }
        }
        if i != m && less(&v[m], &v[i]) {
            v.swap(i, m);
            n_swaps += 1;
        }
        if nth == i {
            return;
        }
        if n_swaps == 0 {
            // A perfectly partitioned input: maybe the part holding nth is already sorted.
            let (start, end) = if nth < i { (first, i) } else { (i, last) };
            let mut jj = start;
            let mut mm = start;
            let sorted = loop {
                jj += 1;
                if jj == end {
                    break true;
                }
                if less(&v[jj], &v[mm]) {
                    break false;
                }
                mm = jj;
            };
            if sorted {
                return;
            }
        }
        if nth < i {
            last = i;
        } else {
            first = i + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *state >> 33
    }

    #[test]
    fn partitions_like_a_selection() {
        let mut s = 7u64;
        for len in 0..200usize {
            for nth in 0..len {
                // Many ties: values in 0..len/3.
                let mut v: Vec<u64> = (0..len)
                    .map(|_| lcg(&mut s) % (len as u64 / 3 + 1))
                    .collect();
                let mut sorted = v.clone();
                sorted.sort();
                nth_element(&mut v, nth, |a, b| a < b);
                assert_eq!(v[nth], sorted[nth]);
                assert!(v[..nth].iter().all(|x| *x <= v[nth]));
                assert!(v[nth + 1..].iter().all(|x| *x >= v[nth]));
                let mut again = v.clone();
                again.sort();
                assert_eq!(again, sorted);
            }
        }
    }
}
