//! Sweep harness: plays each variant on the same game seeds (common random
//! numbers) against a fixed field and reports win rate, placement and score.
//!
//! cargo run --release -p impresario-bot-live-input --example sweep -- \
//!     --games 4000 --sizes 4 --field core --seats 1 \
//!     --variants "core;core{plan=TEPE}"
//!
//! Agent spec: `core{k=v,...}`, live-input with param overrides, or `person`,
//! a stand-in for people (`people/mod.rs`). `--field` is
//! a list of specs separated by `|`; opponents are drawn from it per seat.

#[path = "people/mod.rs"]
mod people;

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::rng::Rng;
use impresario_engine::{Game, GameConfig};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn split_spec(spec: &str) -> (&str, &str) {
    match spec.find('{') {
        Some(i) => (&spec[..i], spec[i + 1..].trim_end_matches('}')),
        None => (spec, ""),
    }
}

fn make(spec: &str, seed: u64) -> Box<dyn Agent> {
    let (kind, over) = split_spec(spec.trim());
    match kind {
        "core" => {
            let p = Params::default().with_overrides(over).unwrap_or_else(|e| panic!("{spec}: {e}"));
            Box::new(CoreAgent::with_params(seed, p))
        }
        "person" => Box::new(people::Person::new(seed)),
        _ => panic!("unknown agent {spec}"),
    }
}

static DONE: AtomicUsize = AtomicUsize::new(0);
static TRADES: AtomicUsize = AtomicUsize::new(0);
static MONEY: AtomicUsize = AtomicUsize::new(0);
static COINS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default, Clone)]
struct Stat {
    n: f64,
    wins: f64,
    place: f64,
    score: f64,
    field_score: f64,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let games: usize = get("--games").map_or(2000, |s| s.parse().unwrap());
    let sizes: Vec<usize> = get("--sizes").unwrap_or("4".into()).split(',').map(|s| s.parse().unwrap()).collect();
    let field: Vec<String> = get("--field").unwrap_or("core".into()).split('|').map(String::from).collect();
    let seats: usize = get("--seats").map_or(1, |s| s.parse().unwrap());
    let seed0: u64 = get("--seed").map_or(1000, |s| s.parse().unwrap());
    let threads: usize = get("--threads").map_or(16, |s| s.parse().unwrap());
    let variants: Vec<String> = get("--variants").unwrap_or("core".into()).split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();

