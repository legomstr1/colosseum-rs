//! A stand-in for the people the bot plays: the bot, but pickier about trades
//! and with its own idea of what things are worth. `archive --rates` compares
//! how often it departs from the bot with how often people did.

use impresario_bot_live_input::{CoreAgent, Params};
use impresario_engine::agent::Agent;
use impresario_engine::rng::Rng;
use impresario_engine::{Action, Game, Phase};

pub struct Person {
    bot: CoreAgent,
    rng: Rng,
}

/// How much tastes differ: weights are up to this many times more or less.
const TASTE: f64 = 2.5;
/// Percent of auctions decided on a whim.
const WHIM: usize = 15;

impl Person {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x9E0B1E);
        let mut taste = |x: f64| x * TASTE.powf(rng.below(2001) as f64 / 1000.0 - 1.0);
        let d = Params::default();
        let p = Params {
            side_weight: taste(d.side_weight),
            spare_weight: taste(d.spare_weight),
            uncommitted_weight: taste(d.uncommitted_weight).min(1.0),
            fill_per_round: taste(d.fill_per_round),
            coin_short: taste(d.coin_short),
            coin_early_short: taste(d.coin_early_short),
            coin_rich: taste(d.coin_rich),
            bid_per_point: taste(d.bid_per_point),
            accept_gain: ACCEPT,
            accept_money_gain: ACCEPT,
            fair_swaps: false,
            min_offer_gain: OFFER,
            lookahead_games: 0,
            ..d
        };
        Person { bot: CoreAgent::with_params(seed, p), rng }
    }
}

/// Least gain before the final round to accept an offer, and to make one.
const ACCEPT: f64 = 3.0;
const OFFER: f64 = 2.5;

impl Agent for Person {
    fn name(&self) -> String {
        "person".into()
    }

    fn choose_action(&mut self, game: &Game, legal: &[Action]) -> Action {
        let own = self.bot.choose_action(game, legal);
        match game.phase() {
            Phase::Acquiring(a) if a.auction.is_some() && self.rng.below(100) < WHIM => match own {
                Action::PassBid => legal.iter().find(|a| matches!(a, Action::Bid { .. })).cloned().unwrap_or(own),
                _ => Action::PassBid,
            },
            _ => own,
        }
    }
}
