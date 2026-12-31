//! The live-input heuristic: the house strategy with every number in
//! `Params`, plus what the analysis of human games showed it lacks:
//!
//! - **Money is a trade good.** A hand is valued as its tokens plus its coins,
//!   and a coin's value depends on whether the plan is short of money. When
//!   it is, selling a spare token for coins beats cashing a medal (6 coins
//!   cost 3 points); when it is not, coins can buy the tokens we need.
//!   Players who never take money deals stop being offered them.
//! - **Investing plan as data.** The plan is a string (`LTEE` is the house's
//!   loge, ticket, expansion, expansion) that may include `P`: buy a program
//!   that beats what we can produce. Sweeps found every `P` plan worse than
//!   `LTEE` against bots, so it stays `LTEE`.
//! - Planning numbers re-tuned by sweeps; the biggest change is expecting
//!   far fewer gaps to be filled later (`fill_per_round` 2.0 -> 0.4).

use crate::lookahead::second_thoughts;
use crate::params::Params;
use impresario_engine::rng::Rng;
use impresario_engine::{Action, Asset, Assets, DieFace, EventDef, Game, Phase, PlayerId, Side, TradeTerms};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

pub(crate) fn last_round(game: &Game) -> bool {
    game.round() >= game.rules().num_rounds
}

fn top_events(game: &Game, n: usize) -> Vec<u8> {
    let mut ids: Vec<&EventDef> = game
        .rules()
        .programs
        .for_sale
        .iter()
        .filter_map(|&id| game.config().event(id))
        .collect();
    ids.sort_by(|a, b| b.base_score.cmp(&a.base_score));
    ids.into_iter().take(n).map(|e| e.id).collect()
}

pub(crate) fn owned_top(game: &Game, who: PlayerId, tops: &[u8]) -> Option<u8> {
    game.player(who).programs.iter().map(|q| q.id).find(|id| tops.contains(id))
}

pub(crate) fn missing(def: &EventDef, assets: &Assets) -> Assets {
    let mut out = Assets::new();
    for (a, n) in def.requirement_counts().iter() {
        out.add(a, n.saturating_sub(assets.count(a)));
    }
    out
}

fn points_with_missing(def: &EventDef, missing: f64) -> f64 {
    let at = |m: usize| -> f64 {
        if let Some(s) = def.score_with_missing(m) {
            return s as f64;
        }
        let floor = def.penalty_scores.last().copied().unwrap_or(0) as f64;
        let over = m as f64 - def.max_missing() as f64;
        (floor - 4.0 * over).max(0.0) + 0.5 * (def.requirements.len() as f64 - m as f64).max(0.0)
    };
    let lo = missing.floor().max(0.0);
    let frac = missing - lo;
    at(lo as usize) * (1.0 - frac) + at(lo as usize + 1) * frac
}

pub(crate) fn event_points(def: &EventDef, assets: &Assets) -> f64 {
    let m = missing(def, assets).total().saturating_sub(assets.count(Asset::Joker));
    points_with_missing(def, m as f64)
}

