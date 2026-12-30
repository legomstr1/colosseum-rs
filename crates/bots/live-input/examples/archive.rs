//! Checks the bot against people's games. FILE is a JSON list of saved games
//! (`{seats, seed, history}`), such as rows of the online archive.
//!
//! cargo run --release -p impresario-bot-live-input --example archive -- FILE --rates
//! ... --decisions "" --games 60
//!
//! `--rates`: how often people do what the bot would (for `people/mod.rs`).
//! `--decisions`: plays the variant's choice and the plain bot's (without
//! looking ahead) out wherever
//! they differ in those games, with stand-ins for people in people's seats.

#[path = "people/mod.rs"]
mod people;

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::{Action, Game, GameConfig, Phase, PlayerId};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(serde::Deserialize)]
struct Save {
    seats: Vec<String>,
    seed: u64,
    history: Vec<Action>,
}

impl Save {
    fn is_person(&self, q: PlayerId) -> bool {
        self.seats[q.0] == "human"
    }

    /// Calls `f` with every position and the action taken there; returns the end.
    fn replay(&self, config: &Arc<GameConfig>, mut f: impl FnMut(&Game, &Action)) -> Game {
        let mut game = Game::new(config.clone(), self.seats.len(), self.seed).unwrap();
        for a in &self.history {
            f(&game, a);
            game.apply_saved(a.clone()).unwrap();
        }
        game
    }
}

fn params(spec: &str) -> Params {
    Params::default().with_overrides(spec).unwrap_or_else(|e| panic!("{spec}: {e}"))
}

/// The bot without looking ahead.
fn plain(seed: u64) -> CoreAgent {
    CoreAgent::with_params(seed, Params { lookahead_games: 0, ..Params::default() })
}

fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut all: Vec<(usize, R)> = std::thread::scope(|s| {
        let work = || {
            let mut out = vec![];
            while let Some((i, x)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
                out.push((i, f(x)));
            }
            out
        };
        let handles: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get())).map(|_| s.spawn(work)).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

fn kind(game: &Game, a: &Action) -> String {
    let what = match (game.phase(), a) {
        (Phase::Trading { offer: Some(_), .. }, Action::AcceptTrade) => "answer: accept",
        (Phase::Trading { offer: Some(_), .. }, _) => "answer: no",
        (Phase::Trading { .. }, Action::ProposeTrade { .. }) => "turn: offer",
        (Phase::Trading { .. }, _) => "turn: end",
        (Phase::Acquiring(q), Action::Bid { .. }) if q.auction.is_some() => "auction: bid",
        (Phase::Acquiring(q), _) if q.auction.is_some() => "auction: pass",
        (Phase::Acquiring(_), Action::StartAuction { market, .. }) => return format!("open: {market}"),
        (Phase::Acquiring(_), _) => "open: other",
        (Phase::Investing { .. }, Action::BuyProgram { program }) if game.is_last_round() => return format!("final event: {program}"),
        _ => "",
    };
    what.into()
}

fn rates(saves: &[Save], config: &Arc<GameConfig>) {
    // Times people and stand-ins made each choice, by what the bot would do.
    let mut n: BTreeMap<(String, String), [u32; 2]> = BTreeMap::new();
    for (k, s) in saves.iter().enumerate() {
        let mut bots: Vec<_> = (0..s.seats.len()).map(|i| plain(i as u64)).collect();
        let mut stand_ins: Vec<_> = (0..s.seats.len()).map(|i| people::Person::new((k * 10 + i) as u64)).collect();
        s.replay(config, |g, a| {
            let me = g.current_player().unwrap();
            let legal = g.legal_actions();
            let bot = kind(g, &bots[me.0].choose_action(g, &legal));
            let third = stand_ins[me.0].choose_action(g, &legal);
            if !s.is_person(me) || bot.is_empty() {
                return;
            }
            let numbered = |k: &str| k.starts_with("open: ") || k.starts_with("final event: ");
            for (who, did) in [kind(g, a), kind(g, &third)].into_iter().enumerate() {
                let key = if numbered(&bot) && numbered(&did) {
                    let same = if bot == did { "same" } else { "another" };
                    (bot.split(':').next().unwrap().into(), same.into())
                } else {
                    (bot.clone(), did)
                };
                n.entry(key).or_default()[who] += 1;
            }
        });
    }
    println!("{:<18} {:<18} people  stand-ins", "the bot would", "they did");
    n.iter().filter(|((_, d), _)| !d.is_empty()).for_each(|((b, d), k)| println!("{b:<18} {d:<18} {:>6} {:>10}", k[0], k[1]));
}

