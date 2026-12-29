//! Decisions the bot got wrong in its first online games against people.

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::{Action, Asset, Game, GameConfig, PlayerId};
use std::sync::Arc;

const GAME_1: &str = include_str!("fixtures/online_game_1.json");
const GAME_2: &str = include_str!("fixtures/online_game_2.json");
const GAME_3: &str = include_str!("fixtures/online_game_3.json");

/// What the bot does after the first `step` actions, when `seat` is to act.
fn decide(save: &str, step: usize, seat: usize) -> Action {
    decide_with(Params::default(), save, step, seat)
}

fn decide_with(params: Params, save: &str, step: usize, seat: usize) -> Action {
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
    CoreAgent::with_params(7, params).choose_action(&game, &game.legal_actions())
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

/// A Lion for a Torch: the third Lion wins the bot the Lion star, so on its
/// own gain it accepts. But it gains 2 points and the other player about 8,
/// so it asks for more, in tokens.
#[test]
fn asks_for_more_when_a_trade_helps_the_rival_far_more() {
    let selfish = Params { rival_weight: 0.0, ..Params::default() };
    assert_eq!(decide_with(selfish, GAME_1, 187, 3), Action::AcceptTrade);
    let action = decide(GAME_1, 187, 3);
    let Action::CounterTrade { terms } = &action else { panic!("chose {action:?}") };
    assert!(terms.receive.count(Asset::Lion) == 1 && terms.receive.total() == 2, "chose {action:?}");
}

/// A Decoration for a Ship in the final round: worth about 5 to both sides.
#[test]
fn accepts_a_trade_that_is_good_for_both() {
    assert_eq!(decide(GAME_3, 253, 1), Action::AcceptTrade);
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

/// Round 1: the bot asked for a Torch and 15 coins in exchange for a Cage.
#[test]
fn does_not_ask_for_a_token_and_a_pile_of_coins() {
    let action = decide(GAME_1, 16, 2);
    let Action::ProposeTrade { terms, .. } = &action else { panic!("chose {action:?}") };
    assert!(terms.receive_coins <= 2, "chose {action:?}");
}
