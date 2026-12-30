//! Computer players. An agent sees the game and the legal actions and
//! returns one of them; it never has to check rules itself. The bots live in
//! `crates/bots`.

use crate::action::Action;
use crate::game::Game;

pub trait Agent {
    fn name(&self) -> String;
    /// Picks one of `legal` (never empty) for the current player.
    fn choose_action(&mut self, game: &Game, legal: &[Action]) -> Action;
    /// From now on, play quickly rather than as well as possible: many whole
    /// games are being played.
    fn play_fast(&mut self) {}
}

/// Plays a game to the end with one agent per seat.
pub fn play_out(game: &mut Game, agents: &mut [Box<dyn Agent>]) {
    while let Some(p) = game.current_player() {
        let legal = game.legal_actions();
        let action = agents[p.0].choose_action(game, &legal);
        game.apply(action).expect("agents choose legal actions");
    }
}
