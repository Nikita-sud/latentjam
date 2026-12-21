// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `BarnesHutTsne.QuadTree`: a region quadtree over the current 2-D positions, rebuilt every
//! iteration, and the repulsion read from it.
//!
//! The Kotlin's tree and its depth-first walk, stored for speed: the cells lie in the order the
//! walk meets them, each knowing where the walk goes on when it is taken whole, so a walk is one
//! forward pass. Each number is the Kotlin's to the bit: a cell's centre of mass sums its points
//! in row order in `f64`, and a point's force adds the same cells in the same order. Several
//! points close together walk side by side ([`QuadTree::repel_lot`]): one that has
//! skipped ahead sits out until the others arrive, so none sees another's cells.

use std::array::from_fn;
use std::sync::{Mutex, PoisonError};

use super::barnes_hut_tsne::{java_max, java_min, THETA};
use super::lanes::{F4, U4};
use super::workers::own;

/// `BarnesHutTsne.MAX_DEPTH`: cells holding exact duplicates stop splitting here.
const MAX_DEPTH: usize = 32;

/// Points that walk the tree side by side, in groups of four. Four groups took the fewest cycles
/// of 1 to 8: one step of the walk serves more points, until too few of them share it.
const GROUPS: usize = 4;
const LANES: usize = GROUPS * 4;

/// The [`Cell::limit`] of a single point: always taken, never opened.
const POINT: f32 = -1.0;

/// A cell with points in it, or a single point.
#[derive(Clone, Copy)]
struct Cell {
    /// The centre of mass, or the point.
    x: f32,
    y: f32,
    /// The side squared, or [`POINT`].
    limit: f32,
    /// How many points, as the force weighs them.
    count: f32,
    /// The first cell after this one and everything inside it.
    next: u32,
}

#[derive(Clone, Copy, Default)]
struct Point {
    x: f32,
    y: f32,
    row: u32,
}

/// A cell's square and depth.
#[derive(Clone, Copy, Default)]
struct Square {
    min_x: f32,
    min_y: f32,
    side: f32,
    depth: usize,
}

impl Square {
    /// Where it splits.
    fn middle(&self) -> (f32, f32) {
        let half = self.side / 2.0;
        (self.min_x + half, self.min_y + half)
    }

    fn quadrant(&self, q: usize) -> Square {
        let half = self.side / 2.0;
        Square {
            min_x: self.min_x + if q & 1 == 1 { half } else { 0.0 },
            min_y: self.min_y + if q & 2 == 2 { half } else { 0.0 },
            side: half,
            depth: self.depth + 1,
        }
    }

    /// Whether a cell of `count` points here is split.
    fn splits(&self, count: usize) -> bool {
        count >= 2 && self.depth < MAX_DEPTH
    }

    /// The cell of the `sums.count` points here.
    fn cell(&self, sums: &Sums) -> Cell {
        Cell {
            x: (sums.x / sums.count as f64) as f32,
            y: (sums.y / sums.count as f64) as f32,
            limit: self.side * self.side,
            count: sums.count as f32,
            next: 0,
        }
    }
}

/// The points of a cell added up, in row order.
#[derive(Clone, Copy, Default)]
struct Sums {
    x: f64,
    y: f64,
    count: usize,
}

impl Sums {
    #[inline(always)]
    fn add(&mut self, x: f32, y: f32) {
        self.x += f64::from(x);
        self.y += f64::from(y);
        self.count += 1;
    }
}

#[inline(always)]
fn quadrant(x: f32, y: f32, (mid_x, mid_y): (f32, f32)) -> usize {
    usize::from(x >= mid_x) | (usize::from(y >= mid_y) << 1)
}

/// Gives back what a buffer took when its branch was far larger: while the map turns, each of the
/// branches is the largest at some time.
fn trim<T>(buffer: &mut Vec<T>) {
    let kept = buffer.len() + 64;
    if buffer.capacity() > 4 * kept {
        buffer.shrink_to(2 * kept);
    }
}

/// Cells in the walk's order.
#[derive(Default)]
struct Cells {
    cells: Vec<Cell>,
    /// The rows in the walk's order, and the cell of each.
    order: Vec<u32>,
    seat: Vec<u32>,
    /// Depths and numbers of the cells whose `next` is not known yet.
    open: Vec<(usize, usize)>,
}

