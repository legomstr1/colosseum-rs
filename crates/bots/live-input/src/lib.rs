//! Live-input: an Impresario bot built from what live games against people
//! showed. See `core` for the heuristic and `params` for its numbers.

mod core;
mod params;

pub use crate::core::Core;
pub use params::Params;

use impresario_engine::agent::Agent;
use impresario_engine::{Action, Game};

pub struct LiveInputAgent(pub Core);

/// The same bot, by the name the tuning harness and tests use.
pub type CoreAgent = LiveInputAgent;

impl LiveInputAgent {
    pub fn new(seed: u64) -> Self {
        Self::with_params(seed, Params::default())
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
}
