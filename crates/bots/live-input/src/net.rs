//! A small neural network that says who is winning at the start of a round,
//! so that a playout can stop there. `examples/train.rs` trains it on the
//! bot's own games.
//!
//! Every player is described alike and goes through the same first layer. A
//! second layer sees a player beside the mean and the most of its rivals, and
//! gives its strength (a softmax over the table is the chance to win) and the
//! lead it can expect.

use crate::core::{Ctx, coin_value, dice_outlook, event_points, missing, owned_top, plan_value, slack};
use crate::params::Params;
use impresario_engine::{Asset, Game};
use std::sync::OnceLock;

/// Points of lead per unit of the network's second output.
pub const LEAD: f32 = 20.0;

/// What the network sees of each player. `open` is how ready each is to trade.
pub fn features(p: &Params, game: &Game, open: &[f64]) -> Vec<Vec<f32>> {
    let n = game.num_players();
    let rules = game.rules();
    game.players()
        .iter()
        .map(|q| {
            let ctx = Ctx::new(p, game, q.id);
            let mut x: Vec<f64> = vec![];
            x.extend((2..=rules.num_rounds).map(|r| (game.round() == r) as u8 as f64));
            x.extend((3..=5).map(|k| (n == k) as u8 as f64));
            let turn = (q.id.0 + n - game.start_player().0) % n;
            x.extend((0..5).map(|t| (turn == t) as u8 as f64));
            x.push(open[q.id.0]);
            x.extend([q.coins, q.medals, q.podiums, q.loge as u32, q.season_tickets, q.arena.len as u32, q.best_score].map(f64::from));
            x.push(q.last_event.as_ref().map_or(0, |e| e.spectators) as f64);
            x.push(game.stars_held(q.id) as f64);
            x.extend(Asset::ALL.map(|a| q.assets.count(a) as f64));
            x.extend(Asset::ALL.map(|a| ctx.pool[a.index()]));
            let outlook = dice_outlook(game, q.id);
            x.extend([plan_value(&ctx, game, &q.assets), slack(&ctx, game) as f64, coin_value(&ctx, game), outlook.0, outlook.1.sqrt()]);
            let owned = owned_top(game, q.id, &ctx.tops).and_then(|id| game.config().event(id));
            x.extend([owned.is_some() as u8 as f64, owned.map_or(0.0, |d| event_points(d, &q.assets))]);
            // The events it could still produce, best first and by name.
            let mut fits: Vec<[f64; 3]> = vec![];
            for id in 1..=30 {
                let own = q.owns_program(id);
                let def = game.config().event(id).filter(|_| own || game.programs_for_sale().contains(&id));
                let points = def.map_or(0.0, |d| event_points(d, &q.assets));
                x.extend([points, own as u8 as f64]);
                if let Some(d) = def {
                    fits.push([points, missing(d, &q.assets).iter().map(|(_, k)| k as f64).sum(), if own { 0.0 } else { d.cost as f64 }]);
                }
            }
            fits.sort_by(|a, b| b[0].total_cmp(&a[0]));
            fits.resize(3, [0.0; 3]);
            x.extend(fits.concat());
            x.into_iter().map(|v| v as f32).collect()
        })
        .collect()
}

/// One layer: `weights` by output, then input.
#[derive(Clone, Default)]
pub struct Layer {
    pub weights: Vec<f32>,
    pub bias: Vec<f32>,
}

impl Layer {
    pub fn apply(&self, x: &[f32]) -> Vec<f32> {
        self.weights.chunks_exact(x.len()).zip(&self.bias).map(|(w, b)| b + dot(w, x)).collect()
    }
}