fn rival_pick(game: &Game, q: PlayerId, tops: &[u8]) -> Option<(u8, f64)> {
    let assets = &game.player(q).assets;
    if let Some(id) = owned_top(game, q, tops) {
        return game.config().event(id).map(|d| (id, event_points(d, assets)));
    }
    tops.iter()
        .filter(|id| game.programs_for_sale().contains(id))
        .filter_map(|&id| game.config().event(id))
        .map(|d| (d.id, event_points(d, assets)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// What one player knows about the table, computed once per decision.
pub(crate) struct Ctx<'p> {
    p: &'p Params,
    me: PlayerId,
    pub(crate) tops: Vec<u8>,
    w: [f64; Asset::COUNT],
    pub(crate) pool: [f64; Asset::COUNT],
    rival_need: [f64; Asset::COUNT],
    rounds_left: f64,
    /// Weight of a spare token: in the final round's trading nothing is left
    /// to do with one but trade it on.
    spare_weight: f64,
    committed: bool,
    owned: Option<u8>,
    for_sale: Vec<(u8, f64)>,
    /// What each event in `for_sale` is worth with the hands looked at last.
    /// Weighing a trade asks for the same few again and again.
    worths: RefCell<VecDeque<(Assets, Rc<[f64]>)>>,
}

/// How many hands `Ctx::worths` keeps.
const WORTHS_KEPT: usize = 4;

impl<'p> Ctx<'p> {
    pub(crate) fn new(p: &'p Params, game: &Game, me: PlayerId) -> Ctx<'p> {
        let tops = top_events(game, p.top_events);
        let n = game.num_players();
        let mut played = game.discarded().clone();
        for q in game.players() {
            played.add_all(&q.assets);
        }
        let mut pool = [0f64; Asset::COUNT];
        for a in Asset::ALL {
            let total = game.rules().assets.total.get(&a).copied().unwrap_or(0);
            pool[a.index()] = total.saturating_sub(played.count(a)) as f64;
        }
        let mut demand = [0f64; Asset::COUNT];
        for &id in &tops {
            let produced = game.players().iter().any(|q| q.programs.iter().any(|r| r.id == id && r.produced));
            if produced {
                continue;
            }
            if let Some(def) = game.config().event(id) {
                for (a, k) in def.requirement_counts().iter() {
                    demand[a.index()] += k as f64;
                }
            }
        }
        let mut w = [0f64; Asset::COUNT];
        let standard: Vec<Asset> = Asset::ALL.into_iter().filter(|a| a.is_standard()).collect();
        for &a in &standard {
            w[a.index()] = (1.0 + demand[a.index()]) / (1.0 + pool[a.index()]);
        }
        let mean = standard.iter().map(|a| w[a.index()]).sum::<f64>() / standard.len() as f64;
        for a in Asset::ALL {
            w[a.index()] = if a.is_standard() {
                (w[a.index()] / mean).min(4.0)
            } else if a == Asset::Joker {
                2.5
            } else {
                0.5
            };
        }
        let rounds_to_go = game.rules().num_rounds.saturating_sub(game.round()) as usize;
        let start = (game.start_player().0 + rounds_to_go) % n;
        let order = |q: PlayerId| (q.0 + n - start) % n;
        let mine = &game.player(me).assets;
        let mut rival_need = [0f64; Asset::COUNT];
        let mut available: Vec<(u8, f64)> = tops.iter().map(|&id| (id, 1.0)).collect();
        for q in game.players().iter().filter(|q| q.id != me) {
            let Some((id, fit)) = rival_pick(game, q.id, &tops) else { continue };
            let Some(def) = game.config().event(id) else { continue };
            for (a, k) in missing(def, &q.assets).iter() {
                rival_need[a.index()] += k as f64;
            }
            let bought = owned_top(game, q.id, &tops).is_some();
            if !bought
                && order(q.id) < order(me)
                && fit >= event_points(def, mine)
                && let Some(e) = available.iter_mut().find(|e| e.0 == id)
            {
                e.1 *= p.rival_take;
            }
        }
        let before_producing =
            matches!(game.phase(), Phase::Investing { .. } | Phase::Acquiring(_) | Phase::Trading { .. });
        let rounds_left = rounds_to_go as f64 + if before_producing { 1.0 } else { 0.0 };
        let last_trades = last_round(game) && matches!(game.phase(), Phase::Trading { .. });
        let spare_weight = if last_trades { p.final_spare_weight } else { p.spare_weight };
        let owned = owned_top(game, me, &tops);
        let for_sale = available.iter().copied().filter(|(id, _)| game.programs_for_sale().contains(id)).collect();
        Ctx { p, me, tops, w, pool, rival_need, rounds_left, spare_weight, committed: game.round() >= p.commit_round, owned, for_sale, worths: RefCell::default() }
    }

    /// The same for a player answering an offer.
    fn answering(p: &'p Params, game: &Game, who: PlayerId) -> Ctx<'p> {
        let mut ctx = Ctx::new(p, game, who);
        if last_round(game) && p.final_win_weight > 0.0 {
            // Only points count now: a pile of spares must not add up to one.
            ctx.spare_weight = 0.0;
        }
        ctx
    }

    fn expected_points(&self, def: &EventDef, assets: &Assets) -> f64 {
        self.points_with_fill(def, assets, self.p.fill_per_round * self.rounds_left)
    }

    /// `expected_points` times the chance to get it, for each event `for_sale`.
    fn worths(&self, game: &Game, assets: &Assets) -> Rc<[f64]> {
        let mut known = self.worths.borrow_mut();
        if let Some((_, worths)) = known.iter().find(|(hand, _)| hand == assets) {
            return worths.clone();
        }
        let worth = |&(id, avail): &(u8, f64)| game.config().event(id).map_or(f64::NEG_INFINITY, |d| self.expected_points(d, assets) * avail);
        let worths: Rc<[f64]> = self.for_sale.iter().map(worth).collect();
        known.truncate(WORTHS_KEPT - 1);
        known.push_front((assets.clone(), worths.clone()));
        worths
    }

    /// The event's points if at most `most` of its gaps get filled later.
    fn points_with_fill(&self, def: &EventDef, assets: &Assets, most: f64) -> f64 {
        let gaps = missing(def, assets);
        let raw = gaps.total() as f64;
        let after_jokers = (raw - assets.count(Asset::Joker) as f64).max(0.0);
        if after_jokers == 0.0 {
            return points_with_missing(def, 0.0);
        }
        let mut fill = 0.0;
        for (a, k) in gaps.iter() {
            let pool = self.pool[a.index()];
            fill += k as f64 * pool / (pool + self.rival_need[a.index()] + 1.0);
        }
        let fill = (fill * after_jokers / raw).min(most);
        points_with_missing(def, after_jokers - fill)
    }

    /// The final events this player could still go for, given `assets`. Empty
    /// once it owns one, or when only the best one is to be counted.
    fn open_events<'g>(&self, game: &'g Game, assets: &Assets) -> OpenEvents<'g> {
        let settled = self.owned.is_some() || (last_round(game) && !matches!(game.phase(), Phase::Investing { .. }));
        let spread = self.p.open_event_spread;
        if settled || spread <= 0.0 {
            return OpenEvents { value: 0.0, events: vec![] };
        }
        let mut events: Vec<(f64, &EventDef)> = self
            .for_sale
            .iter()
            .zip(self.worths(game, assets).iter())
            .filter_map(|(&(id, _), &worth)| game.config().event(id).map(|d| (worth, d)))
            .collect();
        let best = events.iter().map(|e| e.0).fold(f64::NEG_INFINITY, f64::max);
        for e in &mut events {
            e.0 = ((e.0 - best) / spread).exp();
        }
        let total: f64 = events.iter().map(|e| e.0).sum();
        for e in &mut events {
            e.0 /= total;
        }
        OpenEvents { value: best + spread * total.ln(), events }
    }

    fn target(&self, game: &Game, assets: &Assets) -> Option<u8> {
        if last_round(game) && !matches!(game.phase(), Phase::Investing { .. }) {
            // Nothing more can be bought: only what we can produce counts.
            return game
                .player(self.me)
                .programs
                .iter()
                .filter_map(|q| game.config().event(q.id))
                .filter(|d| fits(game, self.me, d))
                .map(|d| (event_points(d, assets), d.id))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, id)| id);
        }
        if let Some(id) = self.owned {
            return Some(id);
        }
        self.for_sale
            .iter()
            .zip(self.worths(game, assets).iter())
            .map(|(&(id, _), &worth)| (worth, id))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

/// See `Ctx::open_events`.
struct OpenEvents<'g> {
    /// Expected points of the best event, plus something for having others to
    /// fall back on (a soft maximum).
    value: f64,
    /// Each event with its share of the weight; the shares add up to 1.
    events: Vec<(f64, &'g EventDef)>,
}

/// How much a hand of tokens is worth to `ctx.me` (coins not included).
pub(crate) fn plan_value(ctx: &Ctx, game: &Game, assets: &Assets) -> f64 {
    let p = ctx.p;
    let mut want = Assets::new();
    let mut value = 0.0;
    let target_weight = if ctx.committed { 1.0 } else { p.uncommitted_weight };
    if let Some(def) = ctx.target(game, assets).and_then(|id| game.config().event(id)) {
        let open = ctx.open_events(game, assets);
        value += target_weight * if open.events.is_empty() { event_points(def, assets) } else { open.value };
        for (a, n) in def.requirement_counts().iter() {
            want.add(a, n);
        }
    }
    if !last_round(game) {
        let me = game.player(ctx.me);
        let best = me
            .programs
            .iter()
            .filter_map(|q| game.config().event(q.id))
            .filter(|def| fits(game, ctx.me, def))
            .map(|def| (event_points(def, assets), def))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((pts, def)) = best {
            value += p.side_weight * pts;
            for (a, n) in def.requirement_counts().iter() {
                if want.count(a) < n {
                    want.add(a, n - want.count(a));
                }
            }
        }
    }
    for (a, n) in assets.iter() {
        let spare = n.saturating_sub(want.count(a));
        value += ctx.spare_weight * spare as f64 * ctx.w[a.index()];
    }
    value
}

/// Star award points `ctx.me` can count on for its final event if the
/// `changed` players held those hands: stars it would hold for types the
/// event uses. A holder keeps a star until someone has more of the type.
fn star_points(ctx: &Ctx, game: &Game, changed: &[(PlayerId, &Assets)]) -> f64 {
    let hand = |q: PlayerId| changed.iter().find(|c| c.0 == q).map_or(&game.player(q).assets, |c| c.1);
    let me = ctx.me;
    ctx.target(game, hand(me)).and_then(|id| game.config().event(id)).map_or(0.0, |def| star_points_for(ctx, game, def, changed))
}

/// The same for a given final event.
fn star_points_for(ctx: &Ctx, game: &Game, def: &EventDef, changed: &[(PlayerId, &Assets)]) -> f64 {
    let hand = |q: PlayerId| changed.iter().find(|c| c.0 == q).map_or(&game.player(q).assets, |c| c.1);
    let me = ctx.me;
    let wanted = def.requirement_counts();
    let threshold = game.rules().stars.threshold;
    let held = game
        .stars()
        .iter()
        .filter(|&(&a, &holder)| {
            let mine = hand(me).count(a);
            let holds = |q: PlayerId| holder == Some(q) && hand(q).count(a) >= threshold;
            wanted.count(a) > 0
                && mine >= threshold
                && game.players().iter().filter(|q| q.id != me).all(|q| {
                    let theirs = hand(q.id).count(a);
                    theirs < mine || (theirs == mine && holds(me))
                })
        })
        .count();
    held as f64 * game.rules().scoring.star_award_bonus as f64
}

fn fits(game: &Game, me: PlayerId, def: &EventDef) -> bool {
    let sq = game.rules().arena.squares_required_by_event_size.get(def.size as usize);
    sq.is_some_and(|&s| s <= game.player(me).arena.len)
}

/// Coins to spare beyond what the rest of the plan needs.
pub(crate) fn slack(ctx: &Ctx, game: &Game) -> i64 {
    let rules = game.rules();
    let p = game.player(ctx.me);
    let mut spend = 0i64;
    let last = last_round(game);
    if !last {
        if !p.loge && game.supply().emperor_loges > 0 && ctx.p.plan.contains('L') {
            spend += rules.investing.emperor_loge_cost as i64;
        }
        if p.season_tickets == 0 && ctx.p.plan.contains('T') {
            spend += rules.investing.season_ticket_cost as i64;
        }
        spend += rules.arena.max_squares.saturating_sub(p.arena.len) as i64 * rules.arena.expansion_cost as i64;
    }
    if owned_top(game, ctx.me, &ctx.tops).is_none()
        && let Some(def) = ctx.target(game, &p.assets).and_then(|id| game.config().event(id))
    {
        spend += def.cost as i64;
    }
    if last {
        return p.coins as i64 - spend;
    }
    let income = p
        .programs
        .iter()
        .filter_map(|q| game.event_preview(ctx.me, q.id, 0))
        .map(|pv| pv.breakdown.total())
        .max()
        .unwrap_or(0)
        .max(p.last_event.as_ref().map_or(0, |e| e.spectators)) as i64;
    let round = game.round() as i64;
    let last_n = rules.num_rounds as i64;
    let produced_this_round = p.last_event.as_ref().is_some_and(|e| e.round == game.round());
    let incomes = (last_n - round) - produced_this_round as i64;
    let mut later_auctions = (last_n - 1 - round).max(0);
    if ctx.p.reserve_final_auction {
        later_auctions += 1;
    }
    p.coins as i64 + income * incomes - spend - later_auctions * rules.acquiring.minimum_opening_bid as i64
}

/// Final-event points one coin is worth to `ctx.me` right now.
pub(crate) fn coin_value(ctx: &Ctx, game: &Game) -> f64 {
    let p = ctx.p;
    if last_round(game) {
        match game.phase() {
            Phase::Investing { .. } => {}
            Phase::Acquiring(_) | Phase::Trading { .. } => return p.coin_final,
            _ => return 0.0,
        }
    }
    let mut s = slack(ctx, game) as f64;
    if game.round() >= p.short_from_round && !last_round(game) {
        s -= p.coin_reserve;
    }
    let short = if game.round() >= p.short_from_round { p.coin_short } else { p.coin_early_short };
    if s < 0.0 {
        short
    } else if s >= p.coin_margin || p.coin_margin <= 0.0 {
        p.coin_rich
    } else {
        let t = s / p.coin_margin;
        short * (1.0 - t) + p.coin_rich * t
    }
}

/// What a trade is worth to `ctx.me`: the change in its hand, stars and coins
/// if the `changed` players held those hands and it received `coins`.
fn trade_gain(ctx: &Ctx, game: &Game, changed: &[(PlayerId, &Assets)], coins: i64) -> f64 {
    let now = &game.player(ctx.me).assets;
    let after = changed.iter().find(|c| c.0 == ctx.me).map_or(now, |c| c.1);
    let stars = star_points(ctx, game, changed) - star_points(ctx, game, &[]);
    plan_value(ctx, game, after) - plan_value(ctx, game, now)
        + star_weight(ctx.p, game) * stars
        + coin_value(ctx, game) * coins as f64
}

/// What people would say `tokens` are worth in coins to `ctx.me`, who keeps
/// `kept`. An average token is worth a medal's coins, more or less by its
/// type's scarcity (events wanting it against tokens left), and more again
/// when it fills a gap in the player's event, the closer the end is. While the
/// event isn't settled, a gap counts by the weight of the events that have it.
/// Programs they own and can produce count too until the final round: a person
/// minds breaking up a set they are about to use. A Joker
/// is worth more than any missing token, since it can stand in for it.
fn coin_worth(ctx: &Ctx, game: &Game, kept: &Assets, tokens: &Assets) -> f64 {
    let average = game.rules().medals.coin_value as f64;
    let progress = game.round() as f64 / game.rules().num_rounds as f64;
    let open = ctx.open_events(game, kept);
    let target = ctx.target(game, kept).and_then(|id| game.config().event(id));
    let owned = game
        .player(ctx.me)
        .programs
        .iter()
        .filter(|_| !last_round(game))
        .filter_map(|q| game.config().event(q.id))
        .filter(|d| fits(game, ctx.me, d));
    // Tokens wanted for certain; `open` has those of events it may yet choose.
    let mut want = Assets::new();
    for def in target.into_iter().filter(|_| open.events.is_empty()).chain(owned) {
        for (a, n) in def.requirement_counts().iter() {
            want.add(a, n.saturating_sub(want.count(a)));
        }
    }
    // How surely one more `a` fills a gap, from 0 to 1.
    let fills = |a: Asset, hand: &Assets| {
        if hand.count(a) < want.count(a) {
            return 1.0;
        }
        open.events.iter().filter(|(_, d)| hand.count(a) < d.requirement_counts().count(a)).map(|e| e.0).sum::<f64>()
    };
    let worth = |a: Asset, fills: f64| ctx.w[a.index()] * (1.0 + (ctx.p.need_worth - 1.0) * progress * fills);
    let mut hand = kept.clone();
    let mut total = 0.0;
    for (a, n) in tokens.iter() {
        for _ in 0..n {
            let unit = if a == Asset::Joker {
                let best_gap = Asset::ALL
                    .into_iter()
                    .filter(|x| x.is_standard())
                    .map(|x| (x, fills(x, &hand)))
                    .filter(|&(_, f)| f > 0.0)
                    .map(|(x, f)| worth(x, f))
                    .fold(0.0, f64::max);
                worth(a, 0.0).max(ctx.p.joker_worth * best_gap)
            } else {
                worth(a, fills(a, &hand))
            };
            total += average * unit;
            hand.add(a, 1);
        }
    }
    total
}

/// How many coins too much `ctx.me` would pay by giving `give` and `coins`
/// for `get`, at `coin_worth` prices, less the stars it wins them. A deal can
/// help someone's plan and still look clearly bad to them.
fn overpay(ctx: &Ctx, game: &Game, give: &Assets, get: &Assets, coins: i64, stars: f64) -> f64 {
    let mut kept = game.player(ctx.me).assets.clone();
    kept.remove_all(give);
    let rules = game.rules();
    let coins_per_point = rules.medals.coin_value as f64 / rules.scoring.medal_bonus as f64;
    coin_worth(ctx, game, &kept, give) - coin_worth(ctx, game, &kept, get) + coins as f64
        - star_weight(ctx.p, game) * stars * coins_per_point
}

/// Our gain less a share of what the trade gives the rival beyond a small
/// free allowance, so that good trades for both stay good.
fn net_gain(p: &Params, mine: f64, theirs: f64) -> f64 {
    mine - p.rival_weight * (theirs - p.rival_free).max(0.0)
}

/// The `net_gain` that makes an offer worth accepting whatever its tokens.
fn least_gain(p: &Params, game: &Game, money: bool) -> f64 {
    if money {
        p.accept_money_gain
    } else if last_round(game) {
        p.final_accept_gain
    } else {
        p.accept_gain
    }
}

/// What helping a rival costs. Before the final round that is a share of their
/// gain (`net_gain`). In it, what counts is whether the trade changes who wins.
struct Stakes<'a> {
    p: &'a Params,
    /// Per player in the final round: the score to expect, and its variance
    /// from the dice.
    finals: Vec<(f64, f64)>,
}

impl<'a> Stakes<'a> {
    fn new(p: &'a Params, game: &Game, outlooks: &Outlooks) -> Self {
        let finals = if last_round(game) && p.final_win_weight > 0.0 {
            game.players()
                .iter()
                .map(|q| {
                    let now: u32 = game.nobles_in_arena(q.id).iter().map(|&i| game.rules().noble_value(game.nobles()[i].kind)).sum();
                    let (mean, var) = known_outlook(game, q.id, outlooks);
                    (best_final_total(game, q.id) as f64 - now as f64 + mean, var)
                })
                .collect()
        } else {
            vec![]
        };
        Stakes { p, finals }
    }

    /// The chance that `who` wins if each of the `gains` came true.
    fn win_chance(&self, who: PlayerId, gains: &[(PlayerId, f64)]) -> f64 {
        let score = |q: usize| self.finals[q].0 + gains.iter().filter(|g| g.0.0 == q).map(|g| g.1).sum::<f64>();
        (0..self.finals.len())
            .filter(|&q| q != who.0)
            .map(|q| {
                let var = self.finals[who.0].1 + self.finals[q].1 + self.p.final_win_spread.powi(2);
                let lead = (score(who.0) - score(q)) / var.max(1e-6).sqrt();
                1.0 / (1.0 + (-1.7 * lead).exp()) // close to the normal distribution
            })
            .product()
    }

    /// What a trade is worth to `me` when it gains `mine` and the partner,
    /// `them`, gains `theirs`.
    fn net(&self, me: PlayerId, them: PlayerId, mine: f64, theirs: f64) -> f64 {
        if self.finals.is_empty() {
            return net_gain(self.p, mine, theirs);
        }
        let change = self.win_chance(me, &[(me, mine), (them, theirs)]) - self.win_chance(me, &[]);
        mine + self.p.final_win_weight * change
    }
}

/// `dice_outlook`, remembering the last few.
fn known_outlook(game: &Game, who: PlayerId, outlooks: &Outlooks) -> (f64, f64) {
    let q = game.player(who);
    let key: Vec<u8> = game.nobles().iter().map(|n| n.position).chain([q.arena.start, q.arena.len, q.loge as u8]).collect();
    if let Some((_, outlook)) = outlooks.borrow().iter().find(|(k, _)| *k == key) {
        return *outlook;
    }
    let outlook = dice_outlook(game, who);
    let mut known = outlooks.borrow_mut();
    if known.len() >= 8 {
        known.clear();
    }
    known.push((key, outlook));
    outlook
}

/// Mean and variance of the points `who` gets from nobles, and from medals
/// earned moving them, over every roll from where the nobles stand now.
pub(crate) fn dice_outlook(game: &Game, who: PlayerId) -> (f64, f64) {
    let rules = game.rules();
    let board = rules.board.size;
    let arena = &game.player(who).arena;
    let worth = |square: u8, kind| if arena.contains(square, board) { rules.noble_value(kind) as f64 } else { 0.0 };
    let now: f64 = game.nobles().iter().map(|n| worth(n.position, n.kind)).sum();
    let gain = |i: usize, d: u8| {
        let n = &game.nobles()[i];
        let to = (n.position + d) % board;
        let medal = if rules.is_resting_place(to) { rules.scoring.medal_bonus as f64 } else { 0.0 };
        worth(to, n.kind) - worth(n.position, n.kind) + medal
    };
    let nobles = 0..game.nobles().len();
    let one = |d: u8| nobles.clone().map(|i| gain(i, d)).fold(f64::NEG_INFINITY, f64::max);
    let two = |v: u8, w: u8| {
        let apart = nobles.clone().flat_map(|i| nobles.clone().filter(move |&j| j != i).map(move |j| (i, j)));
        apart.map(|(i, j)| gain(i, v) + gain(j, w)).fold(one(v + w), f64::max)
    };
    let faces = &rules.dice.faces;
    let best = |rolls: &mut dyn Iterator<Item = f64>| now + rolls.fold(f64::NEG_INFINITY, f64::max);
    let results: Vec<f64> = if game.player(who).loge {
        let pairs = faces.iter().flat_map(|f| faces.iter().map(move |g| (f, g)));
        pairs.map(|(f, g)| best(&mut f.values().iter().flat_map(|&v| g.values().iter().map(move |&w| (v, w))).map(|(v, w)| two(v, w)))).collect()
    } else {
        faces.iter().map(|f| best(&mut f.values().iter().map(|&v| one(v)))).collect()
    };
    let n = results.len() as f64;
    let mean = results.iter().sum::<f64>() / n;
    (mean, results.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n)
}

/// Whether an offer with this `net_gain` is worth accepting. `money` says
/// whether it has coins, `fair` whether the tokens are an even swap by
/// scarcity. A smaller gain will do for a fair swap, except in the final
/// round, when spares can't become points. A swap that gains nothing only
/// helps the proposer.
fn worth_accepting(p: &Params, game: &Game, gain: f64, money: bool, fair: bool) -> bool {
    gain >= least_gain(p, game, money) || (p.fair_swaps && !money && fair && !last_round(game) && gain > 0.0)
}

/// The offers made this trading turn that were refused.
fn refused_offers(game: &Game) -> Vec<(PlayerId, &TradeTerms)> {
    let mut refused = vec![];
    let mut answer_was_no = false;
    for a in game.history().iter().rev() {
        match a {
            Action::RejectTrade => answer_was_no = true,
            Action::AcceptTrade => answer_was_no = false,
            Action::ProposeTrade { to, terms } if answer_was_no => refused.push((*to, terms)),
            Action::ProposeTrade { .. }
            | Action::CounterTrade { .. }
            | Action::ExchangeMedalForCoins
            | Action::ExchangeSpecialEventForMedal => {}
            _ => break,
        }
    }
    refused
}

fn with(assets: &Assets, add: &[Asset], remove: &[Asset]) -> Option<Assets> {
    let mut out = assets.clone();
    for &a in remove {
        if !out.remove(a, 1) {
            return None;
        }
    }
    for &a in add {
        out.add(a, 1);
    }
    Some(out)
}

/// (round, turn, partner, tokens given, tokens asked, coins received).
type OfferKey = (u32, usize, usize, Vec<Asset>, Vec<Asset>, i32);
/// (score, partner, tokens given, tokens asked, coins received).
type Candidate = (f64, PlayerId, Vec<Asset>, Vec<Asset>, i32);

type Outlooks = RefCell<Vec<(Vec<u8>, (f64, f64))>>;

/// The heuristic player.
pub struct Core {
    pub(crate) p: Params,
    rng: Rng,
    tried: HashSet<OfferKey>,
    /// (round, turn, swap offers, money offers) this trading turn.
    offers_made: (u32, usize, usize, usize),
    se_ticket: bool,
    /// Per player: the round of the last money offer, how many were refused
    /// in it, and how many were ever accepted.
    money_log: Vec<(u32, u32, u32)>,
    /// The offer we last made (partner, whether it has money, round), with our
    /// coins and tokens before it, so the
    /// next decision can tell whether it was accepted.
    pending: Option<(PlayerId, bool, u32, u32, Assets)>,
    /// (round, player) whose offers we already countered.
    countered: HashSet<(u32, usize)>,
    /// What each player's dice may bring in the final round, by where the
    /// nobles stand and the player's arena. It stays the same while trading.
    outlooks: Outlooks,
    /// The noble moves of the last choice, best first.
    dice_lines: Vec<Action>,
    /// The offers of the last choice, best first.
    offer_lines: Vec<Action>,
}

impl Core {
    pub fn new(seed: u64, p: Params) -> Self {
        Core {
            p,
            rng: Rng::new(seed),
            tried: HashSet::new(),
            offers_made: (0, 0, 0, 0),
            se_ticket: false,
            money_log: Vec::new(),
            pending: None,
            countered: HashSet::new(),
            outlooks: Outlooks::default(),
            dice_lines: vec![],
            offer_lines: vec![],
        }
    }

    pub fn stop_looking_ahead(&mut self) {
        self.p.lookahead_games = 0;
    }

    pub fn params(&self) -> &Params {
        &self.p
    }

    // ---------------------------------------------------------------- invest

    fn invest(&mut self, game: &Game, me: PlayerId, legal: &[Action], remaining: u32) -> Action {
        let p = self.p.clone();
        let ctx = Ctx::new(&p, game, me);
        let pl = game.player(me);
        let have_top = owned_top(game, me, &ctx.tops).is_some();
        let ticket_cost = game.rules().investing.season_ticket_cost as i64;
        let spare_ticket = slack(&ctx, game) >= ticket_cost && pl.coins as i64 >= ticket_cost + p.ticket_keep as i64;

        if self.se_ticket && remaining > 0 && legal.contains(&Action::BuySeasonTicket) {
            self.se_ticket = false;
            return Action::BuySeasonTicket;
        }
        self.se_ticket = false;
        if remaining == 0 {
            let rich = spare_ticket && (have_top || !last_round(game));
            if rich && legal.contains(&Action::PlaySpecialEvent) && game.supply().season_tickets > 0 {
                self.se_ticket = true;
                return Action::PlaySpecialEvent;
            }
            return Action::EndInvesting;
        }

        if last_round(game) {
            if !have_top && let Some(a) = self.buy_final_event(&ctx, game, me, legal) {
                return a;
            }
            if legal.contains(&Action::BuySeasonTicket) && spare_ticket {
                return Action::BuySeasonTicket;
            }
            return Action::EndInvesting;
        }

        // A program clearly better than anything we can produce, out of order.
        if p.mid_buy_gain > 0.0
            && game.round() <= p.mid_buy_last_round
            && let Some((gain, a)) = self.mid_program(&ctx, game, me, legal)
            && gain >= p.mid_buy_gain
        {
            return a;
        }

        // Walk the plan: the first step not yet done.
        let max_sq = game.rules().arena.max_squares;
        let start_len = game.rules().starting_positions.get(&game.num_players()).and_then(|v| v.first()).map_or(2, |v| v.len() as u8);
        let mut tickets = pl.season_tickets;
        let mut expansions = pl.arena.len.saturating_sub(start_len);
        let mut programs = pl.programs.iter().filter(|q| game.rules().programs.for_sale.contains(&q.id)).count();
        // The biggest events need the whole arena: once the rounds left are just
        // enough to finish it, nothing else comes first.
        let chances = game.rules().num_rounds - game.round() + remaining - 1;
        if pl.arena.len < max_sq
            && (max_sq - pl.arena.len) as u32 >= chances
            && let Some(a) = expansion(game, me, legal)
        {
            return a;
        }
        for step in p.plan.chars() {
            match step {
                'L' => {
                    if !pl.loge && legal.contains(&Action::BuildLoge) {
                        return Action::BuildLoge;
                    }
                }
                'T' => {
                    if tickets > 0 {
                        tickets -= 1;
                    } else if legal.contains(&Action::BuySeasonTicket) {
                        return Action::BuySeasonTicket;
                    }
                }
                'E' => {
                    if expansions > 0 {
                        expansions -= 1;
                    } else if pl.arena.len < max_sq
                        && let Some(a) = expansion(game, me, legal)
                    {
                        return a;
                    }
                }
                'P' => {
                    if programs > 0 {
                        programs -= 1;
                    } else if let Some((gain, a)) = self.mid_program(&ctx, game, me, legal)
                        && gain > 0.0
                    {
                        return a;
                    }
                }
                _ => {}
            }
        }
        if legal.contains(&Action::BuySeasonTicket) && spare_ticket {
            return Action::BuySeasonTicket;
        }
        Action::EndInvesting
    }

    /// The affordable program that most beats our best producible event,
    /// with how many points it adds, if the money allows.
    fn mid_program(&self, ctx: &Ctx, game: &Game, me: PlayerId, legal: &[Action]) -> Option<(f64, Action)> {
        let pl = game.player(me);
        let best_now = pl
            .programs
            .iter()
            .filter_map(|q| game.config().event(q.id))
            .filter(|d| fits(game, me, d))
            .map(|d| event_points(d, &pl.assets))
            .fold(0.0, f64::max);
        let s = slack(ctx, game);
        legal
            .iter()
            .filter_map(|a| match a {
                Action::BuyProgram { program } => game.config().event(*program).map(|d| (d, a)),
                _ => None,
            })
            .filter(|(d, _)| fits(game, me, d))
            // A top event doubles as the final one: its cost is in the plan already.
            .filter(|(d, _)| ctx.tops.contains(&d.id) || (s - d.cost as i64) as f64 >= -self.p.mid_buy_slack)
            .map(|(d, a)| (ctx.expected_points(d, &pl.assets).min(event_points(d, &pl.assets) + 4.0) - best_now, a.clone()))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Up to `most` affordable programs that beat our best producible event,
    /// likeliest first, whatever they do to the money for the rest of the plan.
    pub(crate) fn better_programs(&self, game: &Game, me: PlayerId, legal: &[Action], most: usize) -> Vec<Action> {
        let p = Params { mid_buy_slack: f64::INFINITY, ..self.p.clone() };
        let ctx = Ctx::new(&p, game, me);
        let core = Core::new(0, p.clone());
        let mut left: Vec<Action> = legal.iter().filter(|a| matches!(a, Action::BuyProgram { .. })).cloned().collect();
        let mut out = vec![];
        while out.len() < most
            && let Some((gain, a)) = core.mid_program(&ctx, game, me, &left)
            && gain > 0.0
        {
            left.retain(|b| *b != a);
            out.push(a);
        }
        out
    }

    fn buy_final_event(&mut self, ctx: &Ctx, game: &Game, me: PlayerId, legal: &[Action]) -> Option<Action> {
        let p = game.player(me);
        let shops = ctx.p.final_shop_keep > 0.0;
        let worth = |d: &EventDef, cost: u32| {
            if shops { final_event_worth(ctx, game, d, cost) } else { ctx.expected_points(d, &p.assets) }
        };
        let best_now = p
            .programs
            .iter()
            .filter_map(|q| game.config().event(q.id))
            .filter(|d| fits(game, me, d))
            .map(|d| if shops { worth(d, 0) } else { event_points(d, &p.assets) })
            .fold(0.0, f64::max);
        let mut options: Vec<(f64, &EventDef)> = ctx
            .tops
            .iter()
            .filter(|id| game.programs_for_sale().contains(id))
            .filter_map(|&id| game.config().event(id))
            .map(|d| (worth(d, d.cost), d))
            .collect();
        options.sort_by(|a, b| b.0.total_cmp(&a.0));
        let medal_coins = game.rules().medals.coin_value;
        for (pts, def) in &options {
            if *pts <= best_now {
                break;
            }
            let buy = Action::BuyProgram { program: def.id };
            if legal.contains(&buy) {
                return Some(buy);
            }
            let short = def.cost.saturating_sub(p.coins);
            let medals_needed = short.div_ceil(medal_coins);
            // `final_event_worth` has already taken off the medals.
            let medal_points = if shops { 0.0 } else { (medals_needed * game.rules().scoring.medal_bonus) as f64 };
            if short > 0
                && medals_needed <= p.medals
                && pts - medal_points > best_now
                && legal.contains(&Action::ExchangeMedalForCoins)
            {
                return Some(Action::ExchangeMedalForCoins);
            }
        }
        legal
            .iter()
            .filter_map(|a| match a {
                Action::BuyProgram { program } => game.config().event(*program).map(|d| (event_points(d, &p.assets), a)),
                _ => None,
            })
            .filter(|(pts, _)| *pts > best_now + 3.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, a)| a.clone())
    }

    // --------------------------------------------------------------- acquire

    fn acquire(&mut self, game: &Game, me: PlayerId, legal: &[Action]) -> Action {
        let Phase::Acquiring(acq) = game.phase() else { unreachable!() };
        let p = self.p.clone();
        let ctx = Ctx::new(&p, game, me);
        let pl = game.player(me);
        let medal_points = game.rules().scoring.medal_bonus as f64;
        let medal_coins = game.rules().medals.coin_value;
        let gain = |m: usize| batch_gain(&ctx, game, m);
        let final_round = last_round(game);
        let min = game.rules().acquiring.minimum_opening_bid;
        let spare = slack(&ctx, game);

        match &acq.auction {
            None => {
                let best = (0..game.markets().len())
                    .filter(|&m| !game.markets()[m].is_empty())
                    .map(|m| (gain(m), m))
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                let Some((g, market)) = best else { return Action::PassAuctions };
                if final_round && let Some(a) = open_for_final_event(&ctx, game, legal) {
                    return a;
                }
                // Nobody left who could outbid the minimum: the market costs
                // just that, and in the final round coins are only good for
                // trading, so anything useful (trade goods included) is worth it.
                let uncontested = game
                    .players()
                    .iter()
                    .all(|q| q.id == me || acq.out[q.id.0] || q.coins + q.medals * medal_coins <= min);
                let threshold = if final_round && uncontested {
                    min as f64 * coin_value(&ctx, game)
                } else if final_round {
                    p.final_open_gain
                } else {
                    p.open_gain
                };
                let worth = g > 0.0 && g >= threshold;
                let medals_needed = min.saturating_sub(pl.coins).div_ceil(medal_coins);
                // The final event's money is set aside by the round before it,
                // but medals can top it up, and a batch that fills real gaps
                // is worth more than the medals it may cost.
                let medal_backed = p.medal_backed_gain > 0.0
                    && g >= p.medal_backed_gain
                    && spare + (pl.medals * medal_coins) as i64 >= 0;
                let affordable = final_round
                    || spare + (medals_needed * medal_coins) as i64 >= 0
                    || medal_backed
                    || game.round() + 1 < game.rules().num_rounds;
                if worth && affordable && pl.coins < min {
                    // In the final round a cashed medal costs its points.
                    let pays = !final_round || g - (medals_needed as f64) * medal_points >= threshold;
                    if medals_needed <= pl.medals && pays && legal.contains(&Action::ExchangeMedalForCoins) {
                        return Action::ExchangeMedalForCoins;
                    }
                    return Action::PassAuctions;
                }
                let open = Action::StartAuction { market, bid: min };
                if worth && affordable && legal.contains(&open) { open } else { Action::PassAuctions }
            }
            Some(auction) => {
                let g = gain(auction.market);
                let jokers = game.markets()[auction.market].iter().filter(|a| **a == Asset::Joker).count() as u32;
                let next = auction.high_bid + 1;
                // Winning this one uses up our own turn to open another.
                let edge = g - best_other_batch(&ctx, game, auction.market);
                let max_pay = if final_round {
                    let g = if p.final_edge { edge } else { g };
                    if g >= 1.0 { (min as f64 + p.final_bid_mult * g) as u32 } else { 0 }
                } else if p.bid_per_point > 0.0 {
                    let rival = Ctx::new(&p, game, auction.high_bidder);
                    let theirs = batch_gain(&rival, game, auction.market) - best_other_batch(&rival, game, auction.market);
                    let extra = p.bid_per_point * (edge + p.outbid_deny * theirs.max(0.0));
                    let purse = if game.round() >= p.short_from_round { spare.max(0) as u32 } else { u32::MAX };
                    if extra >= 1.0 { min + (extra as u32).min(p.bid_most).min(purse) } else { 0 }
                } else if jokers > 0 {
                    min + (spare.max(0) as u32).min(p.joker_premium * jokers)
                } else if g >= p.big_batch_gain {
                    min + p.big_batch_premium
                } else {
                    0
                };
                let bid = Action::Bid { amount: next };
                if next <= max_pay && legal.contains(&bid) { bid } else { Action::PassBid }
            }
        }
    }

    // ----------------------------------------------------------------- trade

    fn note_pending(&mut self, game: &Game, me: PlayerId) {
        let Some((to, money, round, coins, assets)) = self.pending.take() else { return };
        // A counter-offer is haggling, not a refusal.
        let countered = matches!(game.phase(), Phase::Trading { offer: Some(o), .. } if o.from == to)
            && matches!(game.history().last(), Some(Action::CounterTrade { .. }));
        if !money || countered {
            return;
        }
        if self.money_log.len() < game.num_players() {
            self.money_log.resize(game.num_players(), (0, 0, 0));
        }
        let pl = game.player(me);
        let changed = pl.coins != coins || pl.assets != assets;
        let e = &mut self.money_log[to.0];
        if e.0 != round {
            (e.0, e.1) = (round, 0);
        }
        if changed { e.2 += 1 } else { e.1 += 1 }
    }

    fn money_ok(&self, game: &Game, q: PlayerId) -> bool {
        match self.money_log.get(q.0) {
            Some(&(round, refused, accepted)) => {
                accepted > 0 || round != game.round() || refused < self.p.money_refusals
            }
            None => true,
        }
    }

    fn propose(&mut self, game: &Game, me: PlayerId, turn: usize) -> Action {
        self.note_pending(game, me);
        if (self.offers_made.0, self.offers_made.1) != (game.round(), turn) {
            self.offers_made = (game.round(), turn, 0, 0);
            self.tried.clear();
        }
        let swaps_left = self.offers_made.2 < self.p.offers_per_turn;
        let money_left = self.offers_made.3 < self.p.money_offers_per_turn;
        if !self.p.trades || (!swaps_left && !money_left) {
            return Action::EndTrading;
        }
        let p = self.p.clone();
        let ctx = Ctx::new(&p, game, me);
        let w = ctx.w;
        let pl = game.player(me);
        let mine = &pl.assets;
        let base = plan_value(&ctx, game, mine);
        let my_cv = coin_value(&ctx, game);
        let stakes = Stakes::new(&p, game, &self.outlooks);

        // Token parts: (give, get) with give empty, one, or two of a type and
        // get empty or one token.
        let mut gives: Vec<Vec<Asset>> = vec![vec![]];
        for (a, n) in mine.iter().filter(|(a, _)| a.is_tradeable()) {
            gives.push(vec![a]);
            if n >= 2 {
                gives.push(vec![a, a]);
            }
        }
        let refused = refused_offers(game);
        let mut found: Vec<Candidate> = Vec::new();
        for q in game.players().iter().filter(|q| q.id != me) {
            let their_ctx = Ctx::answering(&p, game, q.id);
            let their_base = plan_value(&their_ctx, game, &q.assets);
            let their_cv = coin_value(&their_ctx, game);
            let stars_now = (star_points(&ctx, game, &[]), star_points(&their_ctx, game, &[]));
            let money = p.money_trades && money_left && self.money_ok(game, q.id);
            let mut gets: Vec<Vec<Asset>> = vec![vec![]];
            gets.extend(q.assets.iter().filter(|(a, _)| a.is_tradeable()).map(|(a, _)| vec![a]));
            for get in &gets {
                let asked: Assets = get.iter().copied().collect();
                if refused.iter().filter(|(to, t)| *to == q.id && t.receive == asked).count() >= p.asks_per_token {
                    continue;
                }
                for give in &gives {
                    if give.is_empty() && get.is_empty() {
                        continue;
                    }
                    if give.len() == 2 && !get.is_empty() && w[give[0].index()] >= 0.6 * w[get[0].index()] {
                        continue;
                    }
                    if !give.is_empty() && !get.is_empty() && give[0] == get[0] {
                        continue;
                    }
                    if (give.is_empty() || get.is_empty()) && !money {
                        continue;
                    }
                    let Some(after) = with(mine, get, give) else { continue };
                    let Some(theirs) = with(&q.assets, give, get) else { continue };
                    let hands = [(me, &after), (q.id, &theirs)];
                    // The most coins either side could still get, for an early no.
                    let most = |ok: bool, purse: u32| if ok { p.price_ladder.iter().copied().filter(|&c| c <= purse).max().unwrap_or(0) as f64 } else { 0.0 };
                    let my_stars = star_points(&ctx, game, &hands) - stars_now.0;
                    let my_tok = plan_value(&ctx, game, &after) - base + star_weight(&p, game) * my_stars;
                    if stakes.net(me, q.id, my_tok + my_cv * most(money && !give.is_empty(), q.coins), p.partner_gain) < p.min_offer_gain {
                        continue;
                    }
                    let their_stars = star_points(&their_ctx, game, &hands) - stars_now.1;
                    let their_tok = plan_value(&their_ctx, game, &theirs) - their_base + star_weight(&p, game) * their_stars;
                    if their_tok + their_cv * most(money && !get.is_empty(), pl.coins) < p.partner_gain {
                        continue;
                    }
                    let (gives_up, gets_back) = (get.iter().copied().collect(), give.iter().copied().collect());
                    let their_overpay = overpay(&their_ctx, game, &gives_up, &gets_back, 0, their_stars);
                    // Coins I receive (negative: I pay). Pure swaps first,
                    // then the money ladder in both directions.
                    let mut ladder: Vec<i32> = Vec::new();
                    if swaps_left && !give.is_empty() && !get.is_empty() {
                        ladder.push(0);
                    }
                    if money {
                        for &c in &p.price_ladder {
                            if !give.is_empty() && c <= q.coins {
                                ladder.push(c as i32);
                            }
                            if !get.is_empty() && c <= pl.coins {
                                ladder.push(-(c as i32));
                            }
                        }
                    }
                    for coins in ladder {
                        if self.tried.contains(&(game.round(), turn, q.id.0, give.clone(), get.clone(), coins)) {
                            continue;
                        }
                        if their_overpay + coins as f64 > p.max_overpay {
                            continue;
                        }
                        let my_gain = my_tok + my_cv * coins as f64;
                        let their_gain = their_tok - their_cv * coins as f64;
                        if their_gain < p.partner_gain || stakes.net(me, q.id, my_gain, their_gain) < p.min_offer_gain {
                            continue;
                        }
                        let weigh = |s: &[Asset]| s.iter().map(|a| w[a.index()]).sum::<f64>();
                        if p.acceptable_offers
                            && !worth_accepting(&p, game, stakes.net(q.id, me, their_gain, my_gain), coins != 0, weigh(give) >= weigh(get))
                        {
                            continue;
                        }
                        let score = my_gain + 0.5 * their_gain.min(2.0);
                        found.push((score, q.id, give.clone(), get.clone(), coins));
                    }
                }
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0)); // stable: the first of equals stays first
        // The best price of each exchange of tokens.
        let mut lines: Vec<Candidate> = Vec::new();
        for c in found {
            if lines.len() >= p.lookahead_swaps.max(1) {
                break;
            }
            if !lines.iter().any(|l| (l.1, &l.2, &l.3) == (c.1, &c.2, &c.3)) {
                lines.push(c);
            }
        }
        self.offer_lines = lines
            .into_iter()
            .map(|(_, to, give, get, coins)| Action::ProposeTrade {
                to,
                terms: TradeTerms {
                    give: give.into_iter().collect(),
                    give_coins: (-coins).max(0) as u32,
                    receive: get.into_iter().collect(),
                    receive_coins: coins.max(0) as u32,
                },
            })
            .filter(|a| game.is_legal(a))
            .collect();
        self.offer_lines.first().cloned().unwrap_or(Action::EndTrading)
    }

    /// Remembers an offer we are about to make.
    fn note_offer(&mut self, game: &Game, me: PlayerId, offer: &Action) {
        let (Phase::Trading { turn, .. }, Action::ProposeTrade { to, terms: t }) = (game.phase(), offer) else { return };
        let tokens = |s: &Assets| s.iter().flat_map(|(a, n)| std::iter::repeat_n(a, n as usize)).collect::<Vec<_>>();
        let coins = t.receive_coins as i32 - t.give_coins as i32;
        self.tried.insert((game.round(), *turn, to.0, tokens(&t.give), tokens(&t.receive), coins));
        if coins == 0 {
            self.offers_made.2 += 1;
        } else {
            self.offers_made.3 += 1;
        }
        let pl = game.player(me);
        self.pending = Some((*to, coins != 0, game.round(), pl.coins, pl.assets.clone()));
    }

    fn respond(&mut self, game: &Game, me: PlayerId, legal: &[Action]) -> Action {
        let Phase::Trading { offer: Some(offer), .. } = game.phase() else {
            return Action::EndTrading;
        };
        if !self.p.trades || !legal.contains(&Action::AcceptTrade) {
            return Action::RejectTrade;
        }
        let t = &offer.terms;
        let p = self.p.clone();
        if !p.money_trades && (t.receive_coins > 0 || t.give_coins > 0) {
            return Action::RejectTrade;
        }
        let pl = game.player(me);
        if t.receive_coins > pl.coins {
            return Action::RejectTrade;
        }
        let mine = &pl.assets;
        let mut after = mine.clone();
        if !after.remove_all(&t.receive) {
            return Action::RejectTrade;
        }
        after.add_all(&t.give);
        let ctx = Ctx::answering(&p, game, me);
        let coins = t.give_coins as i64 - t.receive_coins as i64;
        let mut theirs = game.player(offer.from).assets.clone();
        theirs.remove_all(&t.give);
        theirs.add_all(&t.receive);
        let hands = [(me, &after), (offer.from, &theirs)];
        let their_ctx = Ctx::new(&p, game, offer.from);
        let mine_gain = trade_gain(&ctx, game, &hands, coins);
        let gain = Stakes::new(&p, game, &self.outlooks).net(me, offer.from, mine_gain, trade_gain(&their_ctx, game, &hands, -coins));
        let w = ctx.w;
        let weigh = |s: &Assets| s.iter().map(|(a, n)| n as f64 * w[a.index()]).sum::<f64>();
        let fair = weigh(&t.give) - weigh(&t.receive);
        let swap = t.give_coins == 0 && t.receive_coins == 0;
        if worth_accepting(&p, game, gain, !swap, fair >= 0.0) {
            return Action::AcceptTrade;
        }
        let key = (game.round(), offer.from.0);
        if p.counter_offers
            && !self.countered.contains(&key)
            && let Some(terms) = self.counter(&ctx, &their_ctx, game, t, mine_gain)
        {
            let counter = Action::CounterTrade { terms };
            if game.is_legal(&counter) {
                self.countered.insert(key);
                let money = matches!(&counter, Action::CounterTrade { terms } if terms.receive_coins + terms.give_coins > 0);
                self.pending = Some((offer.from, money, game.round(), pl.coins, pl.assets.clone()));
                return counter;
            }
        }
        Action::RejectTrade
    }

    /// The best answer to an offer we won't take as it stands: the same deal
    /// for more coins, for one more or one different token of theirs, or with
    /// one token fewer of ours. It must be good for both sides, and better for
    /// us than what was `offered`, not just worse for them.
    fn counter(&self, ctx: &Ctx, their_ctx: &Ctx, game: &Game, t: &TradeTerms, offered: f64) -> Option<TradeTerms> {
        let p = ctx.p;
        let (me, them) = (game.player(ctx.me), game.player(their_ctx.me));
        // From our side: what we would get and what we would give.
        let mut gets = vec![t.give.clone()];
        for (a, _) in them.assets.iter().filter(|(a, _)| a.is_tradeable() && t.receive.count(*a) == 0) {
            let mut more = t.give.clone();
            more.add(a, 1);
            gets.push(more.clone());
            for (b, _) in t.give.iter().filter(|(b, _)| *b != a) {
                let mut other = more.clone();
                other.remove(b, 1);
                gets.push(other);
            }
        }
        let mut gives = vec![t.receive.clone()];
        if t.receive.total() > 1 {
            for (a, _) in t.receive.iter() {
                let mut fewer = t.receive.clone();
                fewer.remove(a, 1);
                gives.push(fewer);
            }
        }
        let coins = t.give_coins as i64 - t.receive_coins as i64;
        let (cv, their_cv) = (coin_value(ctx, game), coin_value(their_ctx, game));
        let max_ask = if p.money_trades && cv > 0.05 && self.money_ok(game, them.id) {
            p.price_ladder.iter().copied().max().unwrap_or(0) as i64
        } else {
            0
        };
        // They may overpay as much as they offered to themselves.
        let limit = p.max_overpay.max(overpay(their_ctx, game, &t.give, &t.receive, coins, 0.0));
        let stakes = Stakes::new(p, game, &self.outlooks);
        let mut best: Option<(f64, TradeTerms)> = None;
        for get in gets.iter().filter(|g| them.assets.contains_all(g)) {
            for give in &gives {
                let mut mine = me.assets.clone();
                let mut theirs = them.assets.clone();
                if !mine.remove_all(give) || !theirs.remove_all(get) {
                    continue;
                }
                mine.add_all(get);
                theirs.add_all(give);
                let hands = [(me.id, &mine), (them.id, &theirs)];
                let my_gain = trade_gain(ctx, game, &hands, coins);
                let their_gain = trade_gain(their_ctx, game, &hands, -coins);
                let their_stars = star_points(their_ctx, game, &hands) - star_points(their_ctx, game, &[]);
                // The fewest extra coins that make it worth our while.
                let ask = (0..=max_ask).find(|&ask| {
                    let net = stakes.net(me.id, them.id, my_gain + cv * ask as f64, their_gain - their_cv * ask as f64);
                    net >= least_gain(p, game, coins + ask != 0)
                });
                let Some(ask) = ask else { continue };
                let theirs_after = their_gain - their_cv * ask as f64;
                let ours = my_gain + cv * ask as f64;
                if ours < offered + p.min_offer_gain || theirs_after < p.partner_gain
                    || overpay(their_ctx, game, get, give, coins + ask, their_stars) > limit
                    || coins + ask > them.coins as i64 {
                    continue;
                }
                let score = ours + 0.5 * theirs_after.min(2.0);
                if best.as_ref().is_none_or(|b| score > b.0) {
                    let terms = TradeTerms {
                        give: give.clone(),
                        give_coins: (-(coins + ask)).max(0) as u32,
                        receive: get.clone(),
                        receive_coins: (coins + ask).max(0) as u32,
                    };
                    best = Some((score, terms));
                }
            }
        }
        best.map(|(_, terms)| terms)
    }

    // --------------------------------------------------------------- produce

    fn produce(&mut self, game: &Game, me: PlayerId, legal: &[Action]) -> Action {
        if legal.contains(&Action::RollDice) {
            return Action::RollDice;
        }
        let final_round = last_round(game);
        let dice_moves = legal
            .iter()
            .any(|a| matches!(a, Action::MoveNoble { .. } | Action::MoveNobleCombined { .. }));
        if dice_moves {
            let shows = (self.p.dice_after_show && !final_round).then(|| ShowWorth::new(&self.p, game, me));
            let goal = DiceGoal { medal_moves: self.p.dice_medal_moves, medal_weight: self.p.dice_medal_weight, rivals: RivalNobles::new(&self.p, game, me), shows, known: RefCell::default() };
            let mut lines = dice_lines(&game.without_history(), me, final_round, 2, &goal);
            lines.sort_by(|a, b| b.0.total_cmp(&a.0)); // stable: the first of equals stays first
            self.dice_lines = lines.into_iter().map(|(_, a)| a).collect();
            return self.dice_lines.first().expect("dice moves are legal").clone();
        }
        if final_round {
            if legal.contains(&Action::ExchangeSpecialEventForMedal) {
                return Action::ExchangeSpecialEventForMedal;
            }
            if let (_, Some(a)) = best_medal_move(game, me, legal) {
                return a;
            }
        }
        let pl = game.player(me);
        let worth = (!final_round).then(|| ShowWorth::new(&self.p, game, me));
        legal
            .iter()
            .filter_map(|a| match a {
                Action::ProduceEvent { program, medals: 0 } | Action::ProduceFinalEvent { program } => {
                    let medals = if final_round { game.event_medals(me) } else { 0 };
                    let pv = game.event_preview(me, *program, medals)?;
                    let fresh = pl.programs.iter().any(|q| q.id == *program && !q.produced);
                    let total = pv.breakdown.total();
                    let v = worth.as_ref().map_or(total as f64, |w| w.value(*program, total, fresh, &pv.used));
                    Some((v, a.clone()))
                }
                _ => None,
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(Action::SkipEvent, |(_, a)| a)
    }

    // ----------------------------------------------------------------- close

    fn close(&mut self, game: &Game, me: PlayerId, legal: &[Action]) -> Action {
        let p = self.p.clone();
        let ctx = Ctx::new(&p, game, me);
        let mine = &game.player(me).assets;
        let value = |s: &Assets| hand_value(&ctx, game, &[(me, s)]);
        let Phase::Closing(closing) = game.phase() else { unreachable!() };
        let show = AfterShow::new(&p, game, me);
        let donation = closing.donation.filter(|_| p.closing_lookahead);
        let scored = legal.iter().filter_map(|a| match a {
            Action::DiscardAsset { asset } => with(mine, &[], &[*asset]).map(|s| (show.settled(&s, donation), a)),
            Action::RequestAsset { asset } => with(mine, &[*asset], &[]).map(|s| (value(&s), a)),
            _ => None,
        });
        let mut best: Vec<(f64, &Action)> = Vec::new();
        for (v, a) in scored {
            match best.first() {
                Some((b, _)) if v < *b => {}
                Some((b, _)) if v == *b => best.push((v, a)),
                _ => best = vec![(v, a)],
            }
        }
        if best.is_empty() {
            return legal[0].clone();
        }
        best[self.rng.below(best.len())].1.clone()
    }

    pub fn choose(&mut self, game: &Game, legal: &[Action]) -> Action {
        let Some(me) = game.current_player() else {
            return legal[0].clone();
        };
        if !matches!(game.phase(), Phase::Trading { offer: None, .. }) {
            self.note_pending(game, me);
        }
        let a = match game.phase() {
            Phase::Investing { remaining, .. } => self.invest(game, me, legal, *remaining),
            Phase::Acquiring(_) => self.acquire(game, me, legal),
            Phase::Trading { offer: None, turn, .. } => self.propose(game, me, *turn),
            Phase::Trading { .. } => self.respond(game, me, legal),
            Phase::Producing(_) => self.produce(game, me, legal),
            Phase::Closing(_) => self.close(game, me, legal),
            Phase::GameOver => legal[0].clone(),
        };
        let a = if legal.contains(&a) || game.is_legal(&a) { a } else { legal[legal.len() - 1].clone() };
        if self.p.lookahead_games == 0 {
            self.note_offer(game, me, &a);
            return a;
        }
        let luck = self.rng.next_u64();
        let also = if matches!(game.phase(), Phase::Investing { .. }) && !last_round(game) && self.p.lookahead_kinds.contains('m') {
            self.better_programs(game, me, legal, self.p.lookahead_events)
        } else if self.dice_lines.first() == Some(&a) && self.p.lookahead_kinds.contains('n') {
            self.dice_lines.iter().take(self.p.lookahead_lines).cloned().collect()
        } else if matches!(a, Action::ProposeTrade { .. }) {
            self.offer_lines.clone()
        } else {
            vec![]
        };
        let better = second_thoughts(&self.p, game, me, legal, &also, a.clone(), luck);
        if better != a && matches!(a, Action::CounterTrade { .. }) {
            self.pending = None; // that offer was never made
        }
        self.note_offer(game, me, &better);
        better
    }
}

/// What `ctx.me`'s hand is worth, star awards included, if the `changed`
/// players held those hands.
fn hand_value(ctx: &Ctx, game: &Game, changed: &[(PlayerId, &Assets)]) -> f64 {
    let hand = changed.iter().find(|c| c.0 == ctx.me).map_or(&game.player(ctx.me).assets, |c| c.1);
    plan_value(ctx, game, hand) + star_weight(ctx.p, game) * star_points(ctx, game, changed)
}

/// What a show leads to at the closing: the token we discard afterwards has to
/// be one it used, the leader gets a podium, and last place takes a token from
/// the leader. Places go by each player's best show so far.
struct AfterShow<'a> {
    game: &'a Game,
    me: PlayerId,
    /// How each player values tokens, by seat.
    ctxs: Vec<Ctx<'a>>,
    /// Each player's best show and coins, by seat, as we expect them at the
    /// closing. Players still to produce are taken to put on their best show.
    places: Vec<(u32, u32)>,
}

impl<'a> AfterShow<'a> {
    fn new(p: &'a Params, game: &'a Game, me: PlayerId) -> Self {
        let places = game
            .players()
            .iter()
            .map(|q| {
                let done = q.last_event.as_ref().is_some_and(|e| e.round == game.round());
                let coming = if done || q.id == me {
                    0
                } else {
                    q.programs
                        .iter()
                        .filter_map(|r| game.event_preview(q.id, r.id, 0))
                        .map(|pv| pv.breakdown.total())
                        .max()
                        .unwrap_or(0)
                };
                (q.best_score.max(coming), q.coins + coming)
            })
            .collect();
        let ctxs = game.players().iter().map(|q| Ctx::new(p, game, q.id)).collect();
        AfterShow { game, me, ctxs, places }
    }

    /// What our `hand` is worth once `donation` (receiver, donor) is made. The
    /// receiver likely takes the token that helps them most, but people don't
    /// always see it our way: one worth `closing_spread` less to them is about
    /// a third as likely (0 = always the best).
    fn settled(&self, hand: &Assets, donation: Option<(PlayerId, PlayerId)>) -> f64 {
        let (game, me) = (self.game, self.me);
        let ctx = &self.ctxs[me.0];
        let Some((last, leader)) = donation.filter(|&(r, d)| r != d && (r == me || d == me)) else {
            return hand_value(ctx, game, &[(me, hand)]);
        };
        let hand_of = |q: PlayerId| if q == me { hand } else { &game.player(q).assets };
        // (worth to the receiver, worth to us) of each token they could take.
        let takes: Vec<(f64, f64)> = Asset::ALL
            .into_iter()
            .filter(|a| a.is_standard())
            .filter_map(|a| Some((with(hand_of(last), &[a], &[])?, with(hand_of(leader), &[], &[a])?)))
            .map(|(t, d)| {
                let hands = [(last, &t), (leader, &d)];
                (hand_value(&self.ctxs[last.0], game, &hands), hand_value(ctx, game, &hands))
            })
            .collect();
        let Some(best) = takes.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)) else {
            return hand_value(ctx, game, &[(me, hand)]);
        };
        let spread = ctx.p.closing_spread;
        if last == me || spread <= 0.0 {
            return best.1;
        }
        let odds = |t: &(f64, f64)| ((t.0 - best.0) / spread).exp();
        takes.iter().map(|t| odds(t) * t.1).sum::<f64>() / takes.iter().map(odds).sum::<f64>()
    }

    /// The worth, in spectators, of a show with this many spectators that uses
    /// the `used` tokens.
    fn value(&self, spectators: u32, used: &Assets) -> f64 {
        let (game, me) = (self.game, self.me);
        let ctx = &self.ctxs[me.0];
        let mine = &game.player(me).assets;
        let now = hand_value(ctx, game, &[]);

        let mut places = self.places.clone();
        places[me.0].0 = places[me.0].0.max(spectators);
        places[me.0].1 += spectators;
        let mut podium = 0.0;
        let mut donation = None;
        if game.supply().podiums > 0 {
            let seats = || (0..places.len()).map(PlayerId);
            let leader = seats().max_by_key(|q| places[q.0]).expect("players");
            let last = seats().min_by_key(|q| places[q.0]).expect("players");
            if leader == me {
                podium = game.rules().scoring.podium_bonus as f64;
            }
            donation = Some((last, leader));
        }
        let (tokens, place) = (ctx.p.show_token_weight, ctx.p.show_place_weight);
        // Each token we could discard: (hand value then, after the donation).
        let discards: Vec<(f64, f64)> = used
            .iter()
            .filter_map(|(a, _)| with(mine, &[], &[a]))
            .map(|h| (hand_value(ctx, game, &[(me, &h)]), self.settled(&h, donation)))
            .collect();
        let score = |&(kept, settled): &(f64, f64)| tokens * (kept - now) + place * (podium + settled - kept);
        let by = |d: &(f64, f64)| if ctx.p.closing_lookahead { d.1 } else { d.0 };
        discards
            .iter()
            .max_by(|a, b| by(a).total_cmp(&by(b)))
            .map_or_else(|| score(&(now, self.settled(mine, donation))), score)
    }
}

