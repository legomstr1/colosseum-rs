//! Second thoughts: for the decisions that sway games most, plays the few
//! sensible choices out with new luck and the plain bot in every seat, and
//! changes the bot's mind when another choice does clearly better.

use crate::core::{Core, expansion, last_round};
use crate::net::{LEAD, Net, features};
use crate::params::Params;
use impresario_engine::rng::Rng;
use impresario_engine::{Action, Game, Phase, PlayerId};

/// The other choices worth playing out, `first` (the bot's own) leading.
/// Empty when this isn't a decision to look ahead for.
fn choices(p: &Params, game: &Game, legal: &[Action], also: &[Action], first: &Action) -> Vec<Action> {
    let kinds = &p.lookahead_kinds;
    let min_bid = legal.iter().filter_map(|a| if let Action::Bid { amount } = a { Some(*amount) } else { None }).min();
    let opening = game.rules().acquiring.minimum_opening_bid;
    let best_expansion = game.current_player().and_then(|me| expansion(game, me, legal));
    let wanted = |a: &Action| match (game.phase(), a) {
        (Phase::Acquiring(q), Action::Bid { amount }) => q.auction.is_some() && kinds.contains('b') && Some(*amount) == min_bid,
        (Phase::Acquiring(_), Action::PassBid) => kinds.contains('b'),
        (Phase::Acquiring(q), Action::StartAuction { bid, .. }) => q.auction.is_none() && kinds.contains('o') && *bid == opening,
        (Phase::Acquiring(_), Action::PassAuctions) => kinds.contains('o'),
        (Phase::Trading { offer: Some(_), .. }, Action::AcceptTrade | Action::RejectTrade) => kinds.contains('a'),
        (Phase::Trading { offer: None, .. }, Action::EndTrading) => kinds.contains('p'),
        (Phase::Investing { .. }, Action::BuyProgram { program }) => {
            last_round(game) && kinds.contains('e') && game.config().event(*program).is_some_and(|d| d.size > 1)
        }
        (Phase::Investing { .. }, Action::BuildLoge | Action::BuySeasonTicket) => kinds.contains('i') && !last_round(game),
        (Phase::Investing { .. }, a) => kinds.contains('i') && !last_round(game) && best_expansion.as_ref() == Some(a),
        (Phase::Producing(_), Action::ProduceEvent { medals: 0, .. }) => kinds.contains('s') && !last_round(game),
        (Phase::Closing(_), Action::DiscardAsset { .. }) => kinds.contains('d'),
        _ => false,
    };
    // Cashing a medal or ending a phase is no choice of its own.
    let ours = match first {
        Action::ExchangeMedalForCoins => matches!(game.phase(), Phase::Investing { .. }) && last_round(game) && kinds.contains('e'),
        Action::ProposeTrade { .. } => kinds.contains('p'),
        Action::CounterTrade { .. } => kinds.contains('a'),
        Action::EndInvesting => kinds.contains('i') && !last_round(game),
        Action::MoveNoble { .. } | Action::MoveNobleCombined { .. } => kinds.contains('n'),
        a => wanted(a),
    };
    if !ours {
        return vec![];
    }
    let mut out = vec![first.clone()];
    out.extend(legal.iter().filter(|a| *a != first && (wanted(a) || also.contains(a))).cloned());
    // The legal list leaves out trade offers.
    out.extend(also.iter().filter(|a| *a != first && matches!(a, Action::ProposeTrade { .. })).cloned());
    out
}

/// How often each player has been ready to trade so far: turns with an offer,
/// and offers to them not refused. `prior` is counted on both sides.
fn openness(game: &Game, prior: f64) -> Vec<f64> {
    let n = game.num_players();
    // The first turn moves one seat to the left each round.
    let first = game.start_player().0 + n * game.round() as usize - (game.round() as usize - 1);
    let mut seen = vec![(prior, 2.0 * prior); n];
    let (mut turns, mut offered) = (0, false);
    let mut asked: Option<PlayerId> = None;
    for a in game.history() {
        let answered = asked.take();
        match a {
            Action::ProposeTrade { to, .. } => {
                offered = true;
                asked = Some(*to);
            }
            Action::AcceptTrade | Action::RejectTrade | Action::CounterTrade { .. } => {
                if let Some(q) = answered {
                    seen[q.0].0 += !matches!(a, Action::RejectTrade) as u8 as f64;
                    seen[q.0].1 += 1.0;
                }
            }
            Action::EndTrading => {
                let q = (first + turns / n + turns % n) % n;
                seen[q].0 += offered as u8 as f64;
                seen[q].1 += 1.0;
                (turns, offered) = (turns + 1, false);
            }
            _ => {}
        }
    }
    seen.iter().map(|(open, all)| open / all).collect()
}

