//! Live-input plays only legal moves and finishes games at every table size,
//! and its parameter overrides parse.

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::{Agent, play_out};
use impresario_engine::{Action, Game, GameConfig};
use std::sync::Arc;

#[test]
fn core_plays_legal_games() {
    let config = Arc::new(GameConfig::embedded());
    for n in 3..=5 {
        for seed in 0..6u64 {
            let mut game = Game::new(config.clone(), n, seed * 13 + n as u64).unwrap();
            let mut agents: Vec<Box<dyn Agent>> = (0..n)
                .map(|i| Box::new(CoreAgent::new(seed + i as u64)) as Box<dyn Agent>)
                .collect();
            play_out(&mut game, &mut agents);
            assert!(game.is_over());
        }
    }
}

/// Looking ahead keeps to legal moves too, and leaves the choice to luck it
/// made up, not the game's own: the same bot in the same place agrees with
/// itself.
#[test]
fn looking_ahead_plays_legal_games() {
    let config = Arc::new(GameConfig::embedded());
    let p = Params { lookahead_games: 4, ..Params::default() };
    let play = |n: usize| {
        let mut game = Game::new(config.clone(), n, 40 + n as u64).unwrap();
        let mut agents: Vec<Box<dyn Agent>> =
            (0..n).map(|i| Box::new(CoreAgent::with_params(i as u64, p.clone())) as Box<dyn Agent>).collect();
        play_out(&mut game, &mut agents);
        assert!(game.is_over());
        game
    };
    for n in 3..=5 {
        assert_eq!(play(n).history(), play(n).history());
    }
}

/// The bot used to spend its SpecialEvent token and last coins on an extra
/// season ticket, then cash a medal to open a market the same round.
#[test]
fn an_extra_ticket_leaves_money_for_a_market() {
    let config = Arc::new(GameConfig::embedded());
    let mut played = 0;
    for seed in 0..20 {
        let mut game = Game::new(config.clone(), 4, seed).unwrap();
        let mut agents: Vec<_> = (0..4).map(CoreAgent::new).collect();
        while let Some(p) = game.current_player() {
            let action = agents[p.0].choose_action(&game, &game.legal_actions());
            if action == Action::PlaySpecialEvent {
                played += 1;
                let left = game.player(p).coins - game.rules().investing.season_ticket_cost;
                assert!(left >= game.rules().acquiring.minimum_opening_bid, "seed {seed}: {left} coins left");
            }
            game.apply(action).unwrap();
        }
    }
    assert!(played > 0);
}

#[test]
fn overrides_parse() {
    let p = Params::default().with_overrides("fill_per_round=0.8,plan=TEPE,money_trades=false,price_ladder=3/6").unwrap();
    assert_eq!(p.fill_per_round, 0.8);
    assert_eq!(p.plan, "TEPE");
    assert!(!p.money_trades);
    assert_eq!(p.price_ladder, vec![3, 6]);
    assert!(Params::default().with_overrides("nope=1").is_err());
}