/// What a show before the final round is worth, in spectators: those it draws,
/// what a first production adds later, and what follows at the closing.
struct ShowWorth<'a> {
    fresh_bonus: f64,
    after: Option<AfterShow<'a>>,
    /// What follows each (program, spectators) worked out so far: many noble
    /// moves lead to the same show.
    known: RefCell<HashMap<(u8, u32), f64>>,
}

impl<'a> ShowWorth<'a> {
    fn new(p: &'a Params, game: &'a Game, me: PlayerId) -> Self {
        ShowWorth {
            fresh_bonus: p.fresh_program_weight * game.rules().scoring.previous_program_bonus as f64,
            after: (p.show_token_weight + p.show_place_weight > 0.0).then(|| AfterShow::new(p, game, me)),
            known: RefCell::default(),
        }
    }

    fn value(&self, program: u8, spectators: u32, fresh: bool, used: &Assets) -> f64 {
        let after = self.after.as_ref().map_or(0.0, |s| {
            *self.known.borrow_mut().entry((program, spectators)).or_insert_with(|| s.value(spectators, used))
        });
        spectators as f64 + if fresh { self.fresh_bonus } else { 0.0 } + after
    }
}

/// Whether a token in a market is as good as a medal: an Emperor becomes one
/// on the spot, and a SpecialEvent can be exchanged for one later.
fn is_medal(a: Asset) -> bool {
    matches!(a, Asset::Emperor | Asset::SpecialEvent)
}

