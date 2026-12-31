//! Trains the network in `src/net.rs` on the bot's own games.
//!
//! cargo run --release -p impresario-bot-live-input --example train -- \
//!     games FILE --games 100000 --threads 8 --seed 1
//! cargo run --release -p impresario-bot-live-input --example train -- \
//!     fit FILE [FILE...] --epochs 8 --threads 8 --out crates/bots/live-input/src/net.bin
//!
//! `games` saves every round start of each game, with who won and by how much.
//! Seats are the bot, the bot not trading, or the stand-in for people, and
//! now and then make a random move, so the network sees odd positions too.

#[path = "people/mod.rs"]
mod people;

use impresario_bot_live_input::net::{LEAD, Layer, Net, features};
use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::rng::Rng;
use impresario_engine::{Game, GameConfig, Phase};
use std::io::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Percent of moves made at random, trading aside.
const RANDOM: usize = 2;
/// What the lead's squared error counts for beside the winner's.
const LEAD_WEIGHT: f32 = 0.5;

/// A round start: each player's features and lead, and the winner.
struct Sample {
    x: Vec<Vec<f32>>,
    lead: Vec<f32>,
    winner: usize,
}

fn play(config: &Arc<GameConfig>, seed: u64) -> Vec<Sample> {
    let mut rng = Rng::new(seed ^ 0x7EA_C4E5);
    let n = 3 + rng.below(3);
    let mut game = Game::new(config.clone(), n, seed).unwrap();
    let plain = Params::default();
    let mut open = vec![1.0; n];
    let mut agents: Vec<Box<dyn Agent>> = vec![];
    for (i, open) in open.iter_mut().enumerate() {
        let seed = seed.wrapping_mul(31).wrapping_add(i as u64);
        agents.push(match rng.below(10) {
            0..3 => {
                *open = 0.0;
                Box::new(CoreAgent::with_params(seed, Params { trades: false, ..plain.clone() }))
            }
            3..5 => {
                *open = 0.5;
                Box::new(people::Person::new(seed))
            }
            _ => Box::new(CoreAgent::new(seed)),
        });
    }
    let mut out = vec![];
    let mut round = game.round();
    while let Some(q) = game.current_player() {
        if game.round() != round {
            round = game.round();
            out.push(Sample { x: features(&plain, &game, &open), lead: vec![], winner: 0 });
        }
        let legal = game.legal_actions();
        let random = !matches!(game.phase(), Phase::Trading { .. }) && rng.below(100) < RANDOM;
        let a = if random { rng.choose(&legal).unwrap().clone() } else { agents[q.0].choose_action(&game, &legal) };
        game.apply(a).unwrap();
    }
    let score = |i: usize| game.players()[i].best_score as f32;
    let lead: Vec<f32> = (0..n).map(|i| (score(i) - (0..n).filter(|&j| j != i).map(score).fold(0.0, f32::max)) / LEAD).collect();
    for s in &mut out {
        s.winner = game.ranking()[0].0;
        s.lead = lead.clone();
    }
    out
}

fn save(s: &Sample, out: &mut Vec<u8>) {
    let head = [s.x.len() as f32, s.x[0].len() as f32, s.winner as f32];
    out.extend(head.iter().chain(&s.lead).chain(s.x.iter().flatten()).flat_map(|v| v.to_le_bytes()));
}

fn load(file: &str) -> Vec<Sample> {
    let bytes = std::fs::read(file).unwrap();
    let mut all = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b));
    let mut out = vec![];
    while let Some(n) = all.next() {
        let (n, k, winner) = (n as usize, all.next().unwrap() as usize, all.next().unwrap() as usize);
        let lead = all.by_ref().take(n).collect();
        out.push(Sample { lead, winner, x: (0..n).map(|_| all.by_ref().take(k).collect()).collect() });
    }
    out
}

/// Adds the gradient of a layer whose outputs' gradients are `d`, and gives
/// the gradients of its inputs.
fn back(layer: &Layer, grad: &mut Layer, x: &[f32], d: &[f32]) -> Vec<f32> {
    let mut dx = vec![0.0; x.len()];
    for (o, &d) in d.iter().enumerate().filter(|(_, d)| **d != 0.0) {
        grad.bias[o] += d;
        let row = o * x.len()..(o + 1) * x.len();
        for (((g, w), x), dx) in grad.weights[row.clone()].iter_mut().zip(&layer.weights[row]).zip(x).zip(&mut dx) {
            *g += d * x;
            *dx += d * w;
        }
    }
    dx
}