/// What a finished game was worth to `me`: the win, and a little for the lead.
/// Rivals trade with the chances in `open`, if given.
fn play_out(plain: &Params, game: &Game, first: &Action, me: PlayerId, luck: u64, open: Option<&[f64]>) -> f64 {
    let mut game = game.with_new_luck(luck);
    let mut dice = Rng::new(luck);
    let mut cores: Vec<Core> = (0..game.num_players())
        .map(|i| {
            let trades = open.is_none_or(|o| (dice.next_u64() >> 11) as f64 / (1u64 << 53) as f64 <= o[i] || i == me.0);
            Core::new(luck.wrapping_mul(31).wrapping_add(i as u64), Params { trades, ..plain.clone() })
        })
        .collect();
    let mut next = Some(first.clone());
    let stop = if plain.lookahead_net > 0 { game.round() + plain.lookahead_net as u32 } else { u32::MAX };
    while let Some(q) = game.current_player() {
        let a = next.take().unwrap_or_else(|| cores[q.0].choose(&game, &game.legal_actions()));
        game.apply_known_legal(a);
        if game.round() == stop && !game.is_over() {
            let open: Vec<f64> = cores.iter().map(|c| c.params().trades as u8 as f64).collect();
            let pass = Net::trained().run(&features(plain, &game, &open));
            return pass.chance[me.0] as f64 + plain.lookahead_lead * (pass.out[me.0][1] * LEAD) as f64;
        }
    }
    let mine = game.player(me).best_score as f64;
    let best = game.players().iter().filter(|q| q.id != me).map(|q| q.best_score).max().unwrap_or(0) as f64;
    let win = (game.ranking()[0] == me) as u8 as f64;
    win + plain.lookahead_lead * (mine - best)
}

/// `first`, or a choice that beats it by more than chance.
pub(crate) fn second_thoughts(p: &Params, game: &Game, me: PlayerId, legal: &[Action], also: &[Action], first: Action, luck: u64) -> Action {
    if p.lookahead_games == 0 || game.round() < p.lookahead_from {
        return first;
    }
    // The network only knows the standard rules.
    let p = &match game.house_rules() {
        [] => p.clone(),
        _ => Params { lookahead_net: 0, lookahead_most: 0, ..p.clone() },
    };
    let mut left = choices(p, game, legal, also, &first);
    if left.len() < 2 {
        return first;
    }
    let plain = Params {
        lookahead_games: 0,
        // Slow, and small next to the choice at hand.
        dice_after_show: false,
        dice_medal_moves: false,
        offers_per_turn: 0,
        money_offers_per_turn: 0,
        ..p.clone()
    };
    let trading = Params {
        offers_per_turn: p.offers_per_turn.min(p.lookahead_offers),
        money_offers_per_turn: p.money_offers_per_turn.min(p.lookahead_offers),
        ..plain.clone()
    };
    let open = (p.lookahead_openness > 0.0).then(|| openness(game, p.lookahead_openness));
    let mut results: Vec<Vec<f64>> = vec![vec![]; left.len()];
    // Paired by luck: the mean gain over our own choice and its standard error.
    let against_first = |r: &[Vec<f64>], i: usize| {
        let d: Vec<f64> = r[i].iter().zip(&r[0]).map(|(x, y)| x - y).collect();
        let n = d.len() as f64;
        let mean = d.iter().sum::<f64>() / n;
        (mean, (d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0) / n).sqrt())
    };
    let (mut done, step) = (0, (p.lookahead_games / 4).max(4));
    let mut enough = p.lookahead_games;
    while done < enough {
        for g in done..done + step {
            let bots = if g % 4 < p.lookahead_trading { &trading } else { &plain };
            for (i, a) in left.iter().enumerate() {
                results[i].push(play_out(bots, game, a, me, luck.wrapping_add(g as u64), open.as_deref()));
            }
        }
        done += step;
        // Drop what is clearly no better, to save time.
        for i in (1..left.len()).rev() {
            let (gain, error) = against_first(&results, i);
            if gain + error < 0.0 {
                left.remove(i);
                results.remove(i);
            }
        }
        if left.len() == 1 {
            return first;
        }
        // Better so far, but perhaps by luck: look on.
        let clear = |i| {
            let (gain, error) = against_first(&results, i);
            gain > p.lookahead_margin * error
        };
        if done >= enough && done < p.lookahead_most && !(1..left.len()).any(clear) && (1..left.len()).any(|i| against_first(&results, i).0 > 0.0) {
            enough += step;
        }
    }
    (1..left.len())
        .map(|i| (against_first(&results, i), i))
        .filter(|((gain, error), _)| *gain > p.lookahead_margin * error && *gain > 0.0)
        .max_by(|a, b| a.0.0.total_cmp(&b.0.0))
        .map_or(first, |(_, i)| left[i].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use impresario_engine::GameConfig;
    use std::sync::Arc;

    /// Seats 0 and 1 never trade; 2 and 3 play as usual.
    #[test]
    fn tells_who_trades() {
        let mut game = Game::new(Arc::new(GameConfig::embedded()), 4, 3).unwrap();
        let mut bots: Vec<Core> = (0..4).map(|i| Core::new(i, Params { trades: i > 1, ..Params::default() })).collect();
        while game.round() < 4 {
            let q = game.current_player().unwrap();
            let a = bots[q.0].choose(&game, &game.legal_actions());
            game.apply(a).unwrap();
        }
        let open = openness(&game, 1.0);
        assert!(open[0].max(open[1]) < 0.3 && open[2].min(open[3]) > 0.5, "{open:?}");
    }
}
