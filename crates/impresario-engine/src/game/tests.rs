//! Scenario tests that set up exact game situations. They live inside the
//! crate because only the engine itself can write `Game`'s private fields.

use super::*;
use crate::config::DieFace;

fn new_game(players: usize, seed: u64) -> Game {
    Game::new(Arc::new(GameConfig::embedded()), players, seed).unwrap()
}

/// Ends phases with the simplest action until `pred` holds.
fn advance_until(game: &mut Game, pred: impl Fn(&Game) -> bool) {
    while !pred(game) {
        let action = match &game.phase {
            Phase::Investing { .. } => Action::EndInvesting,
            Phase::Acquiring(a) if a.auction.is_none() => Action::PassAuctions,
            Phase::Acquiring(_) => Action::PassBid,
            Phase::Trading { offer: None, .. } => Action::EndTrading,
            Phase::Trading { .. } => Action::RejectTrade,
            Phase::Producing(_) => game
                .legal_actions()
                .into_iter()
                .find(|a| matches!(a, Action::RollDice | Action::MoveNoble { .. } | Action::SkipEvent))
                .unwrap(),
            _ => game.legal_actions()[0].clone(),
        };
        game.apply(action).unwrap();
    }
}

#[test]
fn event_score_adds_up() {
    let mut game = new_game(3, 3);
    let me = PlayerId(0);
    let size = game.rules().board.size;
    let arena = game.player(me).arena;
    // Program 1 needs 2 Gladiators and a Decoration; base 7, [5, 3] if missing.
    {
        let p = &mut game.players[0];
        p.programs = vec![Program { id: 1, produced: false }];
        p.assets = [Asset::Gladiator, Asset::Gladiator, Asset::Decoration].into_iter().collect();
    }
    game.stars.values_mut().for_each(|h| *h = None);
    // Only the Emperor in the arena.
    for (i, noble) in game.nobles.iter_mut().enumerate() {
        noble.position = if i == 0 {
            arena.start
        } else {
            (arena.start + arena.len + 1) % size
        };
    }
    assert_eq!(game.nobles[0].kind, NobleKind::Emperor);

    let full = game.event_preview(me, 1, 0).unwrap();
    assert_eq!(full.breakdown.total(), 7 + 7);

    game.players[0].assets.remove(Asset::Decoration, 1);
    assert_eq!(game.event_preview(me, 1, 0).unwrap().breakdown.total(), 5 + 7);

    game.players[0].assets.add(Asset::Joker, 1);
    let joker = game.event_preview(me, 1, 0).unwrap();
    assert_eq!(joker.breakdown.total(), 7 + 7, "a Joker fills the gap");
    assert_eq!(joker.used.count(Asset::Joker), 1);

    game.players[0].season_tickets = 2;
    game.players[0].podiums = 1;
    game.players[0].medals = 2;
    game.players[0].programs.push(Program { id: 2, produced: true });
    let s = &game.rules().scoring;
    let expected = 7 + 7 + 2 * s.season_ticket_bonus + s.podium_bonus + 2 * s.medal_bonus + s.previous_program_bonus;
    assert_eq!(game.event_preview(me, 1, 2).unwrap().breakdown.total(), expected);

    game.players[0].assets = Assets::new();
    assert!(game.event_preview(me, 1, 0).is_none(), "too many assets missing");
}

#[test]
fn big_events_need_a_big_arena() {
    let mut game = new_game(3, 3);
    let needed = game.config().event(30).unwrap().requirement_counts();
    let p = &mut game.players[0];
    p.programs = vec![Program { id: 30, produced: false }];
    p.assets = needed;
    assert!(game.event_preview(PlayerId(0), 30, 0).is_none());
    game.players[0].arena.len = 4;
    assert!(game.event_preview(PlayerId(0), 30, 0).is_some());
}

#[test]
fn choice_die_face_offers_each_distance() {
    let mut game = new_game(3, 2);
    advance_until(&mut game, |g| matches!(&g.phase, Phase::Producing(pr) if pr.rolled));
    if let Phase::Producing(pr) = &mut game.phase {
        pr.dice = vec![DieFace::Choice(vec![1, 2, 3]), DieFace::Fixed(5)];
        pr.used = vec![false, false];
    }
    let legal = game.legal_actions();
    let distances = |want_die: usize| -> Vec<u8> {
        let mut d: Vec<u8> = legal
            .iter()
            .filter_map(|a| match a {
                Action::MoveNoble { noble: 0, die, distance } if *die == want_die => Some(*distance),
                _ => None,
            })
            .collect();
        d.sort();
        d
    };
    assert_eq!(distances(0), vec![1, 2, 3]);
    assert_eq!(distances(1), vec![5]);
    let mut combined: Vec<u8> = legal
        .iter()
        .filter_map(|a| match a {
            Action::MoveNobleCombined { noble: 0, distance } => Some(*distance),
            _ => None,
        })
        .collect();
    combined.sort();
    assert_eq!(combined, vec![6, 7, 8]);
    assert!(!game.is_legal(&Action::MoveNoble { noble: 0, die: 0, distance: 4 }));

    let from = game.nobles[0].position;
    game.apply(Action::MoveNoble { noble: 0, die: 0, distance: 2 }).unwrap();
    assert_eq!(game.nobles[0].position, (from + 2) % game.rules().board.size);
}