/// What the tokens in an open market are worth to `ctx.me`, stars and medals
/// included.
fn batch_gain(ctx: &Ctx, game: &Game, market: usize) -> f64 {
    let batch = &game.markets()[market];
    let now = &game.player(ctx.me).assets;
    let mut after = now.clone();
    batch.iter().filter(|a| !is_medal(**a)).for_each(|&a| after.add(a, 1));
    let stars = star_points(ctx, game, &[(ctx.me, &after)]) - star_points(ctx, game, &[]);
    plan_value(ctx, game, &after) - plan_value(ctx, game, now)
        + ctx.p.auction_star_weight * star_weight(ctx.p, game) * stars
        + (medals_in(game, ctx.me, batch) * game.rules().scoring.medal_bonus) as f64
}

/// The best `batch_gain` among the other open markets, or 0.
fn best_other_batch(ctx: &Ctx, game: &Game, market: usize) -> f64 {
    let others = (0..game.markets().len()).filter(|&m| m != market && !game.markets()[m].is_empty());
    others.map(|m| batch_gain(ctx, game, m)).fold(0.0, f64::max)
}

/// How many medals a market batch is good for to `me`. An Emperor needs one in
/// the supply right now. A SpecialEvent can wait for one, and in the final
/// round everybody's medals go back there as they are spent.
fn medals_in(game: &Game, me: PlayerId, batch: &[Asset]) -> u32 {
    let count = |a: Asset| batch.iter().filter(|b| **b == a).count() as u32;
    let supply = game.supply().medals;
    let emperors = count(Asset::Emperor).min(supply);
    let n = game.num_players();
    let order = |q: PlayerId| (q.0 + n - game.start_player().0) % n;
    let freed = game.players().iter().any(|q| order(q.id) <= order(me) && q.medals > 0);
    let later = !last_round(game) || supply > emperors || freed;
    let events = if later { count(Asset::SpecialEvent) } else { 0 };
    emperors + events
}

