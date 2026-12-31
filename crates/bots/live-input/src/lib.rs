//! Live-input: an Impresario bot built from what live games against people
//! showed. See `core` for the heuristic and `params` for its numbers.

mod core;
mod lookahead;
#[doc(hidden)]
pub mod net;
mod params;

pub use crate::core::Core;
pub use params::Params;

use impresario_engine::agent::Agent;
use impresario_engine::{Action, Game};

pub struct LiveInputAgent(pub Core);

/// Games played out per choice: more made no clear difference.
const LOOKAHEAD_GAMES: usize = 16;

/// The same bot, by the name the tuning harness and tests use.
pub type CoreAgent = LiveInputAgent;

impl LiveInputAgent {
    pub fn new(seed: u64) -> Self {
        Self::with_params(seed, Params::default())
    }

    /// The bot at its best: it plays its choices out before the decisions that
    /// matter most, which takes some tens of milliseconds each. `new` doesn't.
    pub fn looking_ahead(seed: u64) -> Self {
        Self::with_params(seed, Params { lookahead_games: LOOKAHEAD_GAMES, ..Params::default() })
    }

    pub fn with_params(seed: u64, p: Params) -> Self {
        LiveInputAgent(Core::new(seed, p))
    }
}

impl Agent for LiveInputAgent {
    fn name(&self) -> String {
        "live-input".into()
    }

    fn choose_action(&mut self, game: &Game, legal: &[Action]) -> Action {
        self.0.choose(game, legal)
    }

    fn play_fast(&mut self) {
        self.0.stop_looking_ahead();
    }
}
