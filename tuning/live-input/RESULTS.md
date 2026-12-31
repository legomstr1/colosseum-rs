# Live-input bot: sweep results (2026-11-21)

Every other bot named here, and
live-input's Monte Carlo search with its raw outputs, were removed on
2026-12-29. They are in git history (last on commit 361cd63).

Five-hour training window. Every number below is the share of games won by
one live-input seat (unless noted), on the same seeds for every variant in a
run. With n players, an average bot wins 1/n of games (25% at 4 players).

## Summary

| Opponents | house | live-input (tuned) | live-input + search |
|---|---|---|---|
| 3 house bots, 4p (fresh seeds) | 25% | **37%** | 69% |
| house/oracle/maestro/chameleon, 3–5p | 35% | **48–52%** | 26–31% |
| holdout: trader/planner/showman/auctioneer, 4p | 73% | **87%** | 77% |
| 3 old search bots, 4p | 8% | **27%** | – |

The `live-input` seat plays the tuned heuristic. Search stays available
(`SearchConfig.budget`) but is off. Its playouts assume every opponent plays
like the rollout bot. That is a huge edge against house bots (69%) and a
large handicap against anyone else, and people aren't house bots.

## What changed from the house strategy

1. **Tuned planning numbers** (coordinate descent, about 400k games against house):
   - `fill_per_round` 2.0 → 0.4. The biggest single win: house was far too optimistic about filling gaps in an event later, so it chased events it couldn't complete.
   - `side_weight` 0.4 → 1.0, `spare_weight` 0.3 → 0.5, `top_events` 6 → 8, `open_gain` 1.0 → 0.5, `offers_per_turn` 4 → 6, `min_offer_gain` 1.0 → 0.6.
   - Against house: 24% → 37%. The gain carried over to bot fields the tuner never saw (above).
2. **Money trading**, following the ruling that you sell tokens for coins when you need money rather than cash medals:
   - A hand's value includes its coins. A coin is worth 0.5 points when the plan is short of money from round 4 on (a medal is 3 points or 6 coins), 0.15 when short earlier, and about 0.08 when money is plentiful.
   - The bot offers and accepts token-for-coin deals, counters near-miss offers by asking for coins, and stops offering money to players who refuse twice without ever accepting.
   - Money offers have their own budget (2 per turn) so they don't crowd out swaps.
   - Effect: +1.2 win points against the mixed field, +1.35 on the holdout, neutral against house (which never takes money). Two money bots at one table each gain a little and raise both scores; in all-live-input games the table average rises from 82.0 to 82.4.
   - Mistakes on the way: valuing coins high whenever the plan was short (even in round 2) made the bot dump tokens for cash: −3 to −6 points against the mixed field. Letting refused money offers use up swap slots cost 2 points against house.
3. **Tried and rejected**:
   - Mid-game programs (plans like `TEPE`, `LEPE`, `TEEP`): all worse (15–20% vs 24%). Dropping the loge or ticket costs more than an extra program gains against bots.
   - Reserving money for the final round's auction: −0.5 points.
   - Weighing medals against spectators when moving nobles (instead of medals always first): worse at every weight tried.

## Search findings

- Against house bots, search over the tuned heuristic: 68.8% (n=320), vs 37.8% for the heuristic alone.
- Against house/oracle/maestro/chameleon at 4p: full search 25.8%, investing-only search 48.3%, heuristic alone 52.5% (n=120). At 3–5p: search 31% vs 48% (n=200).
- With a mixed opponent model in the playouts (house, oracle, maestro, chameleon) on the holdout field: 90.8% vs 87.5% for the heuristic alone (n=120). That's within noise, and it is several times slower.

**Next step if search is wanted:** build the opponent model from human game logs (how often people accept money deals, bid, swap), or adapt it during the game, before turning search back on.

## Files

- `descend.py`: coordinate-descent tuner (`descend.log` has every batch, `best.txt` the result).
- `batch1-3.txt`: raw sweep outputs.
- Harness: `cargo run --release -p impresario-bot-live-input --example sweep -- --games 2000 --field "core" --variants "core;core{plan=TEPE}"` (options are listed at the top of `crates/bots/live-input/examples/sweep.rs`).

