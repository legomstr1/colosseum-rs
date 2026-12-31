//! Every tunable number of the live-input bot, so sweeps can change them
//! without touching code. `Params::default()` is the tuned champion.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    // ----------------------------------------------------------- planning
    /// How many of the best for-sale events count as "the top events".
    pub top_events: usize,
    /// Round from which the final event counts fully in hand values.
    pub commit_round: u32,
    /// Weight of the final event in a hand's value before `commit_round`.
    pub uncommitted_weight: f64,
    /// Weight of the best program producible before the final round.
    pub side_weight: f64,
    /// Weight of each spare token (times its scarcity).
    pub spare_weight: f64,
    /// The same during the final round's trading, when spares score nothing.
    pub final_spare_weight: f64,
    /// Useful tokens a round we expect to gain from auctions and trades.
    pub fill_per_round: f64,
    /// Chance a top event survives when a rival who buys first wants it.
    pub rival_take: f64,

    // ---------------------------------------------------------- investing
    /// One letter per round's investment before the final round:
    /// L = Emperor's loge, T = season ticket, E = expansion, P = a program
    /// that beats what we can produce (skipped when none does).
    pub plan: String,
    /// Coins an extra season ticket must leave for this round's market: the
    /// show that would pay for it comes only after the market.
    pub ticket_keep: u32,
    /// Buy a program out of plan order when it beats our best producible
    /// event by at least this many points (0 = never).
    pub mid_buy_gain: f64,
    /// Last round in which mid-game programs are bought.
    pub mid_buy_last_round: u32,
    /// How far below zero spare money may go after a mid-game buy.
    pub mid_buy_slack: f64,
    /// Count the final round's opening bid when working out spare money.
    pub reserve_final_auction: bool,

    // ---------------------------------------------------------- acquiring
    pub open_gain: f64,
    pub final_open_gain: f64,
    /// Final round: also open a batch that adds at least this many points to
    /// our event (stars included, spares not) after the medals it costs.
    pub final_net_gain: f64,
    /// Final event: chance that a shop we want is still open after each rival
    /// who picks before us (0 = ignore the open shops when buying the event).
    pub final_shop_keep: f64,
    /// Gaps we expect to fill in the final round besides that shop.
    pub final_shop_fill: f64,
    /// Without `bid_per_point`: most coins over the minimum per Joker.
    pub joker_premium: u32,
    /// Final round: bid up to minimum + this times the batch's value.
    pub final_bid_mult: f64,
    /// Without `bid_per_point`: before the final round, bid up batches worth at
    /// least this much.
    pub big_batch_gain: f64,
    pub big_batch_premium: u32,
    /// In the round before the final one, open a batch worth at least this
    /// much even when it eats into the final event's money, if cashing
    /// medals covers the shortfall (0 = never).
    pub medal_backed_gain: f64,
    /// How much of a star award's worth in trades a batch that wins it counts
    /// for (0 = batches don't count stars).
    pub auction_star_weight: f64,
    /// Before the final round, bid this many coins over the minimum per point
    /// that a batch beats the best other one by, since winning it uses up our
    /// turn to open (0 = go by `joker_premium` and `big_batch_gain` instead).
    pub bid_per_point: f64,
    /// Add this share of what the high bidder would gain by the batch over
    /// their next best.
    pub outbid_deny: f64,
    /// Most coins over the minimum that `bid_per_point` may lead to.
    pub bid_most: u32,
    /// Final round: bid by how much a batch beats the best other one too, not
    /// by its whole value.
    pub final_edge: bool,

    // ------------------------------------------------------------ trading
    pub offers_per_turn: usize,
    /// Least gain (hand value, coins included) an offer must bring us.
    pub min_offer_gain: f64,
    /// Least gain an offer or counter-offer must bring the partner.
    pub partner_gain: f64,
    /// Most coins an offer may ask the partner to overpay, going by what each
    /// token is worth to them (see `coin_worth`).
    pub max_overpay: f64,
    /// By the final round, a token that fills a gap in a player's event is
    /// worth this many times its usual price.
    pub need_worth: f64,
    /// Share of the partner's gain above `rival_free` that is taken off ours:
    /// helping a rival is a cost.
    pub rival_weight: f64,
    pub rival_free: f64,
    /// Final round: instead of `rival_weight`, a trade costs or earns this many
    /// points times the change in our chance of winning, so a rival who can't
    /// catch us may gain freely (0 = use `rival_weight` there too).
    pub final_win_weight: f64,
    /// How unsure final scores are beyond the dice, in points.
    pub final_win_spread: f64,
    /// While a player's final event isn't settled, their hand counts for every
    /// event they could still go for: one this many expected points behind the
    /// best weighs about a third as much (0 = only the best counts).
    pub open_event_spread: f64,
    /// A Joker is worth at least this many times the best missing token it
    /// could stand in for (see `coin_worth`).
    pub joker_worth: f64,
    /// After this many refusals, don't ask that player for the same tokens
    /// again this trading turn.
    pub asks_per_token: usize,
    /// Only make offers we would accept in the partner's place.
    pub acceptable_offers: bool,
    /// How much of a star award's points a trade that wins or loses it
    /// counts for, on both sides (it can still change hands later). Tokens
    /// discarded and requested at the closing count stars the same way.
    pub star_weight: f64,
    /// The same in the final round, when stars are nearly sure points.
    pub final_star_weight: f64,
    /// Accept offers worth at least this much to us.
    pub accept_gain: f64,
    /// Before the final round, accept any even swap of tokens that gains.
    pub fair_swaps: bool,
    /// `accept_gain` in the final round, where a point is a point.
    pub final_accept_gain: f64,
    /// Trade money as well as tokens.
    pub money_trades: bool,
    /// Coin amounts tried in money offers.
    pub price_ladder: Vec<u32>,
    /// Stop offering money deals to a player for the rest of the round after
    /// this many refusals, unless they have ever accepted one.
    pub money_refusals: u32,
    /// Money offers per trading turn, on top of `offers_per_turn` swaps.
    pub money_offers_per_turn: usize,
    /// Answer an offer we won't take with a better one, in coins or tokens.
    pub counter_offers: bool,
    /// Value of a coin (in final-event points) when we are short of money
    /// for the plan: a medal is 3 points or 6 coins.
    pub coin_short: f64,
    /// `coin_short` applies from this round on (money is needed soon);
    /// before it, a short plan values coins at `coin_early_short`.
    pub short_from_round: u32,
    pub coin_early_short: f64,
    /// From `short_from_round` until the final round, keep this many coins for
    /// the final round's shop when working out what a coin is worth.
    pub coin_reserve: f64,
    /// Accept offers involving money only when worth at least this much.
    pub accept_money_gain: f64,
    /// Value of a coin when money is plentiful.
    pub coin_rich: f64,
    /// Spare money over which a coin is worth `coin_rich`; between 0 and
    /// this, the value slides from `coin_short`.
    pub coin_margin: f64,
    /// Value of a coin in the final round after investing (bids only).
    pub coin_final: f64,

    // ---------------------------------------------------------- lookahead
    /// Finished games played out per choice when looking ahead (0 = never;
    /// `LiveInputAgent::looking_ahead` turns it on).
    pub lookahead_games: usize,
    /// Go on up to this many games while a better choice is not yet clear.
    pub lookahead_most: usize,
    /// First round to look ahead in.
    pub lookahead_from: u32,
    /// Decisions to look ahead for: b = bid or pass, o = which market to open,
    /// a = answers to offers, p = whether to make an offer, e = final event,
    /// i = loge, season ticket or expansion, m = also an event before the
    /// final round, s = which show to put on, n = noble moves,
    /// d = the closing discard.
    pub lookahead_kinds: String,
    /// Events to consider buying before the final round.
    pub lookahead_events: usize,
    /// Noble moves to consider.
    pub lookahead_lines: usize,
    /// Another choice must do better by this many standard errors.
    pub lookahead_margin: f64,
    /// Offers to consider making.
    pub lookahead_swaps: usize,
    /// Swaps and money offers per trading turn in those games, to save time.
    pub lookahead_offers: usize,
    /// How many of every four of those games have that trading; the rest none.
    pub lookahead_trading: usize,
    /// In those games a rival trades only as often as it has so far: this many
    /// imagined trades and as many refusals are added to what it really did
    /// (0 = everyone always trades).
    pub lookahead_openness: f64,
    /// Whether to make and take offers at all.
    pub trades: bool,
    /// What a point of lead counts for, against 1 for a win.
    pub lookahead_lead: f64,
    /// Count a win by its margin: this many points ahead is a sure one, about
    /// (0 = any lead is a win). Less depends on luck that way.
    pub lookahead_smooth: f64,

    // ---------------------------------------------------------- producing
    /// Dice: weight of a medal against one spectator now (100 = medals
    /// always first).
    pub dice_medal_weight: f64,
    /// Dice: what a noble likely to stand in the arena of a rival who still
    /// has to produce costs, per spectator it brings them. Small enough only
    /// to settle ties.
    pub dice_rival_weight: f64,
    /// Dice: judge the show a noble move leads to with its closing and first
    /// production bonus, as when choosing a show, not by spectators alone.
    pub dice_after_show: bool,
    /// In the final round, move nobles with an eye to the medal that can move
    /// one again after the dice.
    pub dice_medal_moves: bool,
    /// Before the final round, producing a program for the first time is
    /// worth its lasting bonus times this many spectators now.
    pub fresh_program_weight: f64,
    /// Before the final round, a show also counts what its closing discard
    /// does to our hand: spectators per point of hand value.
    pub show_token_weight: f64,
    /// The same for the podium it may win and the token that last place takes
    /// from the leader.
    pub show_place_weight: f64,
    /// Choose the closing discard by the hand left after last place has taken
    /// a token too, when we are the one giving or taking it.
    pub closing_lookahead: bool,
    /// How unsure we are which token last place takes, in points of hand value.
    pub closing_spread: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            top_events: 8,
            commit_round: 2,
            uncommitted_weight: 0.5,
            side_weight: 1.0,
            spare_weight: 0.5,
            final_spare_weight: 0.05,
            fill_per_round: 0.4,
            rival_take: 0.4,
            plan: "LTEE".into(),
            ticket_keep: 8,
            mid_buy_gain: 0.0,
            mid_buy_last_round: 3,
            mid_buy_slack: 0.0,
            reserve_final_auction: false,
            open_gain: 0.5,
            final_open_gain: 3.0,
            final_net_gain: 1.0,
            final_shop_keep: 0.8,
            final_shop_fill: 0.2,
            joker_premium: 8,
            final_bid_mult: 3.0,
            big_batch_gain: 8.0,
            big_batch_premium: 2,
            medal_backed_gain: 3.0,
            auction_star_weight: 1.0,
            bid_per_point: 1.0,
            outbid_deny: 0.5,
            bid_most: 8,
            final_edge: true,
            offers_per_turn: 6,
            min_offer_gain: 0.6,
            partner_gain: 0.0,
            max_overpay: 3.0,
            need_worth: 2.5,
            rival_weight: 0.5,
            rival_free: 2.0,
            final_win_weight: 60.0,
            final_win_spread: 3.0,
            open_event_spread: 4.0,
            joker_worth: 1.25,
            asks_per_token: 1,
            acceptable_offers: true,
            star_weight: 0.5,
            final_star_weight: 1.0,
            accept_gain: 1.0,
            fair_swaps: true,
            final_accept_gain: 0.5,
            money_trades: true,
            price_ladder: vec![2, 4, 6, 9, 12, 15],
            money_refusals: 2,
            money_offers_per_turn: 2,
            counter_offers: true,
            coin_short: 0.5,
            short_from_round: 4,
            coin_early_short: 0.15,
            coin_reserve: 4.0,
            accept_money_gain: 1.5,
            coin_rich: 0.08,
            coin_margin: 12.0,
            coin_final: 0.03,
            lookahead_games: 0,
            lookahead_most: 0,
            lookahead_from: 1,
            lookahead_kinds: "boapeisnd".into(),
            lookahead_events: 2,
            lookahead_lines: 6,
            lookahead_margin: 1.5,
            lookahead_swaps: 1,
            lookahead_offers: 1,
            lookahead_trading: 4,
            lookahead_openness: 1.0,
            trades: true,
            lookahead_lead: 0.03,
            lookahead_smooth: 0.0,
            dice_medal_weight: 100.0,
            dice_rival_weight: 0.005,
            dice_after_show: true,
            dice_medal_moves: true,
            fresh_program_weight: 2.0,
            show_token_weight: 2.0,
            show_place_weight: 2.0,
            closing_lookahead: true,
            closing_spread: 1.0,
        }
    }
}

