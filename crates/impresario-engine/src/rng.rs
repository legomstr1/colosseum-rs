//! A tiny seedable PRNG (SplitMix64). It lives inside `Game` so the whole
//! state, including future dice rolls and draws, is plain serializable data
//! and replays exactly from a seed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-ish integer in `0..n`. Panics if `n == 0`.
    pub fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "Rng::below(0)");
        (self.next_u64() % n as u64) as usize
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }

    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            Some(&items[self.below(items.len())])
        }
    }
}

/// A random seating for `n` players in the game with this seed: entry `i` is
/// who sits in seat `i`. Separate from the game's own RNG, so shuffling the
/// seats doesn't change the deal or the dice.
pub fn seat_order(n: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    Rng::new(Rng::new(!seed).next_u64()).shuffle(&mut order);
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_order_is_fair() {
        let mut counts = [[0; 4]; 4];
        for seed in 0..4000 {
            for (seat, who) in seat_order(4, seed).into_iter().enumerate() {
                counts[who][seat] += 1;
            }
        }
        // 1,000 expected in each, with a standard deviation of 27.
        assert!(counts.iter().flatten().all(|c| (850..1150).contains(c)), "{counts:?}");
        assert_eq!(seat_order(5, 9), seat_order(5, 9));
    }
}
