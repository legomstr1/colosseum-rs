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
//!
//! Slow variants: `--stop 3` plays in batches of 100 games and stops once every
//! variant's win rate is that many standard errors from the first's. Looking
//! often needs a higher bar than 2. `--cache FILE` keeps every game's result, so
//! a baseline is played once per build (results are tied to this program file).

#[path = "people/mod.rs"]
mod people;

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::rng::Rng;
use impresario_engine::{Game, GameConfig};
use std::collections::HashMap;
use std::io::Write;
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

/// Our seats' wins, placement and score in one game, then the others' score.
type Outcome = [f64; 4];

/// Games between looks at the results with `--stop`.
const BATCH: usize = 100;

/// Mean and standard error of variant `v`'s difference from the first.
fn against_first(results: &[Vec<Outcome>], v: usize, k: usize) -> (f64, f64) {
    let d: Vec<f64> = results[v].iter().zip(&results[0]).map(|(x, y)| x[k] - y[k]).collect();
    let n = d.len() as f64;
    let mean = d.iter().sum::<f64>() / n;
    let var = d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    (mean, (var / n).sqrt())
}

/// Tells builds apart, so that a changed bot never reuses old results.
fn this_program() -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    std::fs::read(std::env::current_exe().unwrap()).unwrap().hash(&mut h);
    h.finish()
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
    let variants: Vec<String> =
        get("--variants").unwrap_or("core".into()).split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();

    let stop: Option<f64> = get("--stop").map(|s| s.parse().unwrap());
    let cache = get("--cache");

    let config = Arc::new(GameConfig::embedded());
    let program = if cache.is_some() { this_program() } else { 0 };
    let key = |v: usize, gseed: u64| format!("{program:x} {} {field:?} {sizes:?} {seats} {gseed}", variants[v]);
    let known: HashMap<String, Outcome> = cache
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.lines().filter_map(|l| serde_json::from_str::<(String, Outcome)>(l).ok()).collect())
        .unwrap_or_default();
    let file = cache.map(|f| Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap()));
    let start = std::time::Instant::now();
    let mut results: Vec<Vec<Outcome>> = vec![vec![]; variants.len()];
    while results[0].len() < games {
        let from = results[0].len();
        let to = if stop.is_some() { (from + BATCH).min(games) } else { games };
        // By game first, so that variants finish together.
        let jobs: Vec<(usize, usize)> = (from..to).flat_map(|g| (0..variants.len()).map(move |v| (v, g))).collect();
        let next = AtomicUsize::new(0);
        let batch = Mutex::new(vec![vec![[0f64; 4]; to - from]; variants.len()]);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let j = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(v, g)) = jobs.get(j) else { break };
                        if let Some(one) = known.get(&key(v, seed0 + g as u64)) {
                            batch.lock().unwrap()[v][g - from] = *one;
                            continue;
                        }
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
                        let others: Vec<f64> = (0..n).filter(|i| !mine.contains(i)).map(|i| game.players()[i].best_score as f64).collect();
                        let field_mean = others.iter().sum::<f64>() / others.len().max(1) as f64;
                        let done = DONE.fetch_add(1, Ordering::Relaxed) + 1;
                        if done.is_multiple_of(20) {
                            eprintln!("  {done} / {} games ({:.0}s)", games * variants.len(), start.elapsed().as_secs_f64());
                        }
                        let mut one = [0.0, 0.0, 0.0, field_mean];
                        for &i in &mine {
                            let pos = ranking.iter().position(|p| p.0 == i).unwrap();
                            let seat = [(pos == 0) as u8 as f64, 1.0 - pos as f64 / (n - 1) as f64, game.players()[i].best_score as f64];
                            one.iter_mut().zip(seat).for_each(|(sum, x)| *sum += x / mine.len() as f64);
                        }
                        if let Some(file) = &file {
                            writeln!(file.lock().unwrap(), "{}", serde_json::to_string(&(key(v, gseed), one)).unwrap()).unwrap();
                        }
                        batch.lock().unwrap()[v][g - from] = one;
                    }
                });
            }
        });
        for (all, new) in results.iter_mut().zip(batch.into_inner().unwrap()) {
            all.extend(new);
        }
        if let Some(z) = stop
            && variants.len() > 1
            && (1..variants.len()).all(|v| matches!(against_first(&results, v, 0), (w, se) if w.abs() > z * se))
        {
            break;
        }
    }
    let games = results[0].len();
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
    println!(
        "trades accepted: {t} ({:.2}/game), with money: {m} (avg {:.1} coins)",
        t as f64 / DONE.load(Ordering::Relaxed).max(1) as f64,
        c as f64 / m.max(1) as f64
    );
    println!("{:>7} {:>6} {:>6} {:>7} {:>7}  variant", "win%", "±se", "place", "score", "field");
    for (v, all) in results.iter().enumerate() {
        let mean = |k: usize| all.iter().map(|o| o[k]).sum::<f64>() / games as f64;
        let w = mean(0);
        let se = (w * (1.0 - w) / games as f64).sqrt();
        println!("{:>6.2}% {:>5.2}% {:>6.3} {:>7.2} {:>7.2}  {}", 100.0 * w, 100.0 * se, mean(1), mean(2), mean(3), variants[v]);
    }
    for v in 1..variants.len() {
        // The same seeds, so the difference per game has far less noise.
        let changed = (0..games).filter(|&g| results[v][g][..3] != results[0][g][..3]).count();
        let [(w, wse), (pl, plse), (s, sse)] = [0, 1, 2].map(|k| against_first(&results, v, k));
        println!(
            "{} against {}: win {:+.2} (se {:.2}), place {pl:+.4} (se {plse:.4}), score {s:+.2} (se {sse:.2}), {changed} games differ",
            variants[v],
            variants[0],
            100.0 * w,
            100.0 * wse
        );
    }
}