/// What a star point is worth in a trade. Stars change hands until the final
/// round's trading, and after that they are points like any other.
fn star_weight(p: &Params, game: &Game) -> f64 {
    if last_round(game) { p.final_star_weight } else { p.star_weight }
}

/// Final round: open the batch that adds the most points to our final event,
/// if they beat the medals it takes to pay for it.
fn open_for_final_event(ctx: &Ctx, game: &Game, legal: &[Action]) -> Option<Action> {
    let me = game.player(ctx.me);
    let rules = game.rules();
    let def = ctx.target(game, &me.assets).and_then(|id| game.config().event(id))?;
    let medal_points = rules.scoring.medal_bonus as f64;
    let worth = |assets: &Assets| event_points(def, assets) + star_points(ctx, game, &[(ctx.me, assets)]);
    let now = worth(&me.assets);
    let gain = |batch: &[Asset]| {
        let mut after = me.assets.clone();
        batch.iter().filter(|a| !is_medal(**a)).for_each(|&a| after.add(a, 1));
        worth(&after) - now + medals_in(game, ctx.me, batch) as f64 * medal_points
    };
    let (points, market) = (0..game.markets().len())
        .filter(|&m| !game.markets()[m].is_empty())
        .map(|m| (gain(&game.markets()[m]), m))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let bid = rules.acquiring.minimum_opening_bid;
    let medals = bid.saturating_sub(me.coins).div_ceil(rules.medals.coin_value);
    if medals > me.medals || points - medals as f64 * medal_points < ctx.p.final_net_gain {
        return None;
    }
    let action = if medals > 0 { Action::ExchangeMedalForCoins } else { Action::StartAuction { market, bid } };
    legal.contains(&action).then_some(action)
}