## Fixes from the first online games (2026-12-29)

Three additions, each from a mistake in games against people:
- `star_weight` 0.5: trades count star awards won or lost, for both sides.
- `medal_backed_gain` 3: in round 4 the bot may open a batch worth at least
  this much when medals can cover the final event's money.
- `fresh_program_weight` 2: producing a program for the first time counts
  double its bonus, so the bot doesn't repeat one event all game.

500 games per row, 4 players, same seeds. Opponents are the previous
live-input and tuned-2; standard error is about 1.8 points.

| Variant | Win % | Score |
|---|---|---|
| before | 15.6% | 80.0 |
| stars only | 20.6% | 81.2 |
| medal-backed markets only | 15.8% | 80.1 |
| fresh programs only | 16.4% | 80.4 |
| all three | 22.0% | 81.9 |

Nearly all of the gain comes from stars. The other two fix visible mistakes
and are within noise on their own.

Then, from game 3 (a bot with a complete event took three spare Lions for a
Ship in round 5):
- `final_spare_weight` 0.05: spares count for almost nothing in the final
  round's trading.
- A swap that is only "fair by scarcity" must also gain the bot something, and
  is refused in the final round.

| Variant | Win %, bot field (n=1200) | Win %, human-like field (n=1000) |
|---|---|---|
| before | 20.6% | 28.9% |
| after | 21.4% | 28.7% |

Both within noise (standard error 1.2 and 1.4): this fixes a visible mistake,
not strength.

Then five more trade fixes:
- `rival_weight` 0.5, `rival_free` 2: half of the partner's gain beyond 2
  points comes off the bot's own. It still takes 4 points for their 6.
- `partner_gain` 0 now holds for swaps too: no more "fair by scarcity" offers
  that cost the partner points.
- After the last chance to buy, hands are valued for an event the bot owns.
- `money_refusals` counts per round, and a counter-offer isn't a refusal.
- Counters may change tokens, and happen in the final round.

1000 games per row, same seeds; standard error about 1.3 (bot field) and 1.5.

| Variant | Win %, bot field | Win %, human-like field | Offers to others per game, human-like field |
|---|---|---|---|
| before | 18.7% | 28.7% | 13.7 |
| all five | 28.0% | 41.0% | 9.8 |
| `rival_weight=0.3` | 27.5% | 37.2% | 9.6 |
| `rival_weight=0` | 23.6% | 32.2% | 9.3 |
| `counter_offers=false` | 22.0% | 34.4% | 10.1 |

The live-input seats in this bot field were already partly fixed (the harness
used the working copy), so use the table below for before and after.

The human-like players accept at rates set by hand, so trust the direction
more than the size.

Last, `max_overpay` 3 and `joker_worth` 3: no offer asks for a deal that looks
clearly bad at face value, such as a token and 15 coins for one token. A token
counts as its share of an unopposed market (8 coins / 3), a Joker as three.
A swap can now ask for at most 2 coins on top.

1000 games per row, same seeds, with the bot field frozen at the version from
before all of these fixes (plus tuned-2).

| Variant | Win %, bot field | Win %, human-like field |
|---|---|---|
| before all fixes | 17.2% | 25.0% |
| everything but `max_overpay` | 30.3% | 41.0% |
| `max_overpay=6` | 27.3% | 42.1% |
| everything (`max_overpay=3`) | 25.2% | 42.5% |

The limit costs about 5 points against bots, which accept lopsided deals, and
nothing measurable at human-like tables.

Then the overpay check got prices per token type, since a flat price treated a
Musician like a Cage (`joker_worth` is gone). `coin_worth` prices a token at
6 coins (a medal) times its scarcity, times up to `need_worth` 2.5 when it
fills a gap in the player's event, more so later in the game. Stars won count
too. An offer may ask for at most 3 coins above the difference.

Coins that may be asked on top of a one-for-one swap, over 150 bot games
(10th percentile, median, 90th; negative means the bot must add coins; stars
left out):

