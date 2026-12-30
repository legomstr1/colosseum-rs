//! A short report on a saved game: how the scores came about, how one
//! player's win chance moved, and which of their decisions mattered.
//!
//! Win chances come from playing the position out many times with new luck and
//! the bot in every seat, so they assume bot-level play from there on.

use impresario_bot_live_input::LiveInputAgent;
use impresario_engine::agent::{play_out, Agent};
use impresario_engine::event::{PhaseKind, ScoreBreakdown};
use impresario_engine::{Action, Assets, Game, GameConfig, GameEvent, Phase, PlayerId, TradeTerms};
use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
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
}

/// One simulated finish: whether the player won, and their lead over the best rival.
type Finish = (bool, i64);

/// A decision where the player and the bot differ, or a trade answer turned around.
struct Fork {
    round: u32,
    before: Game,
    played: Action,
    other: Action,
    swing: Swing,
}

/// What the played action gained over the other one.
#[derive(Clone, Copy)]
struct Swing {
    win: f64,
    /// Standard error of `win`.
    error: f64,
    lead: f64,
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

pub fn run(config: Arc<GameConfig>, file: &Path, seat: Option<usize>, games: u64) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let save: Save = serde_json::from_str(&text).map_err(|e| format!("{} is not a saved game: {e}", file.display()))?;
    let n = save.seats.len();
    let me = match seat {
        Some(s) if (1..=n).contains(&s) => PlayerId(s - 1),
        Some(s) => return Err(format!("there is no seat {s}: the game has {n} players")),
        None => PlayerId(save.seats.iter().position(|s| s == "human").unwrap_or(0)),
    };
    report(config, &save, me, games)
}

fn report(config: Arc<GameConfig>, save: &Save, me: PlayerId, games: u64) -> Result<String, String> {
    let n = save.seats.len();
    let mut game = Game::new(config, n, save.seed).map_err(|e| e.to_string())?;
    let mut advisor = LiveInputAgent::new(1);
    let mut shows: Vec<Vec<(u32, u8, ScoreBreakdown)>> = vec![Vec::new(); n];
    let mut checkpoints: Vec<Checkpoint> = Vec::new();
    let mut turns: Vec<Turn> = Vec::new();
    let mut forks: Vec<Fork> = Vec::new();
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
                    forks.push(Fork { round, before: game.clone(), played: played.clone(), other, swing });
                }
            }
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
    eprintln!("\r                    \r");
    forks.retain(|f| f.swing.is_clear());
    forks.sort_by(|a, b| b.swing.win.abs().total_cmp(&a.swing.win.abs()));
    forks.truncate(DECISIONS);

    turns.retain(|t| (t.after - t.before).abs() >= 2.0 * MIN_SWING);
    turns.sort_by(|a, b| (b.after - b.before).abs().total_cmp(&(a.after - a.before).abs()));
    turns.truncate(TURNING_POINTS);

    Ok(render(&game, save, me, games, &shows, &checkpoints, &turns, &forks))
}

// ---- Simulation ------------------------------------------------------------

/// Plays `game` to the end `games` times, starting with `first` if given.
/// Finish `i` always gets the same luck, so two actions can be compared game
/// by game. `offset` picks a different set of games.
fn finishes(game: &Game, first: Option<&Action>, me: PlayerId, games: u64, offset: u64) -> Vec<Finish> {
    let next = AtomicU64::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut all: Vec<(u64, Finish)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= games {
                            return out;
                        }
                        out.push((i, finish(game, first, me, offset + i)));
                    }
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("a playout failed")).collect()
    });
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, f)| f).collect()
}

fn finish(game: &Game, first: Option<&Action>, me: PlayerId, luck: u64) -> Finish {
    let mut game = game.with_new_luck(luck);
    if let Some(a) = first {
        game.apply(a.clone()).expect("a legal action");
    }
    let mut agents: Vec<Box<dyn Agent>> = (0..game.num_players() as u64)
        .map(|i| Box::new(LiveInputAgent::new(luck.wrapping_mul(31).wrapping_add(i))) as Box<dyn Agent>)
        .collect();
    play_out(&mut game, &mut agents);
    let best = |p: PlayerId| game.player(p).best_score as i64;
    let rival = game.players().iter().filter(|p| p.id != me).map(|p| best(p.id)).max().unwrap_or(0);
    (game.ranking()[0] == me, best(me) - rival)
}

/// Win chance and average lead.
fn summary(all: &[Finish]) -> (f64, f64) {
    let n = all.len() as f64;
    let wins = all.iter().filter(|f| f.0).count() as f64;
    (wins / n, all.iter().map(|f| f.1 as f64).sum::<f64>() / n)
}

fn compare(game: &Game, played: &Action, other: &Action, me: PlayerId, games: u64, offset: u64) -> Swing {
    let a = finishes(game, Some(played), me, games, offset);
    let b = finishes(game, Some(other), me, games, offset);
    let ((win_a, lead_a), (win_b, lead_b)) = (summary(&a), summary(&b));
    let win = win_a - win_b;
    let n = games as f64;
    let squares: f64 = a
        .iter()
        .zip(&b)
        .map(|(x, y)| (f64::from(u8::from(x.0)) - f64::from(u8::from(y.0)) - win).powi(2))
        .sum();
    Swing { win, error: (squares / (n - 1.0)).sqrt() / n.sqrt(), lead: lead_a - lead_b }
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
                "- R{} {:+.0} points of win chance (±{:.0}), {:+.1} lead: {}{instead}",
                f.round,
                100.0 * f.swing.win,
                200.0 * f.swing.error,
                f.swing.lead,
                describe(&f.before, &f.played)
            );
        }
        if !any {
            let _ = writeln!(o, "None stood out.");
        }
    }

    let _ = writeln!(
        o,
        "\nWin chances are from {games} bot-played finishes per position ({} for decisions). They assume bot-level\n\
         play afterwards, and only moves that differ from the bot's, plus answers to trades, are tested.",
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