/// What buying `def` for `cost` in the final round should come to: its points,
/// with stars, after the shop that helps it most, less the medals cashed for
/// both. Each rival who opens a shop first may take the one we want, and then
/// the next best has to do.
fn final_event_worth(ctx: &Ctx, game: &Game, def: &EventDef, cost: u32) -> f64 {
    let me = game.player(ctx.me);
    let rules = game.rules();
    let medal_points = rules.scoring.medal_bonus as f64;
    let medals_for = |price: u32, coins: u32| price.saturating_sub(coins).div_ceil(rules.medals.coin_value);
    let to_buy = medals_for(cost, me.coins);
    if to_buy > me.medals {
        return f64::NEG_INFINITY;
    }
    let coins = me.coins + to_buy * rules.medals.coin_value - cost;
    let bid = rules.acquiring.minimum_opening_bid;
    let to_open = medals_for(bid, coins);
    let worth = |assets: &Assets| {
        ctx.points_with_fill(def, assets, ctx.p.final_shop_fill) + star_points_for(ctx, game, def, &[(ctx.me, assets)])
    };
    let without = worth(&me.assets);
    let mut shops: Vec<f64> = vec![];
    if to_buy + to_open <= me.medals {
        for batch in game.markets().iter().filter(|m| !m.is_empty()) {
            let mut after = me.assets.clone();
            batch.iter().filter(|a| !is_medal(**a)).for_each(|&a| after.add(a, 1));
            let medals = medals_in(game, ctx.me, batch) as f64 - to_open as f64;
            shops.push(worth(&after) + medals * medal_points);
        }
    }
    shops.sort_by(|a, b| b.total_cmp(a));
    let n = game.num_players();
    let first = (ctx.me.0 + n - game.start_player().0) % n;
    let keep = ctx.p.final_shop_keep.powi(first as i32);
    let (mut value, mut left) = (0.0, 1.0);
    for shop in shops.into_iter().take_while(|&v| v > without) {
        value += left * keep * shop;
        left *= 1.0 - keep;
    }
    value + left * without - to_buy as f64 * medal_points
}

fn best_final_total(game: &Game, me: PlayerId) -> u32 {
    let p = game.player(me);
    p.programs
        .iter()
        .filter_map(|q| game.event_preview(me, q.id, game.event_medals(me)))
        .map(|pv| pv.breakdown.total())
        .max()
        .unwrap_or(0)
}

/// The final show's points if at most one more medal is spent on moving a
/// noble, and that move if it helps.
fn best_medal_move(game: &Game, me: PlayerId, legal: &[Action]) -> (u32, Option<Action>) {
    let rules = game.rules();
    let board = rules.board.size;
    let arena = game.player(me).arena;
    let mut best = (best_final_total(game, me), None);
    for a in legal {
        let Action::MedalMoveNoble { noble, delta } = a else { continue };
        let lands = (game.nobles()[*noble].position as i16 + *delta as i16).rem_euclid(board as i16) as u8;
        if !arena.contains(lands, board) && !rules.is_resting_place(lands) {
            continue; // nothing to gain
        }
        let mut next = game.clone();
        if next.apply(a.clone()).is_ok() {
            let v = best_final_total(&next, me);
            if v > best.0 {
                best = (v, Some(a.clone()));
            }
        }
    }
    best
}

/// What moving nobles is for.
struct DiceGoal<'a> {
    /// In the final round, count what a medal could still do after the dice.
    medal_moves: bool,
    medal_weight: f64,
    rivals: RivalNobles,
    /// Judge shows as when choosing one, not just by their spectators.
    shows: Option<ShowWorth<'a>>,
    /// Values already worked out, by where the nobles stand and our medals:
    /// the two dice often lead to the same place in either order.
    known: RefCell<Vec<(Vec<u8>, f64)>>,
}

impl DiceGoal<'_> {
    fn value_at(&self, place: &[u8]) -> Option<f64> {
        self.known.borrow().iter().find(|(p, _)| p == place).map(|k| k.1)
    }
}

/// Where the nobles stand, and our medals.
fn place(game: &Game, me: PlayerId) -> Vec<u8> {
    game.nobles().iter().map(|n| n.position).chain([game.player(me).medals as u8]).collect()
}

/// The `place` a move with the last die leads to.
fn landing(game: &Game, me: PlayerId, a: &Action) -> Option<Vec<u8>> {
    let Phase::Producing(pr) = game.phase() else { return None };
    let (noble, distance) = match *a {
        Action::MoveNobleCombined { noble, distance } => (noble, distance),
        Action::MoveNoble { noble, distance, .. } if pr.used.iter().filter(|u| !**u).count() == 1 => (noble, distance),
        _ => return None,
    };
    let mut place = place(game, me);
    let to = (place[noble] + distance) % game.rules().board.size;
    place[noble] = to;
    *place.last_mut()? += game.rules().is_resting_place(to) as u8;
    Some(place)
}

fn dice_value(game: &Game, me: PlayerId, final_round: bool, goal: &DiceGoal) -> f64 {
    if final_round {
        // Our turn goes on once the dice are used: a medal can still bring in a
        // noble that is only just outside.
        let count_medals = goal.medal_moves && game.current_player() == Some(me);
        return if count_medals { best_medal_move(game, me, &game.legal_actions()).0 } else { best_final_total(game, me) } as f64;
    }
    let p = game.player(me);
    let best = p
        .programs
        .iter()
        .filter_map(|q| Some((q, game.event_preview(me, q.id, 0)?)))
        .map(|(q, pv)| {
            let total = pv.breakdown.total();
            goal.shows.as_ref().map_or(total as f64, |s| s.value(q.id, total, !q.produced, &pv.used))
        })
        .fold(f64::NEG_INFINITY, f64::max);
    p.medals as f64 * goal.medal_weight + if best.is_finite() { best } else { 0.0 }
}

/// What nobles are worth to the rivals who still have to produce this round.
struct RivalNobles {
    /// By square: how surely a noble there ends up in a rival's arena, summed
    /// over the rivals and times `dice_rival_weight`.
    chance: Vec<f64>,
}

impl RivalNobles {
    fn new(p: &Params, game: &Game, me: PlayerId) -> Self {
        let rules = game.rules();
        let board = rules.board.size;
        let n = game.num_players();
        let order = |q: PlayerId| (q.0 + n - game.start_player().0) % n;
        let chance = |square: u8| -> f64 {
            let rivals = game.players().iter().filter(|q| order(q.id) > order(me));
            rivals
                .map(|q| {
                    let lands = |d: u8| q.arena.contains((square + d) % board, board);
                    if lands(0) {
                        return 1.0;
                    }
                    let faces = &rules.dice.faces;
                    let one = |f: &DieFace| f.values().iter().any(|&v| lands(v));
                    if !q.loge {
                        return faces.iter().filter(|f| one(f)).count() as f64 / faces.len() as f64;
                    }
                    let both = |f: &DieFace, g: &DieFace| f.values().iter().any(|&v| g.values().iter().any(|&w| lands(v + w)));
                    let hits = faces.iter().flat_map(|f| faces.iter().map(move |g| (f, g)));
                    hits.filter(|(f, g)| one(f) || one(g) || both(f, g)).count() as f64 / (faces.len() * faces.len()) as f64
                })
                .sum()
        };
        RivalNobles { chance: (0..board).map(|s| p.dice_rival_weight * chance(s)).collect() }
    }

