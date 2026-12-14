//! Which records a budgeted read keeps: about `budget` of them, spread over
//! the whole file, for a thumbnail that needn't draw them all.
//!
//! Not every k-th record: an organized scan (WIDTH x HEIGHT) can alias with
//! the stride, keeping some rows and none of the next. A record is kept when
//! a hash of its number falls under `budget / n`: the same records on every
//! read, in file order, and every column of a field-major file (PCD's
//! `binary_compressed`) keeps the same ones. That needs the true count: a
//! binary body that is shorter than its header says is an error anyway.
//! Where the count isn't known (the text formats), or may lie and the file
//! still be read (an ascii PCD or PLY body just ends: a stale POINTS after
//! an edit keeps 1 row in 500 of a file 500 times smaller than it claims),
//! reservoir sampling keeps a uniform sample of what is there, in one pass,
//! in no particular order.

// ========================================= Constants ========================================= {{{

/// `SplitMix64`'s increment: the golden ratio as a 64-bit fraction.
const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

// }}}

// ========================================== Sample =========================================== {{{

/// About `budget` of `n` records, each kept with the same chance.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    n: u64,
    budget: u64,
}

impl Sample {
    /// Every record when `budget` is None or not under `n`.
    pub(crate) fn new(n: usize, budget: Option<usize>) -> Self {
        Self {
            n: wide(n),
            budget: budget.map_or(u64::MAX, wide),
        }
    }

    /// Whether record `i` is kept.
    pub(crate) fn keeps(self, i: usize) -> bool {
        self.budget >= self.n || mix(wide(i)) % self.n < self.budget
    }

    /// The records there are when not all are kept: what a sample says it
    /// was drawn from.
    pub(crate) fn of(self) -> Option<usize> {
        (self.budget < self.n).then(|| usize::try_from(self.n).unwrap_or(usize::MAX))
    }

    /// Capacity for the records kept: `n`, or the budget with room for the
    /// chance to keep a few more (the count's spread is about its square
    /// root).
    pub(crate) fn most(self, n: usize) -> usize {
        let budget = usize::try_from(self.budget).unwrap_or(usize::MAX);
        n.min(budget.saturating_add(4 * budget.isqrt() + 16))
    }
}

// }}}

// ========================================= Reservoir ========================================= {{{

/// Where a record goes in a reservoir sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// after the others
    Push,
    /// in place of the one at that position
    Replace(usize),
}

impl Slot {
    /// Puts `x` in `v` where this slot says.
    pub(crate) fn put<T>(self, v: &mut Vec<T>, x: T) {
        match self {
            Self::Push => v.push(x),
            Self::Replace(j) => {
                if let Some(old) = v.get_mut(j) {
                    *old = x;
                }
            }
        }
    }
}

/// A uniform sample of at most `budget` records out of a count known only
/// at the end (algorithm R): the first `budget` are kept, then record `i`
/// replaces a random one with chance `budget / (i + 1)`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reservoir {
    budget: Option<usize>,
}

impl Reservoir {
    pub(crate) fn new(budget: Option<usize>) -> Self {
        Self { budget }
    }

    /// The records there were, `rows`, when some were left out.
    pub(crate) fn of(self, rows: usize) -> Option<usize> {
        self.budget.filter(|&b| rows > b).map(|_| rows)
    }

    /// Where record `i` goes, `kept` being taken; None to skip it. Decided
    /// before the record is parsed, so a skipped one costs nothing.
    pub(crate) fn slot(self, i: usize, kept: usize) -> Option<Slot> {
        let Some(budget) = self.budget.filter(|&b| kept >= b) else {
            return Some(Slot::Push);
        };
        let j = mix(wide(i)) % wide(i).saturating_add(1);
        usize::try_from(j).ok().filter(|&j| j < budget).map(Slot::Replace)
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// `SplitMix64`'s output function (Steele, Lea, Flood 2014): a well-spread
/// 64-bit hash of a counter.
fn mix(i: u64) -> u64 {
    let mut z = i.wrapping_add(GOLDEN);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

// }}}