/// Eight sums side by side, which compilers turn into vector instructions.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0f32; 8];
    let ((a8, a_rest), (b8, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
    for (x, y) in a8.iter().zip(b8) {
        for i in 0..8 {
            sums[i] += x[i] * y[i];
        }
    }
    sums.iter().sum::<f32>() + rest
}

#[derive(Clone, Default)]
pub struct Net {
    /// Each input's mean and one over its spread.
    pub mean: Vec<f32>,
    pub scale: Vec<f32>,
    pub layers: [Layer; 3],
}

/// The numbers on the way through, which training needs again.
pub struct Pass {
    pub x: Vec<Vec<f32>>,
    pub seen: Vec<Vec<f32>>,
    pub beside: Vec<Vec<f32>>,
    pub hidden: Vec<Vec<f32>>,
    pub out: Vec<Vec<f32>>,
    /// Chance to win.
    pub chance: Vec<f32>,
}

fn relu(mut v: Vec<f32>) -> Vec<f32> {
    v.iter_mut().for_each(|x| *x = x.max(0.0));
    v
}

impl Net {
    pub fn run(&self, features: &[Vec<f32>]) -> Pass {
        let x: Vec<Vec<f32>> =
            features.iter().map(|f| f.iter().zip(&self.mean).zip(&self.scale).map(|((x, m), s)| ((x - m) * s).clamp(-6.0, 6.0)).collect()).collect();
        let seen: Vec<Vec<f32>> = x.iter().map(|x| relu(self.layers[0].apply(x))).collect();
        let n = seen.len();
        let beside: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                let rivals = || (0..n).filter(move |&j| j != i);
                let mean = (0..seen[i].len()).map(|k| rivals().map(|j| seen[j][k]).sum::<f32>() / (n - 1) as f32);
                let most = (0..seen[i].len()).map(|k| rivals().map(|j| seen[j][k]).fold(0.0, f32::max));
                seen[i].iter().copied().chain(mean).chain(most).collect()
            })
            .collect();
        let hidden: Vec<Vec<f32>> = beside.iter().map(|b| relu(self.layers[1].apply(b))).collect();
        let out: Vec<Vec<f32>> = hidden.iter().map(|h| self.layers[2].apply(h)).collect();
        let top = out.iter().map(|o| o[0]).fold(f32::NEG_INFINITY, f32::max);
        let e: Vec<f32> = out.iter().map(|o| (o[0] - top).exp()).collect();
        let sum: f32 = e.iter().sum();
        let chance = e.iter().map(|x| x / sum).collect();
        Pass { x, seen, beside, hidden, out, chance }
    }

    /// Three sizes (inputs, first and second layer), then every number.
    pub fn to_bytes(&self) -> Vec<u8> {
        let sizes = [self.mean.len(), self.layers[0].bias.len(), self.layers[1].bias.len()].map(|n| n as f32);
        let layers = self.layers.iter().flat_map(|l| l.weights.iter().chain(&l.bias));
        sizes.iter().chain(&self.mean).chain(&self.scale).chain(layers).flat_map(|x| x.to_le_bytes()).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Net> {
        let all: Vec<f32> = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let sizes = all.get(..3)?;
        let (inputs, a, b) = (sizes[0] as usize, sizes[1] as usize, sizes[2] as usize);
        let mut at = 3;
        let mut take = |n: usize| {
            at += n;
            all.get(at - n..at).map(<[f32]>::to_vec)
        };
        let (mean, scale) = (take(inputs)?, take(inputs)?);
        let mut layer = |i: usize, o: usize| Some(Layer { weights: take(i * o)?, bias: take(o)? });
        Some(Net { mean, scale, layers: [layer(inputs, a)?, layer(3 * a, b)?, layer(b, 2)?] })
    }

    /// The trained network.
    pub fn trained() -> &'static Net {
        static NET: OnceLock<Net> = OnceLock::new();
        NET.get_or_init(|| Net::from_bytes(include_bytes!("net.bin")).expect("a trained network"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Core;
    use impresario_engine::GameConfig;
    use std::sync::Arc;

    /// Chances add up, and the final round's favourite usually wins.
    #[test]
    fn knows_who_is_winning() {
        let config = Arc::new(GameConfig::embedded());
        let p = Params::default();
        let mut right = 0;
        for seed in 0..40 {
            let mut game = Game::new(config.clone(), 4, 700 + seed).unwrap();
            let mut bots: Vec<Core> = (0..4).map(|i| Core::new(seed * 4 + i, p.clone())).collect();
            let mut favourite = None;
            while let Some(q) = game.current_player() {
                if favourite.is_none() && game.is_last_round() {
                    let chance = Net::trained().run(&features(&p, &game, &[1.0; 4])).chance;
                    assert!((chance.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{chance:?}");
                    favourite = (0..4).max_by(|&a, &b| chance[a].total_cmp(&chance[b]));
                }
                let a = bots[q.0].choose(&game, &game.legal_actions());
                game.apply(a).unwrap();
            }
            right += (favourite == Some(game.ranking()[0].0)) as u32;
        }
        assert!(right >= 22, "{right} of 40");
    }
}
