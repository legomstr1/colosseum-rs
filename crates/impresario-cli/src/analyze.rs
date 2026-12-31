//! A short report on a saved game: how the scores came about, how one
//! player's win chance moved, and which of their decisions mattered.
//!
//! Win chances come from playing the position out many times with new luck and
//! the bot in every seat, so they assume bot-level play from there on.

use impresario_bot_live_input::LiveInputAgent;
use impresario_engine::agent::Agent;
use impresario_engine::event::{PhaseKind, ScoreBreakdown};
use impresario_engine::{Action, Assets, Game, GameConfig, GameEvent, Phase, PlayerId, TradeTerms};
use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Decisions listed, and turning points outside the player's control.
const DECISIONS: usize = 8;
const TURNING_POINTS: usize = 5;
/// The strongest candidates are measured again with this many times the
/// games and fresh luck, so a lucky first sample doesn't make the list.
const RECHECKED: usize = 10;
const RECHECK_FACTOR: u64 = 4;
/// Smaller changes in win chance aren't worth a line.
const MIN_SWING: f64 = 0.02;

#[derive(serde::Deserialize)]
struct Save {
    seats: Vec<String>,
    seed: u64,
    history: Vec<Action>,
    #[serde(default)]
    house_rules: Vec<String>,
}

/// With `--bots`: alternatives to the bots' moves get a quick look with this
/// many games each, and the most promising are rechecked.
const SCREEN_GAMES: u64 = 32;
const BOT_RECHECKED: usize = 12;
/// Points of lead are less noisy than wins, so screening counts them too.
const LEAD_WEIGHT: f64 = 0.03;

/// One simulated finish, for one player.
struct Finish {
    won: bool,
    /// Their best show minus the best rival's.
    lead: i64,
    /// Their best show: its program and score.
    program: u8,
    score: ScoreBreakdown,
}

/// A decision where the player and the bot differ, or a trade answer turned around.
struct Fork {
    step: usize,
    actor: PlayerId,
    round: u32,
    before: Game,
    played: Action,
    other: Action,
    swing: Swing,
}

/// What the played action gained over the other one.
#[derive(Clone)]
struct Swing {
    win: f64,
    /// Standard error of `win`.
    error: f64,
    lead: f64,
    /// Where the player's own best show gained or lost points.
    detail: String,
}

impl Swing {
    fn is_clear(&self) -> bool {
        self.win.abs() >= MIN_SWING && self.win.abs() > 2.0 * self.error
    }
}

struct Checkpoint {
    label: String,
    win: f64,
    lead: f64,
}

/// A rival's producing turn, or the player's own dice, and the win chance around it.
struct Turn {
    round: u32,
    what: String,
    before: f64,
    after: f64,
}

pub fn run(config: Arc<GameConfig>, file: &Path, seat: Option<usize>, games: u64, bots: bool) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let save: Save = serde_json::from_str(&text).map_err(|e| format!("{} is not a saved game: {e}", file.display()))?;
    let n = save.seats.len();
    let me = match seat {
        Some(s) if (1..=n).contains(&s) => PlayerId(s - 1),
        Some(s) => return Err(format!("there is no seat {s}: the game has {n} players")),
        None => PlayerId(save.seats.iter().position(|s| s == "human").unwrap_or(0)),
    };
    let config = match save.house_rules.is_empty() {
        true => config,
        false => Arc::new(config.with_house_rules(&save.house_rules).map_err(|e| e.to_string())?),
    };
    report(config, &save, me, games, bots)
}