    fn cost(&self, game: &Game) -> f64 {
        game.nobles().iter().map(|n| self.chance[n.position as usize] * game.rules().noble_value(n.kind) as f64).sum()
    }
}

fn best_dice_line(game: &Game, me: PlayerId, final_round: bool, depth: u32, goal: &DiceGoal) -> f64 {
    let still_rolling = matches!(game.phase(), Phase::Producing(pr) if pr.used.iter().any(|u| !u))
        && game.current_player() == Some(me);
    if depth == 0 || !still_rolling {
        let place = place(game, me);
        if let Some(v) = goal.value_at(&place) {
            return v;
        }
        let v = dice_value(game, me, final_round, goal) - goal.rivals.cost(game);
        goal.known.borrow_mut().push((place, v));
        return v;
    }
    dice_lines(game, me, final_round, depth, goal).into_iter().map(|(v, _)| v).fold(f64::NEG_INFINITY, f64::max)
}

/// Every noble move we could make now, with what the rest of the dice can make
/// of it.
fn dice_lines(game: &Game, me: PlayerId, final_round: bool, depth: u32, goal: &DiceGoal) -> Vec<(f64, Action)> {
    let moves = game.legal_actions().into_iter().filter(|a| matches!(a, Action::MoveNoble { .. } | Action::MoveNobleCombined { .. }));
    moves
        .map(|a| {
            if let Some(v) = landing(game, me, &a).and_then(|place| goal.value_at(&place)) {
                return (v, a);
            }
            let mut next = game.clone();
            next.apply_known_legal(a.clone());
            (best_dice_line(&next, me, final_round, depth - 1, goal), a)
        })
        .collect()
}

/// Expand toward the nearest noble resting place the finished arena can still
/// reach (landing a noble there earns a medal and it counts for the show), then
/// toward a square with a noble on it now, then right.
pub(crate) fn expansion(game: &Game, me: PlayerId, legal: &[Action]) -> Option<Action> {
    let rules = game.rules();
    let board = rules.board.size;
    let arena = game.player(me).arena;
    let room = rules.arena.max_squares.saturating_sub(arena.len);
    [Side::Left, Side::Right]
        .into_iter()
        .filter(|s| legal.contains(&Action::ExpandArena { side: *s }))
        .max_by_key(|s| {
            let sq = arena.expansion_square(*s, board);
            let nearness = (0..room)
                .map(|k| match s {
                    Side::Left => (sq + board - k) % board,
                    Side::Right => (sq + k) % board,
                })
                .take_while(|q| game.arena_owner(*q).is_none())
                .position(|q| rules.is_resting_place(q))
                .map_or(0, |k| room as usize - k);
            let noble_here = game.nobles().iter().any(|n| n.position == sq);
            (nearness, noble_here)
        })
        .map(|side| Action::ExpandArena { side })
}

#[cfg(test)]
mod tests {
    use super::*;
    use impresario_engine::GameConfig;
    use impresario_engine::agent::Agent;
    use std::sync::Arc;

    /// From every starting arena, expanding all the way takes in a resting
    /// place whenever one is within reach on either side.
    #[test]
    fn expansions_head_for_a_resting_place() {
        let config = Arc::new(GameConfig::embedded());
        for n in [3, 4, 5] {
            for seat in 0..n {
                let mut game = Game::new(config.clone(), n, 1).unwrap();
                let rules = game.rules().clone();
                let (size, max) = (rules.board.size, rules.arena.max_squares);
                let start = game.players()[seat].arena;
                let room = max - start.len;
                let reachable = (1..=room).any(|k| {
                    rules.is_resting_place((start.start + size - k) % size)
                        || rules.is_resting_place((start.start + start.len - 1 + k) % size)
                });
                while game.players()[seat].arena.len < max {
                    let me = game.current_player().unwrap();
                    let legal = game.legal_actions();
                    let expand = (me.0 == seat).then(|| expansion(&game, me, &legal)).flatten();
                    let action = expand
                        .or_else(|| legal.contains(&Action::EndInvesting).then_some(Action::EndInvesting))
                        .unwrap_or_else(|| crate::CoreAgent::with_params(1, Params::default()).choose_action(&game, &legal));
                    game.apply(action).unwrap();
                }
                let squares = game.players()[seat].arena.squares(size);
                let reached = squares.iter().any(|q| rules.is_resting_place(*q));
                assert_eq!(reached, reachable, "{n} players, seat {}: {squares:?}", seat + 1);
            }
        }
    }

    /// 4 points are worth taking even if a rival gets 6.
    #[test]
    fn a_rivals_gain_counts_but_does_not_have_to_be_smaller() {
        let p = Params::default();
        assert!(net_gain(&p, 4.0, 6.0) >= p.accept_gain.max(p.accept_money_gain));
        assert!(net_gain(&p, 1.0, 8.0) < 0.0);
    }

    /// A Musician and 15 coins for a Cage is always too much to ask; a Cage
    /// and 15 coins for a Musician is sometimes fair, for someone who needs it
    /// or would win a star with it.
    #[test]
    fn a_musician_is_usually_worth_more_than_a_cage() {
        let p = Params::default();
        let config = Arc::new(GameConfig::embedded());
        let one = |a: Asset| [a].into_iter().collect::<Assets>();
        let (musician, cage) = (one(Asset::Musician), one(Asset::Cage));
        let (mut fair, mut unfair) = (0, 0);
        for seed in 0..12u64 {
            let mut game = Game::new(config.clone(), 4, seed).unwrap();
            let mut cores: Vec<Core> = (0..4).map(|i| Core::new(seed * 7 + i, p.clone())).collect();
            while let Some(me) = game.current_player() {
                if matches!(game.phase(), Phase::Trading { offer: None, .. }) {
                    for q in game.players() {
                        let ctx = Ctx::new(&p, &game, q.id);
                        if q.assets.count(Asset::Musician) > 0 {
                            let over = overpay(&ctx, &game, &musician, &cage, 15, 0.0);
                            assert!(over > p.max_overpay, "seed {seed} {}: {over}", q.id);
                        }
                        if q.assets.count(Asset::Cage) > 0 {
                            let after = with(&q.assets, &[Asset::Musician], &[Asset::Cage]).unwrap();
                            let stars = star_points(&ctx, &game, &[(q.id, &after)]) - star_points(&ctx, &game, &[]);
                            let over = overpay(&ctx, &game, &cage, &musician, 15, stars);
                            if over <= p.max_overpay { fair += 1 } else { unfair += 1 }
                        }
                    }
                }
                let action = cores[me.0].choose(&game, &game.legal_actions());
                game.apply(action).unwrap();
            }
        }
        assert!(fair > 0 && unfair > 0, "{fair} fair, {unfair} unfair");
    }

    /// From an online game: in round 1 a player holding exactly the tokens of
    /// Race of Janus was asked for one of its Horses and 9 coins.
    #[test]
    fn prices_count_programs_the_partner_owns() {
        let p = Params::default();
        let mut game = Game::new(Arc::new(GameConfig::embedded()), 4, 2317862621104292).unwrap();
        let open = |market| Action::StartAuction { market, bid: 8 };
        let pass = Action::PassBid;
        for a in [
            vec![Action::BuildLoge; 4],
            vec![open(3), pass.clone(), pass.clone(), pass.clone()],
            vec![open(0), pass.clone(), pass.clone()],
            vec![open(1), pass.clone()],
            vec![open(3), Action::EndTrading],
        ]
        .concat()
        {
            game.apply(a).unwrap();
        }
        let them = PlayerId(0);
        let janus = game.config().event(4).unwrap();
        assert!(game.player(them).owns_program(4) && missing(janus, &game.player(them).assets).is_empty());
        let ctx = Ctx::new(&p, &game, them);
        let one = |a: Asset| [a].into_iter().collect::<Assets>();
        let ask = |coins| overpay(&ctx, &game, &one(Asset::Horse), &one(Asset::Gladiator), coins, 0.0);
        assert!(ask(9) > p.max_overpay, "{}", ask(9));
        assert!(ask(0) <= p.max_overpay, "{}", ask(0));
    }

    /// The online game AEJPNM after its first `moves` moves.
    fn aejpnm(moves: usize) -> Game {
        saved(include_str!("../testdata/aejpnm.json"), moves)
    }

    /// A saved game after its first `moves` moves.
    fn saved(json: &str, moves: usize) -> Game {
        let saved: serde_json::Value = serde_json::from_str(json).unwrap();
        let history: Vec<Action> = serde_json::from_value(saved["history"].clone()).unwrap();
        let players = saved["seats"].as_array().unwrap().len();
        Game::replay(Arc::new(GameConfig::embedded()), players, saved["seed"].as_u64().unwrap(), &history[..moves]).unwrap()
    }

    /// The bot held 5 Gladiators and their star. Discarding one gave the star
    /// to a rival who also had 5; its spare Horse cost nothing.
    #[test]
    fn closing_discards_keep_stars() {
        let game = aejpnm(195);
        let action = Core::new(1, Params::default()).choose(&game, &game.legal_actions());
        assert_eq!(action, Action::DiscardAsset { asset: Asset::Horse });
    }

    /// One Ship short of a complete final event, with 3 coins and 4 medals: the
    /// Ship is worth 5 points and the medal that pays for it 3.
    #[test]
    fn cashes_a_medal_for_the_last_token_of_the_final_event() {
        let mut game = aejpnm(212);
        let mut core = Core::new(1, Params::default());
        let action = core.choose(&game, &game.legal_actions());
        assert_eq!(action, Action::ExchangeMedalForCoins);
        game.apply(action).unwrap();
        let action = core.choose(&game, &game.legal_actions());
        let Action::StartAuction { market, .. } = action else { panic!("{action:?}") };
        assert!(game.markets()[market].contains(&Asset::Ship));
    }

    fn jkm8rn(moves: usize) -> Game {
        saved(include_str!("../testdata/jkm8rn.json"), moves)
    }

    /// Round 4: the bot leads, so last place takes a token from it after the
    /// discard. It used to give up a Scenery it needed and then lose the
    /// Comedian too.
    #[test]
    fn the_closing_discard_expects_last_places_request() {
        let game = jkm8rn(192);
        assert_eq!(choice(&game), Action::DiscardAsset { asset: Asset::Comedian });
        let before = Params { closing_lookahead: false, ..Params::default() };
        let action = Core::new(1, before).choose(&game, &game.legal_actions());
        assert_eq!(action, Action::DiscardAsset { asset: Asset::Scenery });
    }

    /// Final round: no noble move helps the bot's own show, and the Emperor
    /// (noble 0, the first listed) would go toward two players yet to produce.
    #[test]
    fn equal_noble_moves_are_settled_by_what_rivals_get() {
        let mut game = jkm8rn(222);
        game.apply(Action::RollDice).unwrap();
        let emperor = |a: &Action| matches!(a, Action::MoveNoble { noble: 0, .. } | Action::MoveNobleCombined { noble: 0, .. });
        assert!(!emperor(&choice(&game)));
        let before = Params { dice_rival_weight: 0.0, ..Params::default() };
        assert!(emperor(&Core::new(1, before).choose(&game, &game.legal_actions())));
    }

    /// Round 4: the bot cashed a medal to open a market and then found that
    /// the market cost money its final event needed.
    #[test]
    fn no_medal_is_cashed_for_a_market_it_wont_open() {
        assert_eq!(choice(&jkm8rn(150)), Action::PassAuctions);
    }

    /// What a trade is worth to `who`, judged as when answering an offer.
    fn gain_for(p: &Params, game: &Game, who: PlayerId, from: PlayerId, to: PlayerId, t: &TradeTerms) -> f64 {
        let (mut a, mut b) = (game.player(from).assets.clone(), game.player(to).assets.clone());
        assert!(a.remove_all(&t.give) && b.remove_all(&t.receive));
        a.add_all(&t.receive);
        b.add_all(&t.give);
        let coins = t.receive_coins as i64 - t.give_coins as i64;
        let ctx = Ctx::answering(p, game, who);
        trade_gain(&ctx, game, &[(from, &a), (to, &b)], if who == from { coins } else { -coins })
    }