/// Losses: the winner's log loss and the lead's squared error.
fn learn(net: &Net, grad: Option<&mut Net>, s: &Sample) -> [f64; 2] {
    let pass = net.run(&s.x);
    let n = s.x.len();
    let miss: Vec<f32> = (0..n).map(|i| pass.out[i][1] - s.lead[i]).collect();
    let loss = [-pass.chance[s.winner].max(1e-9).ln() as f64, miss.iter().map(|m| (m * m) as f64).sum::<f64>() / n as f64];
    let Some(grad) = grad else { return loss };
    let width = pass.seen[0].len();
    let mut seen = vec![vec![0f32; width]; n];
    for i in 0..n {
        let d = [pass.chance[i] - (i == s.winner) as u8 as f32, LEAD_WEIGHT * 2.0 * miss[i] / n as f32];
        let mut d = back(&net.layers[2], &mut grad.layers[2], &pass.hidden[i], &d);
        d.iter_mut().zip(&pass.hidden[i]).filter(|(_, h)| **h <= 0.0).for_each(|(d, _)| *d = 0.0);
        let d = back(&net.layers[1], &mut grad.layers[1], &pass.beside[i], &d);
        for k in 0..width {
            seen[i][k] += d[k];
            let rivals = || (0..n).filter(|&j| j != i);
            rivals().for_each(|j| seen[j][k] += d[width + k] / (n - 1) as f32);
            let most = rivals().max_by(|&a, &b| pass.seen[a][k].total_cmp(&pass.seen[b][k])).unwrap();
            seen[most][k] += d[2 * width + k];
        }
    }
    for i in 0..n {
        seen[i].iter_mut().zip(&pass.seen[i]).filter(|(_, h)| **h <= 0.0).for_each(|(d, _)| *d = 0.0);
        back(&net.layers[0], &mut grad.layers[0], &pass.x[i], &seen[i]);
    }
    loss
}

fn numbers(net: &mut Net) -> impl Iterator<Item = &mut f32> {
    net.layers.iter_mut().flat_map(|l| l.weights.iter_mut().chain(&mut l.bias))
}

fn zero(net: &Net) -> Net {
    let mut z = net.clone();
    numbers(&mut z).for_each(|x| *x = 0.0);
    z
}