fn report(config: Arc<GameConfig>, save: &Save, me: PlayerId, games: u64, bots: bool) -> Result<String, String> {
    let n = save.seats.len();
    let mut game = Game::new(config, n, save.seed).map_err(|e| e.to_string())?;
    let mut advisor = LiveInputAgent::new(1);
    let mut shows: Vec<Vec<(u32, u8, ScoreBreakdown)>> = vec![Vec::new(); n];
    let mut checkpoints: Vec<Checkpoint> = Vec::new();
    let mut turns: Vec<Turn> = Vec::new();
    let mut forks: Vec<Fork> = Vec::new();
    let mut bot_forks: Vec<Fork> = Vec::new();
    let mut phase = None;
    let mut turn_events: Vec<GameEvent> = Vec::new();
    let mut turn_start = None;

    for (step, played) in save.history.iter().enumerate() {
        eprint!("\rmove {}/{}", step + 1, save.history.len());
        let actor = game.current_player().ok_or("the saved game goes on after its end")?;
        let round = game.round();
        let kind = game.phase().kind();
        if phase != Some((round, kind)) {
            phase = Some((round, kind));
            if matches!(kind, Some(PhaseKind::Investing | PhaseKind::Trading | PhaseKind::Producing)) {
                let (win, lead) = summary(&finishes(&game, None, me, games, 0));
                checkpoints.push(Checkpoint { label: format!("R{round} {}", kind.expect("not over")), win, lead });
            }
        }
        if kind == Some(PhaseKind::Producing) && turn_start.is_none() {
            turn_start = Some(summary(&finishes(&game, None, me, games, 0)).0);
        }

        if actor == me {
            let legal = game.legal_actions();
            let advice = advisor.choose_action(&game, &legal);
            let other = if advice != *played {
                Some(advice)
            } else {
                match played {
                    Action::AcceptTrade => Some(Action::RejectTrade),
                    Action::RejectTrade => Some(Action::AcceptTrade).filter(|a| legal.contains(a)),
                    _ => None,
                }
            };
            // Old saves can hold moves that aren't legal any more.
            if let Some(other) = other.filter(|_| game.is_legal(played)) {
                let swing = compare(&game, played, &other, me, games, 0);
                if swing.win != 0.0 {
                    forks.push(Fork { step, actor, round, before: game.clone(), played: played.clone(), other, swing });
                }
            }
        }

        if bots && actor != me && save.seats[actor.0] != "human" && game.is_legal(played) {
            bot_forks.extend(alternatives(&game, played).into_iter().map(|other| Fork {
                step,
                actor,
                round,
                before: game.clone(),
                played: played.clone(),
                other,
                swing: Swing { win: 0.0, error: 0.0, lead: 0.0, detail: String::new() },
            }));
        }

        let events = game
            .apply_saved(played.clone())
            .map_err(|e| format!("move {}: {e}\nThe game may be from an older version of the rules.", step + 1))?;
        let mut turn_over = false;
        for e in &events {
            match e {
                GameEvent::EventProduced { player, program, breakdown, .. } => {
                    shows[player.0].push((round, *program, breakdown.clone()));
                    turn_over = true;
                }
                GameEvent::EventSkipped { .. } => turn_over = true,
                _ => {}
            }
        }
        if kind == Some(PhaseKind::Producing) {
            turn_events.extend(events);
            let after_roll = actor == me && *played == Action::RollDice;
            if after_roll || turn_over {
                let after = summary(&finishes(&game, None, me, games, 0)).0;
                let before = turn_start.replace(after).expect("set at the turn's start");
                // The player's own noble moves are decisions, not luck.
                if after_roll || actor != me {
                    turns.push(Turn { round, what: turn_line(&turn_events), before, after });
                }
                turn_events.clear();
            }
            if turn_over && !matches!(game.phase(), Phase::Producing(_)) {
                turn_start = None;
            }
        }
    }

    forks.sort_by(|a, b| b.swing.win.abs().total_cmp(&a.swing.win.abs()));
    forks.truncate(RECHECKED);
    for (i, f) in forks.iter_mut().enumerate() {
        eprint!("\rrechecking {}  ", i + 1);
        f.swing = compare(&f.before, &f.played, &f.other, me, games * RECHECK_FACTOR, games);
    }
    let bot_forks = bots.then(|| bot_mistakes(bot_forks, games));
    eprintln!("\r                              \r");
    forks.retain(|f| f.swing.is_clear());
    forks.sort_by(|a, b| b.swing.win.abs().total_cmp(&a.swing.win.abs()));
    forks.truncate(DECISIONS);

    turns.retain(|t| (t.after - t.before).abs() >= 2.0 * MIN_SWING);
    turns.sort_by(|a, b| (b.after - b.before).abs().total_cmp(&(a.after - a.before).abs()));
    turns.truncate(TURNING_POINTS);

    Ok(render(&game, save, me, games, &shows, &checkpoints, &turns, &forks, bot_forks.as_deref()))
}