    /// Plays whole games: no offer or counter-offer is bad for the partner,
    /// counters use tokens and happen in the final round too, and coin offers
    /// resume the round after two refusals. The first seat also makes offers it
    /// wouldn't accept itself, as people do, so there is something to counter.
    #[test]
    fn offers_are_good_for_both_sides() {
        let p = Params::default();
        let config = Arc::new(GameConfig::embedded());
        let (mut token_counters, mut final_counters) = (0, 0);
        for seed in 0..48u64 {
            let mut game = Game::new(config.clone(), 4, seed).unwrap();
            let mut cores: Vec<Core> = (0..4).map(|i| Core::new(seed * 7 + i, p.clone())).collect();
            cores[0].p.acceptable_offers = false;
            while let Some(me) = game.current_player() {
                let action = cores[me.0].choose(&game, &game.legal_actions());
                let offer = match (&action, game.phase()) {
                    (Action::ProposeTrade { to, terms }, _) => Some((*to, terms)),
                    (Action::CounterTrade { terms }, Phase::Trading { offer: Some(o), .. }) => {
                        let same_tokens = terms.give == o.terms.receive && terms.receive == o.terms.give;
                        token_counters += !same_tokens as u32;
                        final_counters += last_round(&game) as u32;
                        Some((o.from, terms))
                    }
                    _ => None,
                };
                if let Some((to, terms)) = offer {
                    let theirs = gain_for(&p, &game, to, me, to, terms);
                    assert!(theirs > -1e-9, "seed {seed}: {terms:?} costs {to} {theirs}");
                    let coins = |t: &TradeTerms| t.receive_coins as i64 - t.give_coins as i64;
                    let their_ctx = Ctx::new(&p, &game, to);
                    let mut mine = game.player(me).assets.clone();
                    let mut after = game.player(to).assets.clone();
                    mine.remove_all(&terms.give);
                    mine.add_all(&terms.receive);
                    after.remove_all(&terms.receive);
                    after.add_all(&terms.give);
                    let stars = star_points(&their_ctx, &game, &[(me, &mine), (to, &after)])
                        - star_points(&their_ctx, &game, &[]);
                    let asked = overpay(&their_ctx, &game, &terms.receive, &terms.give, coins(terms), stars);
                    // A counter may ask for as much as they offered to overpay.
                    let own = match game.phase() {
                        Phase::Trading { offer: Some(o), .. } => {
                            overpay(&their_ctx, &game, &o.terms.give, &o.terms.receive, -coins(&o.terms), 0.0)
                        }
                        _ => 0.0,
                    };
                    assert!(asked <= p.max_overpay.max(own) + 1e-9, "seed {seed}: {terms:?} is lopsided");
                }
                game.apply(action).unwrap();
            }
        }
        assert!(token_counters > 0 && final_counters > 0);
    }

    /// A local game where the last bot asked the person in seat 0 for their
    /// only Priest five times in this turn. Now a no settles it.
    #[test]
    fn a_refused_token_is_not_asked_for_again() {
        for moves in [137, 208] {
            let mut game = saved(include_str!("../testdata/local-priest.json"), moves);
            let me = game.current_player().unwrap();
            let mut core = Core::new(1, Params::default());
            let mut asked = HashSet::new();
            while game.current_player() == Some(me) && matches!(game.phase(), Phase::Trading { .. }) {
                let action = core.choose(&game, &game.legal_actions());
                let offer = matches!(action, Action::ProposeTrade { .. });
                if let Action::ProposeTrade { to, terms } = &action {
                    let tokens: Vec<_> = terms.receive.iter().collect();
                    assert!(asked.insert((*to, tokens)), "asked again: {terms:?}");
                }
                game.apply(action).unwrap();
                if offer {
                    game.apply(Action::RejectTrade).unwrap();
                }
            }
        }
    }

    /// The same game: the person's best events were close together and most
    /// needed a Priest, so their only one was no spare.
    #[test]
    fn a_token_most_open_events_need_is_not_a_spare() {
        let game = saved(include_str!("../testdata/local-priest.json"), 137);
        let worth = |spread: f64| {
            let p = Params { open_event_spread: spread, ..Params::default() };
            let ctx = Ctx::new(&p, &game, PlayerId(0));
            let hand = &game.player(PlayerId(0)).assets;
            plan_value(&ctx, &game, hand) - plan_value(&ctx, &game, &with(hand, &[], &[Asset::Priest]).unwrap())
        };
        assert!(worth(0.0) < 0.5 && worth(Params::default().open_event_spread) > 1.0);
    }

    /// Another local game: a bot asked for a Joker and 4 coins for a Comedian.
    #[test]
    fn a_joker_is_worth_more_than_the_token_it_replaces() {
        let mut game = saved(include_str!("../testdata/local-joker.json"), 84);
        let p = Params::default();
        let me = game.current_player().unwrap();
        let ctx = Ctx::new(&p, &game, PlayerId(0));
        let one = |a: Asset| [a].into_iter().collect::<Assets>();
        let kept = with(&game.player(PlayerId(0)).assets, &[], &[Asset::Joker]).unwrap();
        assert!(coin_worth(&ctx, &game, &kept, &one(Asset::Joker)) > coin_worth(&ctx, &game, &kept, &one(Asset::Comedian)));
        let mut core = Core::new(1, p.clone());
        while game.current_player() == Some(me) && matches!(game.phase(), Phase::Trading { .. }) {
            let action = core.choose(&game, &game.legal_actions());
            let offer = matches!(action, Action::ProposeTrade { .. });
            if let Action::ProposeTrade { terms, .. } = &action {
                assert!(terms.receive.count(Asset::Joker) == 0 || terms.give.total() > 1, "{terms:?}");
            }
            game.apply(action).unwrap();
            if offer {
                game.apply(Action::RejectTrade).unwrap();
            }
        }
    }

    /// Final round of a local game: a person offered the runaway leader a
    /// Decoration for a Comedian. It gained the leader a point and the person
    /// ten, still far behind, but the leader refused.
    #[test]
    fn a_safe_leader_takes_a_point_in_the_final_round() {
        for moves in [248, 250, 254, 256] {
            let game = saved(include_str!("../testdata/local-comedian.json"), moves);
            let leader = game.current_player().unwrap();
            let answer = |p: Params| Core::new(1, p).choose(&game, &game.legal_actions());
            assert_eq!(answer(Params::default()), Action::AcceptTrade, "move {moves}");
            let before = Params { final_win_weight: 0.0, final_accept_gain: 1.0, ..Params::default() };
            assert_eq!(answer(before), Action::RejectTrade, "move {moves}");
            // The same deal is refused by a leader it would put at risk.
            let p = Params::default();
            let mut close = Stakes::new(&p, &game, &Outlooks::default());
            close.finals[0].0 = close.finals[leader.0].0 - 5.0;
            assert!(close.net(leader, PlayerId(0), 1.0, 10.0) < 0.0);
        }
        // A Decoration for a Torch would have gained it nothing.
        let game = saved(include_str!("../testdata/local-comedian.json"), 252);
        assert_ne!(Core::new(1, Params::default()).choose(&game, &game.legal_actions()), Action::AcceptTrade);
    }

    /// Final round of online game CDAQV0, `moves` in: one bot had 8 coins and a
    /// complete event, another 3 medals and one token short of its own.
    fn cdaqv0(moves: usize) -> Game {
        saved(include_str!("../testdata/cdaqv0.json"), moves)
    }

    /// Round 4: Amphitryon would have drawn 24 spectators and Cavalry of
    /// Spartacus 15, but Cavalry leaves the player with better tokens after
    /// the closing. Connor chose it, and so should the bot.
    #[test]
    fn a_smaller_show_that_leaves_better_tokens_wins() {
        let game = aejpnm(185);
        assert!(matches!(choice(&game), Action::ProduceEvent { program: 10, .. }));
        let p = Params { show_token_weight: 0.0, show_place_weight: 0.0, ..Params::default() };
        let by_spectators = Core::new(1, p).choose(&game, &game.legal_actions());
        assert!(matches!(by_spectators, Action::ProduceEvent { program: 2, .. }));
    }

    /// Round 4: two shows draw 25 spectators, and the bot picks the one that
    /// uses the token it can best do without.
    #[test]
    fn equal_shows_are_settled_by_the_tokens_they_leave() {
        assert!(matches!(choice(&cdaqv0(285)), Action::ProduceEvent { program: 4, .. }));
    }

    /// Online game NDTEV7 after its first `moves` moves; the bot is player 4.
    fn ndtev7(moves: usize) -> Game {
        saved(include_str!("../testdata/ndtev7.json"), moves)
    }

    /// Final round: the bot is one token short of The Galleys of Apollo (38)
    /// and two short of Legendary Lion Hunters (42), and an open shop has both
    /// of those.
    #[test]
    fn the_final_event_counts_the_open_shops() {
        let game = ndtev7(221);
        assert_eq!(choice(&game), Action::BuyProgram { program: 25 });
        let p = Params { final_shop_keep: 0.0, ..Params::default() };
        let by_hand = Core::new(1, p).choose(&game, &game.legal_actions());
        assert_eq!(by_hand, Action::BuyProgram { program: 24 });
    }

    /// Round 4: 8 coins for a spare Lion save it a medal in the final round,
    /// where it needs money for its event and then for a shop. 6 don't.
    #[test]
    fn sells_a_spare_for_coins_the_final_round_needs() {
        assert_ne!(choice(&ndtev7(182)), Action::AcceptTrade);
        assert_eq!(choice(&ndtev7(184)), Action::AcceptTrade);
        for before in [Params { coin_reserve: 0.0, ..Params::default() }, Params { accept_money_gain: 2.0, ..Params::default() }] {
            let game = ndtev7(184);
            assert_ne!(Core::new(1, before).choose(&game, &game.legal_actions()), Action::AcceptTrade);
        }
    }

    fn choice(game: &Game) -> Action {
        Core::new(1, Params::default()).choose(game, &game.legal_actions())
    }

    /// Its last 8 coins buy a SpecialEvent token, which is a medal for its
    /// event though none are left in the supply.
    #[test]
    fn buys_a_special_event_with_its_last_coins() {
        let mut game = cdaqv0(308);
        let me = game.current_player().unwrap();
        let open = choice(&game);
        assert_eq!(open, Action::StartAuction { market: 3, bid: 8 });
        assert!(game.markets()[3].contains(&Asset::SpecialEvent));
        assert_eq!(game.supply().medals, 0);
        game.apply(open).unwrap();
        // The others pass on everything until this bot has produced.
        while game.player(me).last_event.as_ref().is_none_or(|e| e.round < 5) {
            let legal = game.legal_actions();
            let pass = [Action::PassBid, Action::PassAuctions, Action::EndTrading];
            let action = match pass.iter().find(|a| legal.contains(a)) {
                Some(a) => a.clone(),
                None => choice(&game),
            };
            game.apply(action).unwrap();
        }
        assert_eq!(game.player(me).assets.count(Asset::SpecialEvent), 0);
    }

    /// Two medals (6 points) buy a Horse (5) and a SpecialEvent (3).
    #[test]
    fn cashes_medals_for_a_missing_token_and_a_special_event() {
        assert_eq!(choice(&cdaqv0(321)), Action::ExchangeMedalForCoins);
    }

    /// A Horse for a spare Scenery wins the bot the Horse star, 4 sure points,
    /// though it helps the other player's event more.
    #[test]
    fn takes_a_star_for_a_spare_token_in_the_final_round() {
        assert_eq!(choice(&cdaqv0(336)), Action::AcceptTrade);
    }

    /// Bots of this kind don't waste offers on each other.
    #[test]
    fn bots_accept_each_others_offers() {
        let config = Arc::new(GameConfig::embedded());
        for seed in 0..6u64 {
            let mut game = Game::new(config.clone(), 4, seed).unwrap();
            let mut cores: Vec<Core> = (0..4).map(|i| Core::new(seed * 7 + i, Params::default())).collect();
            while let Some(me) = game.current_player() {
                let action = cores[me.0].choose(&game, &game.legal_actions());
                assert!(!matches!(action, Action::RejectTrade), "seed {seed}: {:?}", game.phase());
                game.apply(action).unwrap();
            }
        }
    }

    #[test]
    fn coin_offers_resume_the_next_round() {
        let config = Arc::new(GameConfig::embedded());
        let mut game = Game::new(config, 4, 1).unwrap();
        let mut core = Core::new(1, Params::default());
        let q = PlayerId(1);
        core.money_log = vec![(0, 0, 0); 4];
        core.money_log[1] = (game.round(), core.p.money_refusals, 0);
        assert!(!core.money_ok(&game, q));
        let round = game.round();
        while game.round() == round {
            let action = core.choose(&game, &game.legal_actions());
            game.apply(action).unwrap();
            core.money_log[1] = (round, core.p.money_refusals, 0);
        }
        assert!(core.money_ok(&game, q));
    }

    /// After the last chance to buy, a hand is valued for an event we own.
    #[test]
    fn final_trades_target_an_event_we_own() {
        let p = Params::default();
        let config = Arc::new(GameConfig::embedded());
        let mut game = Game::new(config, 4, 3).unwrap();
        // Players who never buy a program only own their starting ones.
        while !(last_round(&game) && matches!(game.phase(), Phase::Trading { .. })) {
            let legal = game.legal_actions();
            let pass = [Action::EndInvesting, Action::PassAuctions, Action::PassBid, Action::EndTrading];
            let action = pass.iter().find(|a| legal.contains(a)).unwrap_or(&legal[0]).clone();
            game.apply(action).unwrap();
        }
        for q in game.players() {
            let target = Ctx::new(&p, &game, q.id).target(&game, &q.assets).unwrap();
            assert!(q.programs.iter().any(|r| r.id == target));
        }
    }
}
