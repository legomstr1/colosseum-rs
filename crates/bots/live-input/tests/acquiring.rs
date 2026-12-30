//! Decisions taken from real games.

use impresario_bot_live_input::CoreAgent;
use impresario_engine::agent::Agent;
use impresario_engine::{Action, Game, GameConfig};
use std::sync::Arc;

#[derive(serde::Deserialize)]
struct Save {
    seats: Vec<String>,
    seed: u64,
    history: Vec<Action>,
}

/// Final round, game 86dd16686c94cb4d: P3 was outbid for the market it
/// wanted and kept the initiative with 9 coins and nobody left to bid
/// against it. Markets 0 and 3 each hold an Emperor token (a medal, worth
/// 3 points at the final event), so opening one at the minimum is free
/// points. The bot used to pass.
#[test]
fn opens_an_uncontested_emperor_market_in_the_final_round() {
    let save: Save = serde_json::from_str(include_str!("fixtures/emperor_market.json")).unwrap();
    let config = Arc::new(GameConfig::embedded());
    let game = Game::replay(config, save.seats.len(), save.seed, &save.history[..277]).unwrap();
    assert_eq!(game.current_player().map(|p| p.0), Some(2));
    let legal = game.legal_actions();
    let action = CoreAgent::new(7).choose_action(&game, &legal);
    assert!(
        matches!(action, Action::StartAuction { market: 0 | 3, .. }),
        "expected to open an Emperor market, got {action:?}"
    );
}

/// The last turn of an online game: the Emperor stands just outside the last
/// player's arena, where a medal could bring it in after the dice (+7 points
/// for 3). The bot moved it away for a medal and lost by a point, though most
/// other moves won.
#[test]
fn keeps_the_emperor_within_a_medals_reach() {
    let save: Save = serde_json::from_str(include_str!("fixtures/emperor_just_outside.json")).unwrap();
    let mut game = Game::replay(Arc::new(GameConfig::embedded()), save.seats.len(), save.seed, &save.history).unwrap();
    let me = game.current_player().unwrap();
    let mut bot = CoreAgent::new(7);
    while game.current_player().is_some() {
        let action = bot.choose_action(&game, &game.legal_actions());
        game.apply(action).unwrap();
    }
    assert_eq!(game.player(me).best_score, 86);
    assert_eq!(game.ranking()[0], me);
}