fn finish(game: &Game, first: &Action, me: PlayerId, people: &[bool], luck: u64) -> [f64; 2] {
    let mut game = game.with_new_luck(luck);
    let seed = |i: usize| luck.wrapping_mul(31).wrapping_add(i as u64);
    let mut agents: Vec<Box<dyn Agent>> = (0..people.len())
        .map(|i| if people[i] && i != me.0 { Box::new(people::Person::new(seed(i))) as Box<dyn Agent> } else { Box::new(plain(seed(i))) })
        .collect();
    let mut first = Some(first.clone());
    while let Some(q) = game.current_player() {
        let a = first.take().unwrap_or_else(|| agents[q.0].choose_action(&game, &game.legal_actions()));
        game.apply(a).unwrap();
    }
    let best = game.players().iter().filter(|q| q.id != me).map(|q| q.best_score).max().unwrap();
    [(game.ranking()[0] == me) as u8 as f64, game.player(me).best_score as f64 - best as f64]
}

fn decisions(saves: &[Save], config: &Arc<GameConfig>, spec: &str, games: u64) {
    let per_game = parallel(saves, |s| {
        let mut new: Vec<_> = (0..s.seats.len()).map(|i| CoreAgent::with_params(i as u64, params(spec))).collect();
        let mut old: Vec<_> = (0..s.seats.len()).map(|i| plain(i as u64)).collect();
        let mut forks = vec![];
        let people: Vec<bool> = (0..s.seats.len()).map(|i| s.is_person(PlayerId(i))).collect();
        s.replay(config, |g, _| {
            let me = g.current_player().unwrap();
            let legal = g.legal_actions();
            let (a, b) = (new[me.0].choose_action(g, &legal), old[me.0].choose_action(g, &legal));
            if a != b {
                forks.push((g.clone(), me, a, b, people.clone()));
            }
        });
        forks
    });
    let moves: usize = saves.iter().map(|s| s.history.len()).sum();
    let forks: Vec<_> = per_game.into_iter().flatten().collect();
    let swings = parallel(&forks, |(g, me, a, b, people)| {
        let mut d = [0.0; 2];
        for l in 0..games {
            let (x, y) = (finish(g, a, *me, people, l + 7_000_000), finish(g, b, *me, people, l + 7_000_000));
            (0..2).for_each(|k| d[k] += (x[k] - y[k]) / games as f64);
        }
        d
    });
    let mut by: BTreeMap<String, Vec<[f64; 2]>> = BTreeMap::new();
    for ((g, _, a, b, _), d) in forks.iter().zip(&swings) {
        let name = |x: &Action| kind(g, x).split(':').next().unwrap().to_string();
        let k = if name(b).is_empty() { name(a) } else { name(b) };
        by.entry(if k.is_empty() { "other".into() } else { k }).or_default().push(*d);
        by.entry("all".into()).or_default().push(*d);
    }
    println!("{spec}: differs in {} of {moves} moves", forks.len());
    for (k, d) in by {
        let n = d.len() as f64;
        let stat = |i: usize| {
            let m = d.iter().map(|x| x[i]).sum::<f64>() / n;
            (m, (d.iter().map(|x| (x[i] - m).powi(2)).sum::<f64>() / (n - 1.0).max(1.0) / n).sqrt())
        };
        let ((w, we), (l, le)) = (stat(0), stat(1));
        println!("  {k:<12} {n:>4} moves: win {:+.2} (se {:.2}), lead {l:+.2} (se {le:.2}) each", 100.0 * w, 100.0 * we);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let saves: Vec<Save> = serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
    let config = Arc::new(GameConfig::embedded());
    if args.iter().any(|a| a == "--rates") {
        rates(&saves, &config);
    }
    if let Some(specs) = get("--decisions") {
        let games = get("--games").map_or(60, |s| s.parse().unwrap());
        specs.split(';').for_each(|s| decisions(&saves, &config, s, games));
    }
}