// ---- The bots' moves ---------------------------------------------------------

/// The legal moves a bot could have made instead, less the ones that only
/// repeat others (every bid amount) or are never worth it. Trade offers are
/// open-ended, so other offers aren't among them.
fn alternatives(game: &Game, played: &Action) -> Vec<Action> {
    let legal = game.legal_actions();
    let lowest = |pick: fn(&Action) -> Option<u32>| legal.iter().filter_map(pick).min();
    let lowest_bid = lowest(|a| if let Action::Bid { amount } = a { Some(*amount) } else { None });
    let lowest_opening = lowest(|a| if let Action::StartAuction { bid, .. } = a { Some(*bid) } else { None });
    legal
        .iter()
        .filter(|a| *a != played)
        .filter(|a| match a {
            Action::Bid { amount } => Some(*amount) == lowest_bid && !matches!(played, Action::Bid { .. }),
            Action::StartAuction { bid, .. } => Some(*bid) == lowest_opening,
            Action::MedalMoveNoble { .. } => game.is_last_round(),
            Action::ProduceEvent { medals, .. } => *medals == 0,
            Action::SkipEvent => false,
            _ => true,
        })
        .cloned()
        .collect()
}

/// The bots' moves that did clearly worse than an alternative, worst first.
fn bot_mistakes(mut forks: Vec<Fork>, games: u64) -> Vec<Fork> {
    eprint!("\rchecking {} bot moves  ", forks.len());
    let screened = parallel(&forks, |f| compare_here(f, SCREEN_GAMES, 0));
    for (f, swing) in forks.iter_mut().zip(screened) {
        f.swing = swing;
    }
    let promise = |f: &Fork| -(f.swing.win + LEAD_WEIGHT * f.swing.lead);
    forks.sort_by(|a, b| promise(b).total_cmp(&promise(a)));
    // The best alternative to each move, and each alternative once a round:
    // cashing in a token is open at every step.
    let mut kept: Vec<Fork> = Vec::new();
    for f in forks {
        let seen = |k: &Fork| k.step == f.step || (k.actor, k.round, &k.other) == (f.actor, f.round, &f.other);
        if promise(&f) > 0.0 && kept.len() < BOT_RECHECKED && !kept.iter().any(seen) {
            kept.push(f);
        }
    }
    let rechecked = parallel(&kept, |f| compare_here(f, games * RECHECK_FACTOR, SCREEN_GAMES));
    for (f, swing) in kept.iter_mut().zip(rechecked) {
        f.swing = swing;
    }
    kept.retain(|f| f.swing.win < 0.0 && f.swing.is_clear());
    kept.sort_by(|a, b| a.swing.win.total_cmp(&b.swing.win));
    kept
}

/// `compare` on the current thread, for running many side by side.
fn compare_here(f: &Fork, games: u64, offset: u64) -> Swing {
    let play = |a: &Action| (0..games).map(|i| finish(&f.before, Some(a), f.actor, offset + i)).collect::<Vec<_>>();
    swing(&play(&f.played), &play(&f.other))
}

// ---- Simulation ------------------------------------------------------------

/// Plays `game` to the end `games` times, starting with `first` if given.
/// Finish `i` always gets the same luck, so two actions can be compared game
/// by game. `offset` picks a different set of games.
fn finishes(game: &Game, first: Option<&Action>, me: PlayerId, games: u64, offset: u64) -> Vec<Finish> {
    let luck: Vec<u64> = (offset..offset + games).collect();
    parallel(&luck, |&l| finish(game, first, me, l))
}

/// `f` of every item, in order, on every core.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut all: Vec<(usize, R)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    while let Some((i, item)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
                        out.push((i, f(item)));
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("a playout failed")).collect()
    });
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

