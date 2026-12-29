//! Tuned-2: a fork of an earlier live-input (considerate, mutually beneficial trade offers; see
//! `core`). It has no search layer.

mod core;
mod params;

pub use crate::core::Core;
pub use params::Params;

use impresario_engine::agent::Agent;
use impresario_engine::{Action, Game};

pub struct Tuned2Agent(pub Core);

impl Tuned2Agent {
    pub fn new(seed: u64) -> Self {
        Tuned2Agent(Core::new(seed, Params::default()))
    }

    pub fn with_params(seed: u64, p: Params) -> Self {
        Tuned2Agent(Core::new(seed, p))
    }
}

impl Agent for Tuned2Agent {
    fn name(&self) -> String {
        "tuned-2".into()
    }

    fn choose_action(&mut self, game: &Game, legal: &[Action]) -> Action {
        self.0.choose(game, legal)
    }
}