impl Cells {
    fn clear(&mut self) {
        self.cells.clear();
        self.order.clear();
        self.seat.clear();
        self.open.clear();
    }

    /// The cells at `depth` and below end here.
    fn close(&mut self, depth: usize) {
        while let Some(&(at, cell)) = self.open.last() {
            if at < depth {
                break;
            }
            self.cells[cell].next = self.cells.len() as u32;
            self.open.pop();
        }
    }

    fn open(&mut self, depth: usize, cell: Cell) {
        self.close(depth);
        self.open.push((depth, self.cells.len()));
        self.cells.push(cell);
    }

    fn point(&mut self, p: &Point) {
        let seat = self.cells.len() as u32;
        self.order.push(p.row);
        self.seat.push(seat);
        self.cells.push(Cell {
            x: p.x,
            y: p.y,
            limit: POINT,
            count: 1.0,
            next: seat + 1,
        });
    }

    /// `other`'s cells, all closed, after these.
    fn append(&mut self, other: &Cells) {
        let base = self.cells.len() as u32;
        self.order.extend_from_slice(&other.order);
        self.seat.extend(other.seat.iter().map(|s| s + base));
        self.cells.extend(other.cells.iter().map(|c| Cell {
            next: c.next + base,
            ..*c
        }));
    }
}

/// Everything below one cell of the first two levels, built on its own.
#[derive(Default)]
struct Branch {
    square: Square,
    /// The points as the cells of every other depth hold them; the first holds the root's.
    points: [Vec<Point>; 2],
    quadrants: Vec<u8>,
    /// Cells yet to visit: their squares and ranges of the points of their depth.
    pending: Vec<(Square, usize, usize)>,
    cells: Cells,
}

impl Branch {
    fn grow(&mut self) {
        let Branch {
            square: root,
            points,
            quadrants,
            pending,
            cells,
        } = self;
        let n = points[0].len();
        points[1].resize(n, Point::default());
        quadrants.resize(n, 0);
        cells.clear();
        pending.push((*root, 0, n));
        while let Some((square, begin, end)) = pending.pop() {
            let (even, odd) = points.split_at_mut(1);
            let (from, to) = if (square.depth - root.depth).is_multiple_of(2) {
                (&even[0], &mut odd[0])
            } else {
                (&odd[0], &mut even[0])
            };
            let from = &from[begin..end];
            if !square.splits(from.len()) {
                cells.close(square.depth);
                for p in from {
                    cells.point(p);
                }
                continue;
            }
            let middle = square.middle();
            let mut sums = Sums::default();
            let mut counts = [0usize; 4];
            let quadrants = &mut quadrants[..from.len()];
            for (p, into) in from.iter().zip(quadrants.iter_mut()) {
                sums.add(p.x, p.y);
                let q = quadrant(p.x, p.y, middle);
                *into = q as u8;
                counts[q & 3] += 1;
            }
            cells.open(square.depth, square.cell(&sums));
            // The points move in order, so every cell keeps its own in row order.
            let mut at = [begin; 4];
            for q in 1..4 {
                at[q] = at[q - 1] + counts[q - 1];
            }
            let begins = at;
            for (p, &q) in from.iter().zip(quadrants.iter()) {
                let slot = &mut at[usize::from(q & 3)];
                to[*slot] = *p;
                *slot += 1;
            }
            // Last first: the walk opens a cell's quadrants from the first on.
            for q in (0..4).rev() {
                if counts[q] > 0 {
                    pending.push((square.quadrant(q), begins[q], begins[q] + counts[q]));
                }
            }
        }
        cells.close(0);
        points.iter_mut().for_each(trim);
        trim(quadrants);
        trim(&mut cells.cells);
        trim(&mut cells.order);
        trim(&mut cells.seat);
    }
}

/// What lies in the walk's order at the top of the tree.
#[derive(Clone, Copy)]
enum Top {
    Cell(usize, Cell),
    Branch(usize),
}

/// The branches: the quadrants of the root's quadrants.
pub(crate) const BRANCHES: usize = 16;

/// `BarnesHutTsne.QuadTree`. Built in three steps, so that threads can share the middle one:
/// [`split`](Self::split), [`grow`](Self::grow) for each of the [`BRANCHES`],
/// [`join`](Self::join).
pub struct QuadTree {
    n: usize,
    cells: Cells,
    top: Vec<Top>,
    branches: Vec<Mutex<Branch>>,
}