fn finish(game: &Game, first: Option<&Action>, me: PlayerId, luck: u64) -> Finish {
    let mut game = game.with_new_luck(luck);
    let mut agents: Vec<LiveInputAgent> = (0..game.num_players() as u64)
        .map(|i| LiveInputAgent::new(luck.wrapping_mul(31).wrapping_add(i)))
        .collect();
    let mut first = first.cloned();
    let (mut program, mut score) = (0, ScoreBreakdown::default());
    while let Some(p) = game.current_player() {
        let action = first.take().unwrap_or_else(|| agents[p.0].choose_action(&game, &game.legal_actions()));
        for e in game.apply(action).expect("a legal action") {
            if let GameEvent::EventProduced { player, program: id, breakdown, .. } = e
                && player == me
                && breakdown.total() > score.total()
            {
                (program, score) = (id, breakdown);
            }
        }
    }
    let best = |p: PlayerId| i64::from(game.player(p).best_score);
    let rival = game.players().iter().filter(|p| p.id != me).map(|p| best(p.id)).max().unwrap_or(0);
    Finish { won: game.ranking()[0] == me, lead: best(me) - rival, program, score }
}

fn mean(all: &[Finish], f: impl Fn(&Finish) -> f64) -> f64 {
    all.iter().map(f).sum::<f64>() / all.len() as f64
}

/// Win chance and average lead.
fn summary(all: &[Finish]) -> (f64, f64) {
    (mean(all, |f| f64::from(u8::from(f.won))), mean(all, |f| f.lead as f64))
}

fn compare(game: &Game, played: &Action, other: &Action, me: PlayerId, games: u64, offset: u64) -> Swing {
    let play = |a| finishes(game, Some(a), me, games, offset);
    swing(&play(played), &play(other))
}

fn swing(played: &[Finish], other: &[Finish]) -> Swing {
    let ((win_a, lead_a), (win_b, lead_b)) = (summary(played), summary(other));
    let win = win_a - win_b;
    let n = played.len() as f64;
    let won = |f: &Finish| f64::from(u8::from(f.won));
    let squares: f64 = played.iter().zip(other).map(|(x, y)| (won(x) - won(y) - win).powi(2)).sum();
    Swing { win, error: (squares / (n - 1.0)).sqrt() / n.sqrt(), lead: lead_a - lead_b, detail: detail(played, other) }
}

/// What changed: "own show -2.1 (base -4.1, tickets +2.0), best rival +3.0;
/// best show #25 (80%), not #29 (61%)".
fn detail(played: &[Finish], other: &[Finish]) -> String {
    type Part = (&'static str, fn(&ScoreBreakdown) -> u32);
    let parts: [Part; 7] = [
        ("base", |b| b.base),
        ("programs", |b| b.previous_programs),
        ("tickets", |b| b.season_tickets),
        ("stars", |b| b.stars),
        ("nobles", |b| b.nobles),
        ("podiums", |b| b.podiums),
        ("medals", |b| b.medals),
    ];
    let own = |all: &[Finish], f: fn(&ScoreBreakdown) -> u32| mean(all, |x| f64::from(f(&x.score)));
    let changes: Vec<String> = parts
        .iter()
        .map(|(name, f)| (name, own(played, *f) - own(other, *f)))
        .filter(|(_, d)| d.abs() >= 0.5)
        .map(|(name, d)| format!("{name} {d:+.1}"))
        .collect();
    let usual = |all: &[Finish]| {
        let count = |id: u8| all.iter().filter(|f| f.program == id).count();
        let id = all.iter().map(|f| f.program).max_by_key(|&id| (count(id), id)).unwrap_or(0);
        (id, 100 * count(id) / all.len().max(1))
    };
    let ((a, share_a), (b, share_b)) = (usual(played), usual(other));
    let total = |all: &[Finish]| mean(all, |f| f64::from(f.score.total()));
    let own_change = total(played) - total(other);
    let rival_change = own_change - (summary(played).1 - summary(other).1);
    let parts = if changes.is_empty() { String::new() } else { format!(" ({})", changes.join(", ")) };
    let change = format!("own show {own_change:+.1}{parts}, best rival {rival_change:+.1}");
    if a == b {
        format!("{change}; best show #{a} ({share_a}% v {share_b}%)")
    } else {
        format!("{change}; best show #{a} ({share_a}%), not #{b} ({share_b}%)")
    }
}

// ---- The report ------------------------------------------------------------

/// A producing turn in a line: the dice, where nobles went and the score.
fn turn_line(events: &[GameEvent]) -> String {
    let parts: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            GameEvent::EventProduced { player, spectators, .. } => Some(format!("{player} scored {spectators}")),
            GameEvent::DiceRolled { .. } | GameEvent::NobleMoved { .. } | GameEvent::EventSkipped { .. } => {
                Some(e.to_string())
            }
            _ => None,
        })
        .collect();
    parts.join("; ")
}