/// The summed gradient and mean losses over `batch`.
fn over(net: &Net, batch: &[&Sample], threads: usize, train: bool) -> (Net, [f64; 2]) {
    let parts: Vec<(Net, [f64; 2])> = std::thread::scope(|s| {
        let hands: Vec<_> = batch
            .chunks(batch.len().div_ceil(threads))
            .map(|part| {
                s.spawn(move || {
                    let (mut grad, mut sum) = (zero(net), [0.0; 2]);
                    for one in part {
                        let l = learn(net, train.then_some(&mut grad), one);
                        sum = [sum[0] + l[0], sum[1] + l[1]];
                    }
                    (grad, sum)
                })
            })
            .collect();
        hands.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let (mut grad, mut sum) = (zero(net), [0.0; 2]);
    for (mut g, l) in parts {
        numbers(&mut grad).zip(numbers(&mut g)).for_each(|(a, b)| *a += *b);
        sum = [sum[0] + l[0], sum[1] + l[1]];
    }
    (grad, sum.map(|x| x / batch.len() as f64))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let number = |k: &str, d: usize| get(k).map_or(d, |s| s.parse().unwrap());
    let threads = number("--threads", 8);
    let files: Vec<&String> = args[1..].iter().take_while(|a| !a.starts_with("--")).collect();
    if args[0] == "games" {
        let (games, seed) = (number("--games", 1000), number("--seed", 1) as u64);
        let config = Arc::new(GameConfig::embedded());
        let file = Mutex::new(std::io::BufWriter::new(std::fs::File::create(files[0]).unwrap()));
        let next = AtomicU64::new(0);
        let saved = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    while let g = next.fetch_add(1, Ordering::Relaxed)
                        && g < games as u64
                    {
                        let mut out = vec![];
                        let samples = play(&config, seed * 1_000_000_000 + g);
                        samples.iter().for_each(|one| save(one, &mut out));
                        saved.fetch_add(samples.len(), Ordering::Relaxed);
                        file.lock().unwrap().write_all(&out).unwrap();
                    }
                });
            }
        });
        println!("{} positions from {games} games", saved.into_inner());
        return;
    }
    let samples: Vec<Sample> = files.iter().flat_map(|f| load(f)).collect();
    let inputs = samples[0].x[0].len();
    let (held, rest) = samples.split_at(samples.len() / 20);
    let held: Vec<&Sample> = held.iter().collect();
    let mut order: Vec<&Sample> = rest.iter().collect();
    let mut rng = Rng::new(5);
    let sizes = [inputs, number("--first", 64), number("--second", 32)];
    let mut start = |i: usize, o: usize| Layer {
        weights: (0..i * o).map(|_| (rng.below(20001) as f32 / 10000.0 - 1.0) * (3.0 / i as f32).sqrt()).collect(),
        bias: vec![0.0; o],
    };
    let layers = [start(sizes[0], sizes[1]), start(3 * sizes[1], sizes[2]), start(sizes[2], 2)];
    let players = || rest.iter().flat_map(|s| &s.x);
    let count = players().count() as f32;
    let mut mean = vec![0f32; inputs];
    players().for_each(|x| mean.iter_mut().zip(x).for_each(|(m, v)| *m += v / count));
    let mut var = vec![0f32; inputs];
    players().for_each(|x| var.iter_mut().zip(x.iter().zip(&mean)).for_each(|(s, (v, m))| *s += (v - m).powi(2) / count));
    let scale = var.iter().map(|v| if *v > 1e-6 { 1.0 / v.sqrt() } else { 0.0 }).collect();
    let mut net = Net { mean, scale, layers };
    println!("{} positions, {} held out, {inputs} inputs", order.len(), held.len());
    let even = held.iter().map(|s| (s.x.len() as f64).ln()).sum::<f64>() / held.len() as f64;
    println!("everyone alike: win loss {even:.4}");
    let (mut m, mut v) = (zero(&net), zero(&net));
    let (epochs, batch) = (number("--epochs", 8), 256);
    let steps = epochs * order.len().div_ceil(batch);
    let mut step = 0;
    let mut best = f64::INFINITY;
    for epoch in 1..=epochs {
        rng.shuffle(&mut order);
        let mut sum = 0.0;
        for part in order.chunks(batch) {
            let (mut grad, loss) = over(&net, part, threads, true);
            sum += loss[0] * part.len() as f64;
            step += 1;
            let rate = 0.002 * 0.5 * (1.0 + (std::f32::consts::PI * step as f32 / steps as f32).cos());
            let (c1, c2) = (1.0 - 0.9f32.powi(step), 1.0 - 0.999f32.powi(step));
            for (((w, g), m), v) in numbers(&mut net).zip(numbers(&mut grad)).zip(numbers(&mut m)).zip(numbers(&mut v)) {
                let g = *g / part.len() as f32;
                *m = 0.9 * *m + 0.1 * g;
                *v = 0.999 * *v + 0.001 * g * g;
                *w -= rate * (*m / c1 / ((*v / c2).sqrt() + 1e-8) + 0.01 * *w);
            }
        }
        let (_, [win, lead]) = over(&net, &held, threads, false);
        println!("epoch {epoch}: win loss {:.4}, held out {win:.4}, lead off by {:.2} points", sum / order.len() as f64, lead.sqrt() * LEAD as f64);
        if win < best {
            best = win;
            std::fs::write(get("--out").unwrap(), net.to_bytes()).unwrap();
        }
    }
    // How well the chances hold, and how far the net gets by round.
    let mut bins = [[0f64; 3]; 10];
    let mut rounds = std::collections::BTreeMap::<usize, [f64; 4]>::new();
    for s in &held {
        let chance = net.run(&s.x).chance;
        for (i, c) in chance.iter().enumerate() {
            let b = &mut bins[((c * 10.0) as usize).min(9)];
            *b = [b[0] + 1.0, b[1] + *c as f64, b[2] + (i == s.winner) as u8 as f64];
        }
        let r = rounds.entry(2 + s.x[0].iter().position(|v| *v == 1.0).unwrap()).or_default();
        let top = (0..chance.len()).max_by(|&a, &b| chance[a].total_cmp(&chance[b])).unwrap();
        *r = [r[0] + 1.0, r[1] - chance[s.winner].ln() as f64, r[2] + (s.x.len() as f64).ln(), r[3] + (top == s.winner) as u8 as f64];
    }
    bins.iter().filter(|b| b[0] > 0.0).for_each(|b| println!("says {:>5.1}%  wins {:>5.1}%  ({})", 100.0 * b[1] / b[0], 100.0 * b[2] / b[0], b[0]));
    rounds.iter().for_each(|(r, s)| println!("round {r}: win loss {:.4} (alike {:.4}), favourite wins {:.1}%", s[1] / s[0], s[2] / s[0], 100.0 * s[3] / s[0]));
}