/// One point's unnormalized repulsion `sum_j w_ij^2 (y_i - y_j)` and its share of the normalizer
/// `sum_j w_ij`, `w = 1 / (1 + d^2)`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Repulsion {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl QuadTree {
    /// A tree for `n` points.
    pub fn new(n: usize) -> QuadTree {
        QuadTree {
            n,
            cells: Cells::default(),
            top: Vec::with_capacity(5 + BRANCHES),
            branches: (0..BRANCHES).map(|_| Mutex::default()).collect(),
        }
    }

    /// `build`: the tree over `y` (`n x 2`).
    pub fn build(&mut self, y: &[f32]) {
        self.split(y);
        for branch in 0..BRANCHES {
            self.grow(branch);
        }
        self.join();
    }

    /// The first two levels over `y`, and the points handed to the branches below them.
    pub(crate) fn split(&mut self, y: &[f32]) {
        let y = &y[..self.n * 2];
        let mut low_x = f32::MAX;
        let mut low_y = f32::MAX;
        let mut high_x = -f32::MAX;
        let mut high_y = -f32::MAX;
        for at in y.as_chunks::<2>().0 {
            low_x = java_min(low_x, at[0]);
            high_x = java_max(high_x, at[0]);
            low_y = java_min(low_y, at[1]);
            high_y = java_max(high_y, at[1]);
        }
        let span = java_max(high_x - low_x, high_y - low_y);
        let root = Square {
            min_x: low_x,
            min_y: low_y,
            side: span * 1.0001 + 1e-6,
            depth: 0,
        };

        let branches: [&mut Branch; BRANCHES] = {
            let mut all = self.branches.iter_mut();
            from_fn(|_| {
                let branch = all.next().expect("every branch");
                let branch = branch.get_mut().unwrap_or_else(PoisonError::into_inner);
                branch.points[0].clear();
                branch
            })
        };
        let quarters: [Square; 4] = from_fn(|q| root.quadrant(q));
        let middle = root.middle();
        let middles: [(f32, f32); 4] = from_fn(|q| quarters[q].middle());
        let mut sums = Sums::default();
        let mut quarter_sums = [Sums::default(); 4];
        for (row, at) in y.as_chunks::<2>().0.iter().enumerate() {
            let (x, y) = (at[0], at[1]);
            let q = quadrant(x, y, middle) & 3;
            sums.add(x, y);
            quarter_sums[q].add(x, y);
            let b = q * 4 + quadrant(x, y, middles[q]);
            branches[b % BRANCHES].points[0].push(Point {
                x,
                y,
                row: row as u32,
            });
        }

        self.top.clear();
        if !root.splits(self.n) {
            // At most one point: it lies in some branch, and is the whole tree.
            if let Some(b) = (0..BRANCHES).find(|&b| !branches[b].points[0].is_empty()) {
                branches[b].square = root;
                self.top.push(Top::Branch(b));
            }
            return;
        }
        self.top.push(Top::Cell(0, root.cell(&sums)));
        for (q, quarter) in quarters.iter().enumerate() {
            let split = quarter.splits(quarter_sums[q].count);
            if split {
                self.top.push(Top::Cell(1, quarter.cell(&quarter_sums[q])));
            }
            for sub in 0..4 {
                let b = q * 4 + sub;
                if !branches[b].points[0].is_empty() {
                    // A quarter with a single point is that point, not a cell around it.
                    branches[b].square = if split {
                        quarter.quadrant(sub)
                    } else {
                        *quarter
                    };
                    self.top.push(Top::Branch(b));
                }
            }
        }
    }

    /// Builds branch `branch` of the last [`split`](Self::split); each may have a thread of its
    /// own.
    pub(crate) fn grow(&self, branch: usize) {
        own(&self.branches[branch]).grow();
    }

    /// Puts the top and the branches together in the walk's order.
    pub(crate) fn join(&mut self) {
        self.cells.clear();
        for &top in &self.top {
            match top {
                Top::Cell(depth, cell) => self.cells.open(depth, cell),
                Top::Branch(b) => {
                    let branch = own(&self.branches[b]);
                    self.cells.close(branch.square.depth);
                    self.cells.append(&branch.cells);
                }
            }
        }
        self.cells.close(0);
    }

    /// The rows in the walk's order: neighbours in it are close together.
    pub(crate) fn order(&self) -> &[u32] {
        &self.cells.order
    }

    /// The repulsion of the points `first..first + out.len()` of [`Self::order`].
    pub(crate) fn repel_lot(&self, first: usize, out: &mut [Repulsion]) {
        for (g, out) in out.chunks_mut(LANES).enumerate() {
            let first = first + g * LANES;
            let mut seats = [0u32; LANES];
            // A short last group repeats its last point.
            for (l, seat) in seats.iter_mut().enumerate() {
                *seat = self.cells.seat[first + l.min(out.len() - 1)];
            }
            let (x, y, z) = self.walk(&seats);
            for (l, out) in out.iter_mut().enumerate() {
                *out = Repulsion {
                    x: x[l],
                    y: y[l],
                    z: z[l],
                };
            }
        }
    }

    /// `repel`: the repulsion of point `i` alone (the tests' view of one point).
    pub fn repel(&self, i: usize) -> Repulsion {
        let slot = self
            .order()
            .iter()
            .position(|&row| row as usize == i)
            .expect("a point of the tree");
        let mut out = [Repulsion::default()];
        self.repel_lot(slot, &mut out);
        out[0]
    }

    /// The walk of the [`LANES`] points in the cells `seats`, each leaving out itself.
    #[inline]
    fn walk(&self, seats: &[u32; LANES]) -> ([f32; LANES], [f32; LANES], [f32; LANES]) {
        const ZERO: f32 = 0.0;
        let lane = |g: usize, of: &dyn Fn(&Cell) -> f32| {
            F4::new(from_fn(
                |l| of(&self.cells.cells[seats[g * 4 + l] as usize]),
            ))
        };
        let ix: [F4; GROUPS] = from_fn(|g| lane(g, &|c| c.x));
        let iy: [F4; GROUPS] = from_fn(|g| lane(g, &|c| c.y));
        let own: [U4; GROUPS] = from_fn(|g| U4::new(from_fn(|l| seats[g * 4 + l])));
        let mut rx = [F4::splat(ZERO); GROUPS];
        let mut ry = rx;
        let mut rz = rx;
        // Where each lane goes on: at or behind the walk's cell while it takes part, ahead of it
        // while it skips a cell another lane opened.
        let mut from = [U4::splat(0); GROUPS];
        let mut at = 0usize;
        while let Some(cell) = self.cells.cells.get(at) {
            let here = U4::splat(at as u32);
            let next = U4::splat(cell.next);
            // The Kotlin adds the 1 of `1 + d^2` first for a point and last for a cell, which
            // rounds differently; adding the 0 in the other place is exact.
            let point = cell.limit == POINT;
            let (first, last) = if point { (1.0, 0.0) } else { (0.0, 1.0) };
            let (first, last) = (F4::splat(first), F4::splat(last));
            let always = U4::splat(if point { u32::MAX } else { 0 });
            let (x, y) = (F4::splat(cell.x), F4::splat(cell.y));
            let (limit, count) = (F4::splat(cell.limit), F4::splat(cell.count));
            let mut opened = U4::splat(0);
            for g in 0..GROUPS {
                let dx = ix[g] - x;
                let dy = iy[g] - y;
                let squared = first + dx * dx + dy * dy;
                // A cell containing the point is as good as never taken: its centre of mass is
                // within side * sqrt(2).
                let far = limit.less(F4::splat(THETA * THETA) * squared).or(always);
                let away = from[g].above(here);
                let taken = far.without(away);
                let w = F4::splat(1.0) / (squared + last);
                let weight = count * w;
                let ww = weight * w;
                // Adding +0.0 changes nothing: these sums start at +0.0 and so are never -0.0.
                let counted = taken.without(own[g].equal(here));
                rz[g] = rz[g] + weight.keep(counted);
                rx[g] = rx[g] + (ww * dx).keep(counted);
                ry[g] = ry[g] + (ww * dy).keep(counted);
                from[g] = next.and(taken).or(from[g].without(taken));
                opened = opened.or(U4::splat(u32::MAX).without(far.or(away)));
            }
            // A lane that is away skipped a cell around this one, so it comes back no earlier
            // than this cell's end.
            at = if opened.any() {
                at + 1
            } else {
                cell.next as usize
            };
        }
        let array = |v: [F4; GROUPS]| from_fn(|l| v[l / 4].array()[l % 4]);
        (array(rx), array(ry), array(rz))
    }
}