/// One side of a trade: "2 Horse and 6 coins".
fn side(tokens: &Assets, coins: u32) -> String {
    match (tokens.is_empty(), coins) {
        (_, 0) => tokens.to_string(),
        (true, _) => format!("{coins} coins"),
        (false, _) => format!("{tokens} and {coins} coins"),
    }
}

/// The action with what it was about: the offer answered or the tokens bid on.
fn describe(game: &Game, action: &Action) -> String {
    let trade = |t: &TradeTerms| {
        format!("{} for {}", side(&t.give, t.give_coins), side(&t.receive, t.receive_coins))
    };
    match (action, game.phase()) {
        (Action::AcceptTrade, Phase::Trading { offer: Some(o), .. }) => {
            format!("Accept {}'s offer of {}", o.from, trade(&o.terms))
        }
        (Action::RejectTrade, Phase::Trading { offer: Some(o), .. }) => {
            format!("Reject {}'s offer of {}", o.from, trade(&o.terms))
        }
        (Action::CounterTrade { terms }, _) => format!("Counter with {}", trade(terms)),
        (Action::ProposeTrade { to, terms }, _) => format!("Offer {to} {}", trade(terms)),
        (Action::Bid { .. } | Action::PassBid, Phase::Acquiring(a)) => {
            let market = a.auction.as_ref().map(|a| a.market);
            let tokens: Assets = market.into_iter().flat_map(|m| game.markets()[m].iter().copied()).collect();
            format!("{} ({tokens})", game.describe_action(action))
        }
        _ => game.describe_action(action),
    }
}