| Partner gives, for | Doesn't fill a gap | Fills a gap |
|---|---|---|
| Musician, for a Cage | -9, -3, 0 | 0, 1, 2 |
| Cage, for a Musician | 2, 5, 7 | 8, 10, 14 |
| Musician, for a Gladiator | -3, 3, 7 | 7, 9, 16 |
| Priest, for a Scenery | 0, 4, 8 | 6, 10, 17 |

| Variant (1000 games, same seeds) | Win %, frozen bot field | Win %, human-like field |
|---|---|---|
| flat prices | 25.2% | 42.5% |
| prices by type | 26.0% | 39.9% |
| no overpay check | 30.3% | 41.0% |

The two price schemes are within noise of each other.

Then `coin_worth` stopped looking only at the partner's likely final event: until
the final round, a token also fills a gap when a program the partner owns and can
produce needs it. In game 5SBMQT a bot asked for a Horse and 9 coins for a
Gladiator from a player whose Race of Janus was complete with two Horses.

900 games per row, same seeds; standard error about 1.5. The rough people take
40% of the offers the bot would take, make half its offers and never counter
(a new stand-in, so don't compare with the human-like field above).

| Variant | Win %, core/tuned-2/house field | Win %, rough people and core field |
|---|---|---|
| final event only | 29.2% | 35.9% |
| owned programs too | 27.2% | 32.8% |
| bidding on batches worth 5+ instead of 8+ (`big_batch_gain=5`) | 26.4% | 33.3% |
| the same, 4 coins over the minimum (`big_batch_premium=4`) | 24.7% | 30.4% |

Bidding more in auctions doesn't help. These samples are too small for the price
change; the larger run below puts its cost near half a point.

Two mistakes from game AEJPNM, both with tests on the real positions:
- Tokens discarded and requested at the closing now count stars (`star_weight`).
  The bot had thrown away a Gladiator, and the Gladiator star, to keep a spare Horse.
- In the final round the bot opens a batch that adds at least `final_net_gain` 1
  point to its event after the medals it costs. It had passed on a 5-point Ship
  that cost one 3-point medal.

6000 games per row in five batches of seeds, against rough people (2 in 5),
the bot from before these changes, tuned-2 and house; standard error about 0.6.

| Variant | Win % | Score |
|---|---|---|
| before | 30.3% | 83.0 |
| price change only | 29.8% | 82.7 |
| two fixes only | 32.4% | 83.6 |
| all three | 31.9% | 83.3 |

All three together beat "before" in each of the five batches.

## Token values and repeated offers (two local games, 2026-12-29)

In one game a bot asked a person for their only Priest ten times; in the other,
one asked for a Joker and 4 coins for a Comedian, and 15 of the bots' 20 offers
to each other were refused. Four changes, with tests on both games:
- `open_event_spread` 4: a hand counts for every event still open to its owner,
  not only the likeliest. The Priest had been valued as a spare, though most of
  the events within reach needed one.
- `joker_worth` 1.25: a Joker costs more than the best token it can stand in for.
- `acceptable_offers`: only offers the bot would accept in the partner's place.
- `asks_per_token` 1: after a no, no more asks for the same tokens that turn.

Rough people here also keep refusing a token once they have refused it to someone
that turn, and half of them value hands for every open event.

6000 games per row, against rough people (2 in 5), the bot from before, tuned-2
and house; the margin is the standard error of the difference across batches.

| Variant | Win % | Against before |
|---|---|---|
| before | 31.8% | |
| open events | 33.9% | +2.1 ± 0.5 |
| Joker price | 32.1% | +0.3 ± 0.1 |
| both | 33.9% | +2.1 ± 0.6 |
| both, two asks per token | 33.5% | +1.7 ± 0.3 |
| both, one ask per token | 33.7% | +1.9 ± 0.3 |

1000 games per row; standard error about 1.5. The first field is the one above,
the second is half rough people and half bots with all four changes. The last
column is offers to rough people per game in the second field.

| Variant | Win %, mixed field | Win %, people and new bots | Offers |
|---|---|---|---|
| before | 31.9% | 27.2% | 12.0 |
| open events and Joker price | 33.4% | 31.9% | 12.5 |
| the same, one ask per token | 32.9% | 32.6% | 7.4 |
| the same, acceptable offers only | 32.5% | 32.1% | 7.5 |
| all four | 32.1% | 32.3% | 4.8 |

Rough people accept 1.5 of the 4.8 offers, against 0.8 of the 12 before.
Asking every offer to gain the partner at least 1 point (`partner_gain=1`)
instead cost 3.4 points of wins in 6000 games.

## SpecialEvent tokens and final-round stars (online game CDAQV0, 2026-12-29)

Three final-round mistakes, each with a test on the real position:
- One bot passed with 8 coins and a complete event while a SpecialEvent was for
  sale. It had counted the token as a spare, not as the medal (3 points) it can
  be exchanged for. With no medals left in the supply, it now also spends one on
  a noble so that it can make the exchange.
- Another didn't cash two medals (6 points) for a Horse it needed (5) and that
  SpecialEvent (3), for the same reason.
- It refused a Horse for a spare Scenery that won it the Horse star, because star
  points counted half. They now count in full in the final round
  (`final_star_weight` 1).

1000 games per row, 4 or 5 players, same seeds within a column; standard error
about 1.4. The mixed field is rough people (2 in 5), the bot from before, tuned-2
and house. The other is half rough people and half new bots.

| Variant | Win %, mixed field | Score | Win %, people and new bots | Score |
|---|---|---|---|---|
| before | 27.8% | 79.95 | 26.9% | 80.37 |
| SpecialEvent as a medal | 29.0% | 80.31 | | |
| final-round stars in full | 28.4% | 80.04 | | |
| both | 29.4% | 80.43 | 27.7% | 80.47 |

## Tokens in the choice of show (11 games against people, 2026-12-29)

Where Connor played differently from the bot, his clearest gain was putting on a
smaller show before the final round because of the tokens it left him. The bot
had compared spectators only (plus `fresh_program_weight`). It now adds the best
discard among the tokens the show uses (`show_token_weight`), and the podium and
the token that last place takes from the leader (`show_place_weight`), both in
spectators per point of hand value. Of the 11 shows where he and the bot
differed, it now picks his in 6. Over all 44 early shows it agrees on 35, up from 33.

1000 games per row, 4 or 5 players, same seeds within a column; standard error
about 1.4. Half the field is rough people (they refuse 60% of the trades the bot
would take), half the bot from before. The weights are token, place.

| Weights | Win %, first seeds | Win %, second seeds |
|---|---|---|
| 0, 0 (before) | 27.6% | 29.4% |
| 1, 0 | 27.8% | |
| 2, 0 | 28.6% | |
| 4, 0 | 30.9% | |
| 0, 2 | 28.6% | |
| 2, 2 | 30.3% | 31.8% |
| 3, 3 | | 31.5% |
| 4, 2 | | 30.5% |
| 4, 4 | 30.7% | 31.5% |
| 6, 2 | | 29.9% |
| 6, 4 | | 31.4% |
| 8, 4 | | 30.5% |

2, 2 against 0, 0 on seeds not used to choose it:

| Field | Before | After |
|---|---|---|
| rough people and the bot from before | 26.4% | 30.2% |
| rough people and new bots | 25.5% | 26.9% |
| new bots | 19.2% | 21.1% |

## Final event and spare tokens for coins (online game NDTEV7, 2026-12-29)

- **Final event:** the bot chose by its hand alone. It bought The Galleys of
  Apollo (38), though an open shop had both tokens it lacked for Legendary Lion
  Hunters (42). It now scores each event after the open shop that helps it most,
  less the medals that the event and the shop cost (`final_event_worth`). Each
  rival who picks first may take that shop (`final_shop_keep`).
- **Lions:** it refused 8 coins for one of two spare Lions, then cashed two
  medals in the final round. It thought it had 6 coins to spare because it
  forgot the final round's shop. `coin_reserve` now holds back 4 coins when it
  prices trades in round 4, and a money deal has to gain 1.5 points instead of 2
  (`accept_money_gain`).

The final event changes in about 8% of games. Where it did, 16 reshuffled
finishes each: +2.3 points (se 0.5) over 127 purchases. `final_shop_keep` 0.65 to
0.95 and `final_shop_fill` 0 to 0.4 came out about the same.

Money deals, against the bot with only the final event fixed, half the field
rough people, 4 or 5 players, 1000 games per block, paired by seed:

| Version | Win % | Score |
|---|---|---|
| `accept_money_gain` 1.5 (three blocks) | +1.8 (se 0.8) | +0.47 (se 0.15) |
| the same, `coin_reserve` 4 (two blocks) | +1.7 (se 1.0) | +0.36 (se 0.18) |
| the same, `coin_reserve` 8 (three blocks) | +1.3 (se 0.8) | +0.20 (se 0.15) |
| `accept_money_gain` 1.0, `coin_reserve` 4 (two blocks) | -0.2 (se 1.0) | -0.11 (se 0.20) |
| `coin_reserve` 4 alone (three blocks) | +0.2 (se 0.5) | -0.10 (se 0.07) |
| `reserve_final_auction` (the whole shop, in every plan) | -2.1 (se 1.2) | -0.39 (se 0.17) |

Always selling at the price it had just asked for was tried and dropped: -0.3
points (se 0.4) where it applied.

Both changes against neither, on seeds not used to choose them, 2000 games each:

| Field | Win %, before | Win %, after | Score |
|---|---|---|---|
| rough people and old bots | 27.1% | 28.3% | +0.32 (se 0.19) |
| rough people and new bots | 23.6% | 25.5% | +0.74 (se 0.23) |
| new bots | 19.5% | 20.7% | +0.98 (se 0.23) |
| rough people, old and new bots, with the resting place fix (#25) in both | 23.5% | 23.9% | +0.55 (se 0.23) |

## Final-round trades that can't cost the win (local game, 2026-12-30)

A person offered the leader a Decoration for a Comedian: +1 for the leader, +10
for the person, who was still far behind. The leader refused, because half of the
rival's gain counted against it, and 0.95 was under `accept_gain`. In the final
round the rival's gain now counts only through the bot's chance of winning
(`final_win_weight` 60, `final_win_spread` 3), and 0.5 is enough to accept
(`final_accept_gain`). Answers to final-round offers leave spares out, or three
useless Lions add up to a point.

`final_win_weight` 30 to 120 and `final_win_spread` 0 to 6 came out the same over
1500 games. New against old, 10,000 games each with 3 to 5 players, paired, on
seeds not used to choose them. "Pushy" bots make any final-round offer that gains
them something and costs the other player nothing.

| Field | Win %, before | Win %, after | Change | Score | Games that differ |
|---|---|---|---|---|---|
| old and new bots | 25.75% | 25.92% | +0.17 (se 0.05) | +0.03 (se 0.01) | 357 |
| pushy bots | 25.72% | 25.93% | +0.21 (se 0.06) | +0.04 (se 0.01) | 373 |

## Bids, and noble moves that look ahead (local game, 2026-12-30)

`analyze --bots` tried every alternative to the bots' moves in a game a person
won. What the costliest ones turned out to be:

- **Bids:** the bot opened a batch and let a rival have it for 9, because it only
  raised for a batch worth 8 points, whatever else was open and whoever wanted it.
  It now pays 1 coin over the minimum per point by which the batch beats the best
  other open one, plus half of what the high bidder would gain over their next
  best (`bid_per_point` 1, `outbid_deny` 0.5, `bid_most` 8). In the final round it
  bids by that edge too, not by the batch's whole value (`final_edge`). Batches
  also count the stars they win, as trades do (`auction_star_weight` 1).
- **Noble moves:** the bot took 5 spectators in round 1 and with them the lead, so
  last place took a token from it. Moves are now judged by the show they lead to,
  valued as when choosing a show (`dice_after_show`). Medals still come first.
- **Trades:** its worst trade (a Scenery for a Comedian) was not misjudged. The
  model gave the partner +0.3 and playouts agree. The 7 points went to a third
  player, who otherwise buys that Comedian for 15 coins and is short of money in
  the final round. Pricing that takes lookahead, so the bot still makes the trade.

One new bot against old ones, paired by seed, on seeds not used for tuning:

| Players | Games | Win %, before | Win %, after | Change | Score |
|---|---|---|---|---|---|
| 4 | 12,000 | 25.2% | 28.2% | +3.01 (se 0.43) | +0.88 (se 0.09) |
| 4, other seeds | 12,000 | | | +2.74 (se 0.43) | +0.97 (se 0.09) |
| 3 | 8,000 | 34.3% | 37.1% | +2.79 (se 0.54) | +0.72 (se 0.09) |
| 5 | 8,000 | 19.9% | 23.9% | +3.98 (se 0.56) | +1.09 (se 0.13) |
| 4, against new bots | 8,000 | 22.2% | 25.6% | +3.43 (se 0.53) | +1.00 (se 0.12) |
| 4, half the field trades little and never for money | 8,000 | 28.0% | 30.1% | +2.04 (se 0.54) | +0.73 (se 0.11) |

Checked again on fresh seeds, the finished bot against the published one (commit
4357bc0), compiled side by side:

| Players | Games | Win %, before | Win %, after | Change | Score |
|---|---|---|---|---|---|
| 4 | 10,000 | 24.9% | 27.8% | +2.88 (se 0.47) | +0.74 (se 0.10) |
| 3 | 4,000 | 33.1% | 36.8% | +3.62 (se 0.76) | +1.02 (se 0.13) |
| 5 | 4,000 | 20.3% | 24.7% | +4.38 (se 0.81) | +1.53 (se 0.19) |

What each part adds, from taking it out of the final version (12,000 games, the
"other seeds" above):

| Without | Win % | Score |
|---|---|---|
| `final_edge` | -1.21 (se 0.16) | -0.43 (se 0.02) |
| `dice_after_show` | -0.57 (se 0.21) | -0.08 (se 0.04) |
| `auction_star_weight` | -0.52 (se 0.33) | -0.09 (se 0.07) |
| `outbid_deny` | -0.21 (se 0.30) | -0.06 (se 0.06) |

The last two are small: each came out ahead in every run with the rest in place,
but within two standard errors.

Tried and rejected, 4000 to 8000 games each:

| Variant | Win % |
|---|---|
| `rival_weight` 0.75 instead of 0.5 | -0.70 (se 0.57) |
| `rival_free` 0 instead of 2 | -5.30 (se 0.74) |
| `rival_weight` 1, `rival_free` 1 | -4.72 (se 0.76) |
| weighing a rival's gain by how close they are to winning (alone) | +0.02 (se 0.31), +0.52 (se 0.38) |
| the same, with the new bids (two runs) | +0.8, -0.6 |
| opening the batch a rival needs most, to deny it (alone) | +0.65 (se 0.42) |
| the same, with the new bids (three runs) | -0.1, +0.4, +0.04 |
| denying the high bidder in the final round too | about 0 |
| counting only half of the best other batch before the final round | -2.8 |
| counting 1.3 times the best other batch | -0.8 |

`bid_per_point` 2 with `bid_most` 12 came out the same as 1 and 8.

The bot still opens the batches the report faulted (moves 9, 60, 64, 164, 169): its
own gain and a rival's need don't explain why the others were better.

## Playing the choices out (two online games, 2026-12-30)

The analyzer found the bots' worst moves by playing the alternatives out, so the
bot now does the same (`lookahead.rs`). From round 3 (`lookahead_from`), before
bidding or passing, opening a market, answering or making an offer, or buying the
final event, it finishes 16 games per choice (`lookahead_games`) with new luck and
the plain bot in every seat. It changes its mind only for a choice that does better
by 1.5 standard errors (`lookahead_margin`). It is off in `Params::default()`, which
the sweeps and the replay's win chances use; `LiveInputAgent::looking_ahead` turns it
on for seats in the browser.

Against the plain bot in the same seat, 1200 games per field, seeds not used before,
3 to 5 players:

| Field | Plain | Looking ahead | Gain |
|---|---|---|---|
| `core` | 26.3% | 31.2% | +4.83 (se 1.10) |
| `person`, `person`, `core` | 33.3% | 40.8% | +7.42 (se 1.19) |

`person` (`examples/people/mod.rs`) stands in for people: the bot with its own
tastes, pickier about trades, that sometimes bids or passes on a whim. It accepts,
offers and bids about as often as people did in 16 archived games
(`examples/archive.rs --rates`), but opens the bot's own choice of market far more
often than they did, so its field is indirect evidence. The old search bot (above)
lost to opponents unlike its playouts; this field is the check against that.

A decision takes about 57 ms in WebAssembly (90% under 109 ms, at most 301 ms).

Tried and rejected: spreading the guess at a rival's final event over all the events
it could still go for foresaw people's events better, but won no more games in 6000
against either field (-0.32 to +0.17, se about 0.5).

Known gaps: the games played out have no trading, to save time, so the bot still
makes two round 4 auction mistakes that only show when trading is played out.

## Extra season tickets and buying order (2026-12-30)

In an online game a bot with 13 coins played its SpecialEvent token for a second
season ticket, then had to cash its only medal to open a market the same round. Its
spare coins included the round's show, which pays only after the markets. An extra
ticket must now leave `ticket_keep` coins. 4000 games per field, the plain bot:

| `ticket_keep` | `core` | `person`, `person`, `core` |
|---|---|---|
| **8** | +0.33 (se 0.13) | +0.45 (se 0.13) |
| 10 | +0.30 (se 0.15) | +0.25 (se 0.15) |
| 13 | +0.05 (se 0.18) | +0.10 (se 0.18) |
| 18 | -0.07 (se 0.20) | -0.05 (se 0.21) |

Other fixed buying orders are worse than `LTEE`, 4000 games per field: `TLEE` -2.57
and -3.50, `LETE` -1.30 and -3.72, `TELE` -7.20 and -9.18 (se 0.7 to 0.9).

## The last noble move (online game, 2026-12-30)

The last player of an online game moved the Emperor from just outside its arena to a
resting place for a medal (3 points) and lost by one. Leaving it there and spending a
medal after the dice would have brought it in for 7. The bot knew medal moves, but
only once the dice were used. In the final round it now counts them while choosing the
dice moves (`dice_medal_moves`): +0.72 (se 0.12) against `core` and +0.78 (se 0.14)
against `person`, `person`, `core`, 6000 games each.

## Looking ahead from round 1 (2026-12-30)

The bot now also plays its choices out in rounds 1 and 2, and before choosing the
loge, a season ticket or an expansion (kind `i`), so `LTEE` is only where it starts.
Against the version from round 3, 1000 games per field: +2.70 (se 1.64) against
`core` (score +1.84, se 0.35) and +4.30 (se 1.68) against `person`, `person`, `core`
(score +1.33, se 0.34). In 16 archived games, playing out each of the 361 moves where
it departs from the plain bot gives +2.42 win points a move (se 0.66).

Playing trades out too (`lookahead_offers` 2) gained 8.0 (se 3.2) against `core` but
lost 4.3 (se 3.0) against the stand-ins for people, 350 games each, and took up to
8.6 seconds between a player's turns. Rejected.

Letting it buy one of the two best affordable events before the final round (kind `m`)
made no difference, 1000 games per field: +0.20 (se 0.20) against `core`, +0.00 (se 0.25)
against `person`, `person`, `core`. Left off.

Looking ahead for which show to put on (kind `s`), 1000 games per field: +0.20 (se
0.88) against `core` and +1.40 (se 0.87) against `person`, `person`, `core`, with the
score up 0.36 and 0.39 (se 0.12 and 0.14).

## Looking ahead for noble moves (2026-12-30)

Costly noble moves turned up in most of the day's online games. The bot now plays out
its `lookahead_lines` (6) best ones too (kind `n`), along with the choice of show (`s`).
Together against the version without either, 600 games per field, a fixed number on new
seeds: +4.17 (se 2.08) against `core` and +8.67 (se 2.01) against `person`, `person`,
`core` (score +0.74, se 0.27, and +1.50, se 0.31). An earlier run with `--stop 3` gave
+13.00 after 100 games and +8.67 after 300; stopping early overstates a gain. In 16
archived games the 44 noble moves it changes are worth +6.02 win points each (se 2.20).

In WebAssembly a decision takes about 79 ms (90% under 240 ms, at most 482 ms).

## Finishing the arena in time (2026-12-30)

The biggest final events need the whole arena. A bot that couldn't afford its season
ticket in round 2 (1 to 2% of seats), or that bought an event early, still bought the
ticket first and never got its last expansion. `invest` now expands first once the
rounds left are just enough. Average scores in `core` games rise by 0.4 to 0.9.

## Rivals who trade as they have so far (2026-12-31)

Playouts had no trading at all, which misjudged many auctions and trades. Letting every
seat trade like a bot helps against `core` (+9.75, se 3.06, 400 games) but not against
`person`, `person`, `core` (-1.75, se 3.16; with trading in half the playouts +8.75, se
2.85, and -5.00, se 2.86). In 23 archived games people make an offer in 33% of their
trading turns (bots 72%) and take 101 of 347 offers the bot would take.

Now a rival trades in a playout only with the chance it has shown so far
(`lookahead_openness` 1: its turns with an offer and the offers it didn't refuse, plus
one imagined yes and no). With that and looking ahead for discards (kind `d`), 600 games
per field on new seeds: +3.83 (se 2.51) against `core` and +5.50 (se 2.46) against
`person`, `person`, `core`. In the archived games the 363 choices it changes are worth
+5.69 win points each (se 0.64), against 485 at +2.68 (se 0.54) without trading.
Discards alone: +0.00 (se 1.23) and +2.00 (se 1.11), 400 games. Weighing four offers
instead of one (`lookahead_swaps`) added next to nothing.

Playouts are 2.4 times faster with the same moves: hopeless offers are dropped before
they are priced, noble moves are tried on a copy without history and each landing place
is valued once, and moves taken from the legal list aren't checked again. In WebAssembly
a decision takes about 113 ms (90% under 328 ms, at most 648 ms).

## A network that says who is winning (2026-12-31)

Most mistakes left were luck: with 400 playouts the bot saw them, with 16 it often didn't.

- **More playouts while a choice is close** (`lookahead_most` 48): +10.29 (se 2.16) against
  `core`, +6.57 (se 2.06) against `person`, `person`, `core`, 700 games each. But the
  longest wait in WebAssembly rose to 6.9 s.
- **A small network** (`src/net.rs`, 128 inputs per player, 59 KB) judges the table at the
  start of a round, so playouts stop there. `examples/train.rs` trained it on 400,000
  positions from 100,000 games of bots, bots that don't trade and stand-ins, with 2% random
  moves. Held out, its chances are right to a point or two from 3% to 95%; its favourite wins
  48%, 54%, 61% and 75% at the start of rounds 2 to 5. A network twice as wide was no better.
- **Stopping one round on** (`lookahead_net` 1) is five times faster but too often wrong: in
  the archived games about 2,700 win points in all, against 3,650 with `lookahead_most` 48,
  and more playouts don't help. **Two rounds on** gets 3,930 in half the time.
- **Against 16 full playouts, 700 games per field, same deals:** `lookahead_net` 2 with up to
  96 playouts +18.14 (se 2.21) against `core` and +10.86 (se 2.29) with stand-ins; with up to
  48, +14.29 (se 2.26) and +9.57 (se 2.27). Against `lookahead_most` 48 without the network:
  +7.86 (se 2.13) and +4.29 (se 2.28). In WebAssembly the longest wait is 2.1 s.
- **Tried and rejected:** counting a win by its margin, a lower `lookahead_margin`, asking for a
  least gain, and weighing the network's word together with full playouts (slower, no better).
- The network was trained on the standard rules. With a house rule the bot plays its choices
  out to the end, 16 times, as before.
- Train it again when the rules, the features or the bot's play change much.