#[test]
fn any_program_for_sale_can_be_bought() {
    let mut game = new_game(3, 4);
    let p = game.current_player().unwrap();
    let last = *game.programs_for_sale.last().unwrap();
    game.players[p.0].coins = 100;
    assert!(game.is_legal(&Action::BuyProgram { program: last }));
    game.apply(Action::BuyProgram { program: last }).unwrap();
    assert!(game.player(p).owns_program(last));
    assert!(!game.programs_for_sale.contains(&last));
}

#[test]
fn jokers_never_earn_star_bonuses() {
    let mut game = new_game(3, 3);
    let me = PlayerId(0);
    // Program 1 needs 2 Gladiators and a Decoration.
    {
        let p = &mut game.players[0];
        p.programs = vec![Program { id: 1, produced: false }];
        p.assets = [Asset::Joker, Asset::Joker, Asset::Decoration].into_iter().collect();
    }
    game.stars.values_mut().for_each(|h| *h = None);
    game.stars.insert(Asset::Gladiator, Some(me));
    let preview = game.event_preview(me, 1, 0).unwrap();
    assert_eq!(preview.used.count(Asset::Joker), 2);
    assert_eq!(preview.breakdown.stars, 0, "Jokers standing in for Gladiators earn no star bonus");
}

#[test]
fn starting_programs_are_never_for_sale() {
    let mut game = new_game(3, 4);
    let p = game.current_player().unwrap();
    game.players[p.0].coins = 1000;
    let starting: Vec<u8> = game.rules().programs.starting_hand_pools.iter().flatten().copied().collect();
    for id in starting {
        assert!(!game.is_legal(&Action::BuyProgram { program: id }), "program {id} can't be bought");
    }
}

#[test]
fn tied_players_get_no_star_from_the_deal() {
    let mut game = new_game(3, 1);
    let threshold = game.rules().stars.threshold;
    for p in &mut game.players {
        p.assets = Assets::new();
    }
    game.stars.values_mut().for_each(|h| *h = None);
    let mut ev = Vec::new();
    for i in 0..2 {
        game.add_assets(PlayerId(i), vec![Asset::Gladiator; threshold as usize], &mut ev);
    }
    game.update_stars(&mut ev);
    assert_eq!(game.stars[&Asset::Gladiator], None);
}

/// Player 0 holds the Gladiator star; everyone then has `counts` Gladiators.
fn gladiator_star_after(counts: [u32; 3]) -> Option<PlayerId> {
    let mut game = new_game(3, 1);
    game.stars.values_mut().for_each(|h| *h = None);
    game.stars.insert(Asset::Gladiator, Some(PlayerId(0)));
    for (p, n) in game.players.iter_mut().zip(counts) {
        p.assets = Assets::new();
        p.assets.add(Asset::Gladiator, n);
    }
    game.update_stars(&mut Vec::new());
    game.stars[&Asset::Gladiator]
}

#[test]
fn a_star_holder_keeps_it_until_someone_has_more() {
    assert_eq!(gladiator_star_after([4, 4, 3]), Some(PlayerId(0)), "a tie with the holder leaves it");
    assert_eq!(gladiator_star_after([4, 5, 3]), Some(PlayerId(1)));
    assert_eq!(gladiator_star_after([3, 4, 4]), None, "nobody gets it when others tie above the holder");
    assert_eq!(gladiator_star_after([2, 3, 3]), None);
    assert_eq!(gladiator_star_after([2, 3, 2]), Some(PlayerId(1)));
}