#[allow(clippy::too_many_arguments)]
fn render(
    game: &Game,
    save: &Save,
    me: PlayerId,
    games: u64,
    shows: &[Vec<(u32, u8, ScoreBreakdown)>],
    checkpoints: &[Checkpoint],
    turns: &[Turn],
    forks: &[Fork],
    bot_forks: Option<&[Fork]>,
) -> String {
    let mut out = String::new();
    let o = &mut out;
    let state = if game.is_over() { "finished" } else { "unfinished" };
    let _ = writeln!(o, "# Game {} ({state}), report for {me}\n", save.seed);

    let _ = writeln!(o, "## Standings");
    for (place, p) in game.ranking().into_iter().enumerate() {
        let player = game.player(p);
        let _ = writeln!(o, "{}. {p} ({}): {}", place + 1, save.seats[p.0], player.best_score);
        if let Some((round, program, b)) = shows[p.0].iter().rev().max_by_key(|s| s.2.total()) {
            let name = game.config().event(*program).map_or("", |e| e.name.as_str());
            let _ = writeln!(o, "   R{round} {name}: {b}");
        }
        let scores: Vec<String> = shows[p.0].iter().map(|s| s.2.total().to_string()).collect();
        let _ = writeln!(
            o,
            "   shows {}; {} podiums, {} season tickets, {} stars, {} coins",
            scores.join(", "),
            player.podiums,
            player.season_tickets,
            game.stars_held(p),
            player.coins
        );
    }

    let _ = writeln!(o, "\n## {me}'s win chance (average lead over the best rival)");
    for c in checkpoints {
        let _ = writeln!(o, "{:<14} {:>4.0}%  {:+.1}", c.label, 100.0 * c.win, c.lead);
    }

    let _ = writeln!(o, "\n## Turning points outside {me}'s control");
    if turns.is_empty() {
        let _ = writeln!(o, "None stood out.");
    }
    for t in turns {
        let _ = writeln!(o, "- R{} {:.0}% -> {:.0}%: {}", t.round, 100.0 * t.before, 100.0 * t.after, t.what);
    }

    for (title, good) in [("Best decisions", true), ("Costliest decisions", false)] {
        let _ = writeln!(o, "\n## {title}");
        let mut any = false;
        for f in forks.iter().filter(|f| (f.swing.win > 0.0) == good) {
            any = true;
            // Turning down an offer is the obvious alternative to taking it.
            let instead = match (&f.played, &f.other) {
                (Action::AcceptTrade, Action::RejectTrade) | (Action::RejectTrade, Action::AcceptTrade) => String::new(),
                _ => format!("\n  instead of: {}", describe(&f.before, &f.other)),
            };
            let _ = writeln!(
                o,
                "- R{} {:+.0} points of win chance (±{:.0}), {:+.1} lead: {}{instead}\n  {}",
                f.round,
                100.0 * f.swing.win,
                200.0 * f.swing.error,
                f.swing.lead,
                describe(&f.before, &f.played),
                f.swing.detail
            );
        }
        if !any {
            let _ = writeln!(o, "None stood out.");
        }
    }

    if let Some(bot_forks) = bot_forks {
        let _ = writeln!(o, "\n## Bot moves an alternative beat (win chance and lead are the bot's own)");
        if bot_forks.is_empty() {
            let _ = writeln!(o, "None stood out.");
        }
        for f in bot_forks {
            let _ = writeln!(
                o,
                "- move {} R{} {} {:+.0} points (±{:.0}), {:+.1} lead: {}\n  better: {}\n  {}",
                f.step + 1,
                f.round,
                f.actor,
                100.0 * f.swing.win,
                200.0 * f.swing.error,
                f.swing.lead,
                describe(&f.before, &f.played),
                describe(&f.before, &f.other),
                f.swing.detail
            );
        }
    }

    let _ = writeln!(
        o,
        "\nWin chances are from {games} bot-played finishes per position ({} for decisions). They assume bot-level\n\
         play afterwards, and only moves that differ from the bot's, plus answers to trades, are tested.\n\
         The last line of each is what the move changed on average: the player's best show and the best rival's.",
        games * RECHECK_FACTOR
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = include_str!("../../bots/live-input/tests/fixtures/online_game_1.json");

    /// The last moves of a real game, so the test stays quick.
    #[test]
    fn a_comparison_repeats_and_an_action_ties_with_itself() {
        let save: Save = serde_json::from_str(GAME).unwrap();
        let config = Arc::new(GameConfig::embedded());
        let game = Game::replay(config, save.seats.len(), save.seed, &save.history[..187]).unwrap();
        let me = game.current_player().unwrap();
        let (yes, no) = (Action::AcceptTrade, Action::RejectTrade);
        let same = compare(&game, &yes, &yes, me, 20, 0);
        assert_eq!((same.win, same.lead), (0.0, 0.0));
        assert!(same.detail.starts_with("own show +0.0, best rival +0.0"), "{}", same.detail);
        let (a, b) = (compare(&game, &yes, &no, me, 20, 0), compare(&game, &yes, &no, me, 20, 0));
        assert_eq!((a.win, a.lead, a.error), (b.win, b.lead, b.error));
    }

    #[test]
    fn new_luck_changes_only_what_is_unseen() {
        let game = Game::new(Arc::new(GameConfig::embedded()), 4, 5).unwrap();
        let other = game.with_new_luck(99);
        assert_ne!(game.bag(), other.bag());
        let sorted = |g: &Game| {
            let mut bag = g.bag().to_vec();
            bag.sort_unstable();
            bag
        };
        assert_eq!(sorted(&game), sorted(&other));
        assert_eq!((game.players(), game.markets(), game.phase()), (other.players(), other.markets(), other.phase()));
    }
}
