//! Decisions the bot got wrong in its first online games against people.

use impresario_bot_live_input::CoreAgent;
use impresario_engine::agent::Agent;
use impresario_engine::{Action, Asset, Game, GameConfig, PlayerId};
use std::sync::Arc;

const GAME_1: &str = include_str!("fixtures/online_game_1.json");
const GAME_2: &str = include_str!("fixtures/online_game_2.json");
const GAME_3: &str = include_str!("fixtures/online_game_3.json");

/// What the bot does after the first `step` actions, when `seat` is to act.
fn decide(save: &str, step: usize, seat: usize) -> Action {
    #[derive(serde::Deserialize)]
    struct Save {
        seats: Vec<String>,
        seed: u64,
        history: Vec<Action>,
    }
    let save: Save = serde_json::from_str(save).unwrap();
    let config = Arc::new(GameConfig::embedded());
    let game = Game::replay(config, save.seats.len(), save.seed, &save.history[..step]).unwrap();
    assert_eq!(game.current_player(), Some(PlayerId(seat)));
    CoreAgent::new(7).choose_action(&game, &game.legal_actions())
}

/// Round 4: both bots had 10 coins, 3 medals and gaps in their final event
/// that a market filled for 8, but passed to keep the money for that event.
#[test]
fn medals_back_a_useful_market_in_the_fourth_round() {
    for (step, seat) in [(176, 3), (184, 2)] {
        let action = decide(GAME_1, step, seat);
        assert!(matches!(action, Action::StartAuction { .. }), "seat {seat} chose {action:?}");
    }
}

/// The bot produced Drama Ultima (8) every round and never Naumachia (5),
/// which would have added its bonus to every later event.
#[test]
fn produces_its_second_starting_program() {
    let action = decide(GAME_2, 193, 3);
    assert!(matches!(action, Action::ProduceEvent { program: 5, .. }), "chose {action:?}");
}

/// A Lion for a Torch: the third Lion wins the bot the Lion star.
#[test]
fn accepts_a_trade_that_wins_a_star() {
    assert_eq!(decide(GAME_1, 187, 3), Action::AcceptTrade);
}

/// Seat 2 holds the Comedian star with exactly 3 Comedians, so asking it for
/// one costs it the star.
#[test]
fn does_not_ask_for_a_token_that_costs_the_partner_a_star() {
    let action = decide(GAME_1, 252, 3);
    let asks = matches!(&action, Action::ProposeTrade { to: PlayerId(2), terms } if terms.receive.count(Asset::Comedian) > 0);
    assert!(!asks, "chose {action:?}");
}

/// Final round, event already complete: three spare Lions for a Ship score
/// the bot nothing, and the Ship was traded on for the winner's last token.
#[test]
fn refuses_spares_in_the_final_round() {
    assert_eq!(decide(GAME_3, 251, 2), Action::RejectTrade);
}