    let config = Arc::new(GameConfig::embedded());
    let jobs: Vec<(usize, usize)> = (0..variants.len()).flat_map(|v| (0..games).map(move |g| (v, g))).collect();
    let next = AtomicUsize::new(0);
    let stats = Mutex::new(vec![Stat::default(); variants.len()]);
    // Per variant and game: our seats' mean wins, placement and score.
    let paired = Mutex::new(vec![vec![[0f64; 3]; games]; variants.len()]);
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let j = next.fetch_add(1, Ordering::Relaxed);
                let Some(&(v, g)) = jobs.get(j) else { break };
                let gseed = seed0 + g as u64;
                let mut rng = Rng::new(gseed ^ 0x005E_ED0F_5EA7);
                let n = sizes[rng.below(sizes.len())];
                // Candidate seats: a rotating block, so every seat position is covered.
                let first = rng.below(n);
                let mine: Vec<usize> = (0..seats.min(n)).map(|k| (first + k) % n).collect();
                let specs: Vec<String> = (0..n)
                    .map(|i| if mine.contains(&i) { variants[v].clone() } else { field[rng.below(field.len())].clone() })
                    .collect();
                let mut game = Game::new(config.clone(), n, gseed).unwrap();
                let mut agents: Vec<Box<dyn Agent>> =
                    specs.iter().enumerate().map(|(i, sp)| make(sp, gseed.wrapping_mul(31).wrapping_add(i as u64))).collect();
                let mut steps = 0;
                while let Some(p) = game.current_player() {
                    let legal = game.legal_actions();
                    let a = agents[p.0].choose_action(&game, &legal);
                    if a == impresario_engine::Action::AcceptTrade
                        && let impresario_engine::Phase::Trading { offer: Some(o), .. } = game.phase()
                    {
                        let money = o.terms.give_coins > 0 || o.terms.receive_coins > 0;
                        TRADES.fetch_add(1, Ordering::Relaxed);
                        if money {
                            MONEY.fetch_add(1, Ordering::Relaxed);
                            COINS.fetch_add((o.terms.give_coins + o.terms.receive_coins) as usize, Ordering::Relaxed);
                        }
                    }
                    if let Err(e) = game.apply(a.clone()) {
                        panic!("{} chose illegal {a:?}: {e:?} (seed {gseed})", specs[p.0]);
                    }
                    steps += 1;
                    assert!(steps < 200_000, "runaway game seed {gseed}");
                }
                let ranking = game.ranking();
                let others: Vec<f64> =
                    (0..n).filter(|i| !mine.contains(i)).map(|i| game.players()[i].best_score as f64).collect();
                let field_mean = others.iter().sum::<f64>() / others.len().max(1) as f64;
                let done = DONE.fetch_add(1, Ordering::Relaxed) + 1;
                if done.is_multiple_of(20) {
                    eprintln!("  {done} / {} games ({:.0}s)", jobs.len(), start.elapsed().as_secs_f64());
                }
                let mut st = stats.lock().unwrap();
                for &i in &mine {
                    let pos = ranking.iter().position(|p| p.0 == i).unwrap();
                    let e = &mut st[v];
                    e.n += 1.0;
                    e.wins += (pos == 0) as u8 as f64;
                    e.place += 1.0 - pos as f64 / (n - 1) as f64;
                    e.score += game.players()[i].best_score as f64;
                    e.field_score += field_mean;
                    let share = 1.0 / mine.len() as f64;
                    let one = [(pos == 0) as u8 as f64, 1.0 - pos as f64 / (n - 1) as f64, game.players()[i].best_score as f64];
                    let mut pairs = paired.lock().unwrap();
                    for (sum, x) in pairs[v][g].iter_mut().zip(one) {
                        *sum += share * x;
                    }
                }
            });
        }
    });
    let st = stats.into_inner().unwrap();
    println!(
        "{} games x {} variants, sizes {:?}, field {:?}, {} seat(s), {:.0}s",
        games,
        variants.len(),
        sizes,
        field,
        seats,
        start.elapsed().as_secs_f64()
    );
    let (t, m, c) = (TRADES.load(Ordering::Relaxed), MONEY.load(Ordering::Relaxed), COINS.load(Ordering::Relaxed));
    println!("trades accepted: {t} ({:.2}/game), with money: {m} (avg {:.1} coins)", t as f64 / jobs.len() as f64, c as f64 / m.max(1) as f64);
    println!("{:>7} {:>6} {:>6} {:>7} {:>7}  variant", "win%", "±se", "place", "score", "field");
    for (v, e) in st.iter().enumerate() {
        let w = e.wins / e.n;
        let se = (w * (1.0 - w) / e.n).sqrt();
        println!(
            "{:>6.2}% {:>5.2}% {:>6.3} {:>7.2} {:>7.2}  {}",
            100.0 * w,
            100.0 * se,
            e.place / e.n,
            e.score / e.n,
            e.field_score / e.n,
            variants[v]
        );
    }
    let pairs = paired.into_inner().unwrap();
    for v in 1..variants.len() {
        // The same seeds, so the difference per game has far less noise.
        let diff = |k: usize| {
            let d: Vec<f64> = (0..games).map(|g| pairs[v][g][k] - pairs[0][g][k]).collect();
            let mean = d.iter().sum::<f64>() / games as f64;
            let var = d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (games as f64 - 1.0).max(1.0);
            (mean, (var / games as f64).sqrt())
        };
        let changed = (0..games).filter(|&g| pairs[v][g] != pairs[0][g]).count();
        let ((w, wse), (pl, plse), (s, sse)) = (diff(0), diff(1), diff(2));
        println!(
            "{} against {}: win {:+.2} (se {:.2}), place {pl:+.4} (se {plse:.4}), score {s:+.2} (se {sse:.2}), {changed} games differ",
            variants[v], variants[0], 100.0 * w, 100.0 * wse
        );
    }
}
