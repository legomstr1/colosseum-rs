//! Second thoughts: for the decisions that sway games most, plays the few
//! sensible choices out with new luck and the plain bot in every seat, and
//! changes the bot's mind when another choice does clearly better.

use crate::core::{Core, expansion, last_round};
use crate::params::Params;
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

/// What a finished game was worth to `me`: the win, and a little for the lead.
fn play_out(plain: &Params, game: &Game, first: &Action, me: PlayerId, luck: u64) -> f64 {
    let mut game = game.with_new_luck(luck);
    let mut cores: Vec<Core> =
        (0..game.num_players() as u64).map(|i| Core::new(luck.wrapping_mul(31).wrapping_add(i), plain.clone())).collect();
    let mut next = Some(first.clone());
    while let Some(q) = game.current_player() {
        let a = next.take().unwrap_or_else(|| cores[q.0].choose(&game, &game.legal_actions()));
        game.apply(a).expect("a legal action");
    }
    let mine = game.player(me).best_score as f64;
    let best = game.players().iter().filter(|q| q.id != me).map(|q| q.best_score).max().unwrap_or(0) as f64;
    (game.ranking()[0] == me) as u8 as f64 + plain.lookahead_lead * (mine - best)
}

/// `first`, or a choice that beats it by more than chance.
pub(crate) fn second_thoughts(p: &Params, game: &Game, me: PlayerId, legal: &[Action], also: &[Action], first: Action, luck: u64) -> Action {
    if p.lookahead_games == 0 || game.round() < p.lookahead_from {
        return first;
    }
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
    let mut results: Vec<Vec<f64>> = vec![vec![]; left.len()];
    // Paired by luck: the mean gain over our own choice and its standard error.
    let against_first = |r: &[Vec<f64>], i: usize| {
        let d: Vec<f64> = r[i].iter().zip(&r[0]).map(|(x, y)| x - y).collect();
        let n = d.len() as f64;
        let mean = d.iter().sum::<f64>() / n;
        (mean, (d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0) / n).sqrt())
    };
    let (mut done, step) = (0, (p.lookahead_games / 4).max(4));
    while done < p.lookahead_games {
        for g in done..done + step {
            let bots = if g % 4 < p.lookahead_trading { &trading } else { &plain };
            for (i, a) in left.iter().enumerate() {
                results[i].push(play_out(bots, game, a, me, luck.wrapping_add(g as u64)));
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
    }
    (1..left.len())
        .map(|i| (against_first(&results, i), i))
        .filter(|((gain, error), _)| *gain > p.lookahead_margin * error && *gain > 0.0)
        .max_by(|a, b| a.0.0.total_cmp(&b.0.0))
        .map_or(first, |(_, i)| left[i].clone())
}