impl Params {
    /// Applies `key=value` overrides (numbers, bools, `plan=LTEE`,
    /// `price_ladder=2/4/6`). Unknown keys are an error.
    pub fn with_overrides(&self, spec: &str) -> Result<Params, String> {
        let mut v = serde_json::to_value(self).map_err(|e| e.to_string())?;
        for kv in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, val) = kv.split_once('=').ok_or_else(|| format!("bad override '{kv}'"))?;
            let obj = v.as_object_mut().unwrap();
            let old = obj.get(k).ok_or_else(|| format!("unknown param '{k}'"))?;
            let new = match old {
                serde_json::Value::Bool(_) => serde_json::Value::Bool(val.parse().map_err(|_| format!("bad bool {kv}"))?),
                serde_json::Value::String(_) => serde_json::Value::String(val.into()),
                serde_json::Value::Array(_) => serde_json::Value::Array(
                    val.split('/').map(|x| x.parse::<u64>().map(Into::into).map_err(|_| format!("bad list {kv}"))).collect::<Result<_, _>>()?,
                ),
                _ => serde_json::from_str(val).map_err(|_| format!("bad number {kv}"))?,
            };
            obj.insert(k.into(), new);
        }
        serde_json::from_value(v).map_err(|e| e.to_string())
    }
}