#[test]
fn a_donation_that_ties_two_players_above_the_holder_takes_the_star_away() {
    let mut game = new_game(3, 1);
    game.stars.values_mut().for_each(|h| *h = None);
    game.stars.insert(Asset::Gladiator, Some(PlayerId(0)));
    for (p, n) in game.players.iter_mut().zip([4, 3, 4]) {
        p.assets = Assets::new();
        p.assets.add(Asset::Gladiator, n);
    }
    game.phase = Phase::Closing(super::closing::Closing {
        podium_winner: Some(PlayerId(0)),
        discard_queue: Vec::new(),
        donation: Some((PlayerId(1), PlayerId(0))),
    });
    let ev = game.apply(Action::RequestAsset { asset: Asset::Gladiator }).unwrap();
    assert!(ev.contains(&GameEvent::StarAwardChanged {
        asset: Asset::Gladiator,
        from: Some(PlayerId(0)),
        to: None,
    }));
}

#[test]
fn starting_stars_go_only_to_a_sole_leader() {
    for players in 3..=5 {
        for seed in 0..500 {
            let game = new_game(players, seed);
            for (&asset, &holder) in &game.stars {
                let counts: Vec<u32> = game.players.iter().map(|p| p.assets.count(asset)).collect();
                let max = *counts.iter().max().unwrap();
                let sole = counts.iter().filter(|&&c| c == max).count() == 1;
                let expected = (sole && max >= game.rules().stars.threshold)
                    .then(|| PlayerId(counts.iter().position(|&c| c == max).unwrap()));
                assert_eq!(holder, expected, "{players} players, seed {seed}, {asset:?}");
            }
        }
    }
}

/// A 3-player game at its first auctions, where the first player passes with
/// `pass` and the next one opens market 0. Also who passed.
fn opened_after(pass: Action) -> (Game, PlayerId) {
    let mut game = new_game(3, 5);
    advance_until(&mut game, |g| matches!(g.phase(), Phase::Acquiring(_)));
    let passer = game.current_player().unwrap();
    game.apply_saved(pass).unwrap();
    let bid = game.rules().acquiring.minimum_opening_bid;
    game.apply(Action::StartAuction { market: 0, bid }).unwrap();
    (game, passer)
}

#[test]
fn passing_on_opening_an_auction_ends_the_phase_for_that_player() {
    let (mut game, passer) = opened_after(Action::PassAuctions);
    let round = game.round();
    let Phase::Acquiring(a) = game.phase() else { unreachable!() };
    assert!(!a.auction.as_ref().unwrap().in_bidding[passer.0]);
    while matches!(game.phase(), Phase::Acquiring(_)) {
        assert_ne!(game.current_player(), Some(passer));
        let bid = game.rules().acquiring.minimum_opening_bid;
        let open = Action::StartAuction { market: 1, bid };
        // The last player left wins what they open without a bid.
        game.apply(if game.is_legal(&open) { open } else { Action::PassBid }).unwrap();
    }

    // Only for that phase: they can open again next round.
    advance_until(&mut game, |g| {
        g.round() > round && matches!(g.phase(), Phase::Acquiring(_)) && g.current_player() == Some(passer)
    });
    assert!(game.legal_actions().iter().any(|a| matches!(a, Action::StartAuction { .. })));
}

/// Moves don't say who made them, so replaying an old game under the new
/// rule would give a passed player's bids to someone else.
#[test]
fn games_saved_under_the_old_passing_rule_replay_as_played() {
    let (mut game, passer) = opened_after(Action::PassInitiative);
    while game.current_player() != Some(passer) {
        game.apply(Action::PassBid).unwrap();
    }
    let amount = game.rules().acquiring.minimum_opening_bid + 1;
    game.apply(Action::Bid { amount }).unwrap();
    let replayed = Game::replay(Arc::new(GameConfig::embedded()), 3, 5, game.history()).unwrap();
    assert_eq!(replayed.phase(), game.phase());

    let mut now = new_game(3, 5);
    advance_until(&mut now, |g| matches!(g.phase(), Phase::Acquiring(_)));
    assert!(now.apply(Action::PassInitiative).is_err(), "not in new play");
}

/// The last round, with a player who has moved their nobles and holds
/// `medals` medals and 2 SpecialEvent tokens; `supply` medals are left.
fn last_event(medals: u32, supply: u32) -> (Game, PlayerId, u8) {
    let mut game = new_game(3, 4);
    advance_until(&mut game, |g| g.is_last_round() && matches!(&g.phase, Phase::Producing(p) if p.rolled && p.used.iter().all(|u| *u)));
    let me = game.current_player().unwrap();
    let player = &mut game.players[me.0];
    player.medals = medals;
    player.assets.remove(Asset::SpecialEvent, player.assets.count(Asset::SpecialEvent));
    player.assets.add(Asset::SpecialEvent, 2);
    player.assets.add(Asset::Joker, 6);
    game.supply.medals = supply;
    let program = player_program(&game, me);
    (game, me, program)
}

fn player_program(game: &Game, p: PlayerId) -> u8 {
    game.player(p).programs.iter().map(|q| q.id).find(|&id| game.event_preview(p, id, 0).is_some()).unwrap()
}

#[test]
fn the_last_event_spends_every_medal_and_special_event() {
    // (medals held, medals in the supply, medals that count)
    for (held, supply, counted) in [(1, 5, 3), (1, 0, 3), (0, 1, 2), (0, 0, 0)] {
        let (mut game, me, program) = last_event(held, supply);
        assert!(!game.legal_actions().iter().any(|a| matches!(a, Action::ProduceEvent { .. })));
        let plain = game.event_preview(me, program, 0).unwrap().breakdown.total();
        let events = game.apply(Action::ProduceFinalEvent { program }).unwrap();
        let scored = events.iter().find_map(|e| match e {
            GameEvent::EventProduced { spectators, .. } => Some(*spectators),
            _ => None,
        });
        assert_eq!(scored, Some(plain + counted * game.rules().scoring.medal_bonus));
        assert_eq!(game.player(me).medals, 0);
        assert_eq!(game.player(me).assets.count(Asset::SpecialEvent), if counted == 0 { 2 } else { 0 });
        assert_eq!(game.supply.medals, held + supply, "tokens' medals go straight back");
    }
}

#[test]
fn last_events_from_old_saves_keep_the_medals_they_were_played_with() {
    let (mut game, me, program) = last_event(2, 5);
    assert!(game.apply(Action::ProduceEvent { program, medals: 1 }).is_err(), "not in new play");
    assert!(game.apply_saved(Action::ProduceEvent { program, medals: 3 }).is_err(), "more than they held");
    game.apply_saved(Action::ProduceEvent { program, medals: 1 }).unwrap();
    assert_eq!(game.player(me).medals, 1);
    assert_eq!(game.player(me).assets.count(Asset::SpecialEvent), 2);
}

/// The first producing turn, before the roll, with a medal in hand.
fn before_the_roll() -> (Game, PlayerId) {
    let mut game = new_game(3, 4);
    advance_until(&mut game, |g| matches!(&g.phase, Phase::Producing(_)));
    let me = game.current_player().unwrap();
    game.players[me.0].medals = 2;
    (game, me)
}

#[test]
fn medals_move_nobles_before_the_roll_but_not_between_it_and_the_dice() {
    let medal_moves = |g: &Game| g.legal_actions().iter().any(|a| matches!(a, Action::MedalMoveNoble { .. }));
    let (mut game, me) = before_the_roll();
    assert!(game.is_legal(&Action::RollDice));
    assert!(!game.is_legal(&Action::SkipEvent), "the dice come first");
    assert!(!game.legal_actions().iter().any(|a| matches!(a, Action::MoveNoble { .. })));

    let from = game.nobles[0].position;
    game.apply(Action::MedalMoveNoble { noble: 0, delta: 1 }).unwrap();
    assert_eq!(game.nobles[0].position, (from + 1) % game.rules().board.size);
    assert_eq!(game.player(me).medals, 1);
    assert_eq!(game.current_player(), Some(me));
    assert!(game.is_legal(&Action::RollDice), "still to roll");

    game.apply(Action::RollDice).unwrap();
    assert!(!game.is_legal(&Action::RollDice), "one roll a turn");
    assert!(!medal_moves(&game), "not between the roll and the dice");
    advance_until(&mut game, |g| matches!(&g.phase, Phase::Producing(p) if p.used.iter().all(|u| *u)));
    assert_eq!(game.current_player(), Some(me));
    assert!(medal_moves(&game), "again once the dice are used");
}

#[test]
fn old_saves_without_rolls_keep_their_dice() {
    let (mut now, _) = before_the_roll();
    let mut old = now.clone();
    let rolled = now.apply(Action::RollDice).unwrap();
    let action = now.legal_actions().into_iter().find(|a| matches!(a, Action::MoveNoble { .. })).unwrap();
    let moved = now.apply(action.clone()).unwrap();

    assert!(old.apply(action.clone()).is_err(), "not in new play");
    let before = old.clone();
    assert!(old.apply_saved(Action::MoveNoble { noble: 0, die: 0, distance: 99 }).is_err());
    assert_eq!(old, before, "a refused move changes nothing");
    let events = old.apply_saved(action).unwrap();
    assert_eq!(events, [rolled, moved].concat());
    assert_eq!(old.phase(), now.phase());
    assert_eq!(old.nobles(), now.nobles());
}
