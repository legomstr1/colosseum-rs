//! Game sessions and the JSON API the browser GUI talks to.
//!
//! The same code runs in two places: inside the axum server
//! (`impresario-web`) and inside the browser as WebAssembly
//! (`impresario-wasm`). Both pass requests to [`Api::route`], which takes a
//! method, a path and a JSON body and returns a status and a JSON body, so
//! the page can't tell which one it is talking to.
//!
//! Which bots exist and where seeds come from differ between the two, so
//! [`Api`] takes them as plain functions.

use impresario_engine::rng::seat_order;
use impresario_engine::agent::Agent;
use impresario_engine::{Action, DieFace, Game, GameConfig, GameEvent, Phase, PlayerId, ScoreBreakdown};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub mod recover;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeatKind {
    Human,
    /// Also stands in for retired bots, so games saved with one still load.
    #[serde(
        rename = "live-input",
        alias = "tuned-1",
        alias = "tuned-2",
        alias = "int-event",
        alias = "search",
        alias = "oracle",
        alias = "maestro",
        alias = "chameleon",
        alias = "trader",
        alias = "planner",
        alias = "auctioneer",
        alias = "showman",
        alias = "rollout",
        alias = "house",
        alias = "greedy",
        alias = "random"
    )]
    LiveInput,
}

pub type Bot = Box<dyn Agent + Send>;

/// Builds the bot for a seat, or `None` for a human seat. Only called for
/// kinds listed in [`Api::kinds`].
pub type BotFactory = fn(SeatKind, u64) -> Option<Bot>;

#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    /// Position in the whole log, so the page can tell what is new.
    pub n: usize,
    pub round: u32,
    /// "round", "phase" or "event".
    pub kind: &'static str,
    pub text: String,
    /// The dice of a roll, so the page can draw each player's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<Roll>,
    /// An event that beat its player's best, so the page can show where
    /// each final score came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<BestEvent>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Roll {
    pub player: PlayerId,
    pub dice: Vec<DieFace>,
}

/// A player's new best event. Their last one is their final score.
#[derive(Clone, Debug, Serialize)]
pub struct BestEvent {
    pub player: PlayerId,
    pub program: u8,
    pub spectators: u32,
    pub breakdown: ScoreBreakdown,
}

fn event_entry(n: usize, round: u32, e: &GameEvent) -> LogEntry {
    let roll = match e {
        GameEvent::DiceRolled { player, dice } => Some(Roll {
            player: *player,
            dice: dice.clone(),
        }),
        _ => None,
    };
    let best = match e {
        GameEvent::EventProduced {
            player,
            program,
            spectators,
            breakdown,
            new_best: true,
            ..
        } => Some(BestEvent {
            player: *player,
            program: *program,
            spectators: *spectators,
            breakdown: breakdown.clone(),
        }),
        _ => None,
    };
    LogEntry {
        n,
        round,
        kind: event_kind(e),
        text: e.to_string(),
        roll,
        best,
    }
}

fn new_game_entry(seed: u64) -> LogEntry {
    LogEntry {
        n: 0,
        round: 1,
        kind: "round",
        text: format!("New game, seed {seed}"),
        roll: None,
        best: None,
    }
}

fn event_kind(e: &GameEvent) -> &'static str {
    match e {
        GameEvent::RoundStarted { .. } => "round",
        GameEvent::PhaseStarted { .. } => "phase",
        _ => "event",
    }
}

pub struct Session {
    pub game: Game,
    pub seats: Vec<SeatKind>,
    bots: Vec<Option<Bot>>,
    pub log: Vec<LogEntry>,
    /// Set for a game played over the network, seen from one browser.
    pub online: Option<Online>,
}

/// An online game as one browser sees it. Moves come from the server, so
/// the session never runs bots on its own; the browser on bot duty asks
/// [`Session::bot_action`] and sends the result like any other move.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Online {
    /// This browser's seat; `None` for a spectator.
    pub me: Option<usize>,
    /// Player names by seat (empty for bots and open seats).
    pub names: Vec<String>,
}

fn make_bots(factory: BotFactory, seats: &[SeatKind], seed: u64) -> Vec<Option<Bot>> {
    seats
        .iter()
        .enumerate()
        .map(|(i, kind)| match kind {
            SeatKind::Human => None,
            k => factory(*k, seed.wrapping_add(i as u64 + 1)),
        })
        .collect()
}

impl Session {
    /// Replays `history` from `seed`, rebuilding the log. Bots are new
    /// instances, so after a load they may choose differently than before.
    pub fn replay(
        config: Arc<GameConfig>,
        factory: BotFactory,
        seats: Vec<SeatKind>,
        seed: u64,
        history: &[Action],
    ) -> Result<Self, String> {
        let game = Game::new(config, seats.len(), seed).map_err(|e| e.to_string())?;
        let mut s = Session {
            game,
            bots: make_bots(factory, &seats, seed),
            seats,
            log: vec![new_game_entry(seed)],
            online: None,
        };
        for (i, a) in history.iter().enumerate() {
            let events = s
                .game
                .apply_saved(a.clone())
                .map_err(|e| format!("action {i} ({a:?}) is illegal: {}", e.reason))?;
            s.record(&events);
        }
        Ok(s)
    }

    fn record(&mut self, events: &[GameEvent]) {
        for e in events {
            self.log
                .push(event_entry(self.log.len(), self.game.round(), e));
        }
    }

    /// Applies one action and returns a frame for the page to animate: who
    /// acted, what they did, the log lines it added and the state after it.
    pub fn step(&mut self, action: Action) -> Result<Frame, String> {
        let actor = self.game.current_player().ok_or("the game is over")?;
        let text = self.game.describe_action(&action);
        let log_from = self.log.len();
        let events = self.game.apply(action).map_err(|e| e.reason)?;
        self.record(&events);
        let mut v = view_with("", self, None);
        // The page has the full log and legal moves from the final view.
        v.log = &[];
        v.legal = Vec::new();
        let state = serde_json::to_value(&v).map_err(|e| e.to_string())?;
        Ok(Frame {
            actor,
            action: text,
            events,
            log_from,
            log_to: self.log.len(),
            state,
        })
    }

    /// Lets bots act until a human seat must decide or the game ends.
    /// Returns a frame per bot action.
    pub fn run_bots(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        while let Some(p) = self.game.current_player() {
            let Some(bot) = self.bots[p.0].as_mut() else {
                break;
            };
            let legal = self.game.legal_actions();
            let action = bot.choose_action(&self.game, &legal);
            frames.push(self.step(action).expect("bots only pick legal actions"));
        }
        frames
    }

    /// The move the bot in the seat to act would make, without applying
    /// it. `None` when the game is over or a human is to act.
    pub fn bot_action(&mut self) -> Option<Action> {
        let p = self.game.current_player()?;
        let bot = self.bots[p.0].as_mut()?;
        let legal = self.game.legal_actions();
        Some(bot.choose_action(&self.game, &legal))
    }

    /// The page's view of this session (`id` is echoed back to the page).
    pub fn view_json(&self, id: &str) -> Value {
        serde_json::to_value(view_with(id, self, None)).expect("views serialize")
    }

    /// Applies a move and returns the view after it with a one-frame
    /// `trail`, for the page to animate.
    pub fn apply_json(&mut self, id: &str, action: Action) -> Result<Value, String> {
        let frame = self.step(action)?;
        let mut v = view_with(id, self, None);
        v.trail = vec![frame];
        serde_json::to_value(v).map_err(|e| e.to_string())
    }

    pub fn saved(&self) -> SavedGame {
        SavedGame {
            seats: self.seats.clone(),
            seed: self.game.seed(),
            history: self.game.history().to_vec(),
            house_rules: self.game.house_rules().to_vec(),
        }
    }
}

/// One applied action, for the page to play back move by move.
#[derive(Serialize)]
pub struct Frame {
    actor: PlayerId,
    /// `describe_action` text, from before the action was applied.
    action: String,
    /// What happened, for animations (token flights, noble moves...).
    events: Vec<GameEvent>,
    /// The log entries `log_from..log_to` came from this action.
    log_from: usize,
    log_to: usize,
    /// The view after the action, without `log` or `legal`.
    state: Value,
}

#[derive(Serialize)]
struct LegalAction {
    action: Action,
    text: String,
}

/// Everything the page draws. Built fresh for every response.
#[derive(Serialize)]
pub struct View<'a> {
    id: &'a str,
    house_rules: &'a [String],
    seed: u64,
    round: u32,
    num_rounds: u32,
    start_player: PlayerId,
    phase: &'a Phase,
    current_player: Option<PlayerId>,
    /// True when the player to act is a human, so `legal` is filled in.
    human_to_act: bool,
    /// The human to act may propose a trade.
    can_propose: bool,
    /// The human to act is answering an offer and may counter it.
    can_counter: bool,
    seats: &'a [SeatKind],
    players: &'a [impresario_engine::PlayerState],
    stars_held: Vec<usize>,
    nobles: &'a [impresario_engine::Noble],
    markets: &'a [Vec<impresario_engine::Asset>],
    programs_for_sale: &'a [u8],
    supply: &'a impresario_engine::Supply,
    stars: Vec<(impresario_engine::Asset, Option<PlayerId>)>,
    bag_count: usize,
    /// How many of each token are left to draw. Counts only: the draw order
    /// is secret.
    bag_tokens: impresario_engine::Assets,
    legal: Vec<LegalAction>,
    /// While a human is producing: what each program they can produce would
    /// score with the nobles where they are and no medals added (all of them
    /// in the last round). The page shows it while the dice are still to use.
    event_scores: BTreeMap<u8, u32>,
    log: &'a [LogEntry],
    game_over: bool,
    ranking: Vec<PlayerId>,
    /// Actions taken so far.
    history_len: usize,
    /// Set when this view is a past position of the game (read-only).
    replay: Option<ReplayInfo>,
    /// Set in online games: whose browser this is, and player names.
    #[serde(skip_serializing_if = "Option::is_none")]
    online: Option<&'a Online>,
    /// The actions this request applied, in order, for the page to animate.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    trail: Vec<Frame>,
}

/// Where a step-through view sits in the game it was taken from.
#[derive(Serialize)]
struct ReplayInfo {
    /// Actions applied to reach this position.
    step: usize,
    /// Actions in the whole game.
    total: usize,
    /// Steps where a phase starts, for jumping between phases.
    marks: Vec<Mark>,
    /// The action that led here and who took it.
    last: Option<(PlayerId, String)>,
    /// The action taken from this position, and who will take it.
    next: Option<(PlayerId, String)>,
}

#[derive(Serialize)]
struct Mark {
    step: usize,
    round: u32,
    phase: String,
}

fn phase_label(p: &Phase) -> String {
    p.kind()
        .map_or_else(|| "GameOver".to_string(), |k| format!("{k:?}"))
}

fn view_with<'a>(id: &'a str, s: &'a Session, replay: Option<ReplayInfo>) -> View<'a> {
    let g = &s.game;
    let current = g.current_player();
    // Online, only this browser's own seat acts from this page.
    let mine = |p: PlayerId| match &s.online {
        Some(o) => o.me == Some(p.0),
        None => s.seats[p.0] == SeatKind::Human,
    };
    let human_to_act = replay.is_none() && current.is_some_and(mine);
    let legal = if human_to_act {
        g.legal_actions()
            .into_iter()
            .map(|a| LegalAction {
                text: g.describe_action(&a),
                action: a,
            })
            .collect()
    } else {
        Vec::new()
    };
    let (can_propose, can_counter) = match (g.phase(), current) {
        (Phase::Trading { offer, .. }, Some(_)) if human_to_act => {
            (offer.is_none(), offer.is_some())
        }
        _ => (false, false),
    };
    let event_scores = match (g.phase(), current) {
        (Phase::Producing(_), Some(p)) if human_to_act => {
            let medals = if g.is_last_round() { g.event_medals(p) } else { 0 };
            g.player(p)
                .programs
                .iter()
                .filter_map(|q| Some((q.id, g.event_preview(p, q.id, medals)?.breakdown.total())))
                .collect()
        }
        _ => BTreeMap::new(),
    };
    View {
        id,
        house_rules: g.house_rules(),
        seed: g.seed(),
        round: g.round(),
        num_rounds: g.rules().num_rounds,
        start_player: g.start_player(),
        phase: g.phase(),
        current_player: current,
        human_to_act,
        can_propose,
        can_counter,
        seats: &s.seats,
        players: g.players(),
        stars_held: (0..g.num_players())
            .map(|i| g.stars_held(PlayerId(i)))
            .collect(),
        nobles: g.nobles(),
        markets: g.markets(),
        programs_for_sale: g.programs_for_sale(),
        supply: g.supply(),
        stars: g.stars().iter().map(|(a, h)| (*a, *h)).collect(),
        bag_count: g.bag().len() + g.green_pool().len(),
        bag_tokens: g.bag().iter().chain(g.green_pool()).copied().collect(),
        legal,
        event_scores,
        log: &s.log,
        game_over: g.is_over(),
        ranking: g.ranking(),
        history_len: g.history().len(),
        replay,
        online: s.online.as_ref(),
        trail: Vec::new(),
    }
}

/// Everything needed to rebuild a game: replaying `history` from `seed`.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedGame {
    pub seats: Vec<SeatKind>,
    pub seed: u64,
    pub history: Vec<Action>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub house_rules: Vec<String>,
}

#[derive(Deserialize)]
struct NewGame {
    #[serde(default)]
    house_rules: Vec<String>,
    seats: Vec<SeatKind>,
    seed: Option<u64>,
    /// Put the players in a random order, which the seed decides.
    #[serde(default)]
    shuffle: bool,
}

#[derive(Deserialize)]
struct PostAction {
    action: Action,
}

#[derive(Deserialize)]
struct LoadGame {
    #[serde(flatten)]
    saved: SavedGame,
    /// Keep this id (so an old page URL works again). A new one by default.
    id: Option<String>,
}

#[derive(Deserialize)]
struct RecoverGame {
    #[serde(default)]
    house_rules: Vec<String>,
    seats: Vec<SeatKind>,
    seed: u64,
    /// The `text` of every log entry after the "New game" line.
    log: Vec<String>,
}

/// The most finishes one odds request plays, so it can't tie up the server.
const MAX_ODDS_GAMES: u64 = 64;

/// An API error: an HTTP status and a message.
pub type ApiError = (u16, String);
type ApiResult = Result<Value, ApiError>;

fn err(status: u16, message: impl Into<String>) -> ApiError {
    (status, message.into())
}

fn json(v: impl Serialize) -> ApiResult {
    serde_json::to_value(v).map_err(|e| err(500, e.to_string()))
}

fn parse<T: for<'de> Deserialize<'de>>(body: &str) -> Result<T, ApiError> {
    serde_json::from_str(body).map_err(|e| err(400, format!("bad request: {e}")))
}

/// Every game in memory, plus what the host provides.
pub struct Api {
    pub config: Arc<GameConfig>,
    /// Seat kinds offered on the setup screen ("human" included).
    pub kinds: Vec<SeatKind>,
    pub bots: BotFactory,
    /// A seed for a game created without one.
    pub fresh_seed: fn() -> u64,
    games: HashMap<String, Session>,
}

impl Api {
    pub fn new(
        config: GameConfig,
        kinds: Vec<SeatKind>,
        bots: BotFactory,
        fresh_seed: fn() -> u64,
    ) -> Self {
        Api {
            config: Arc::new(config),
            kinds,
            bots,
            fresh_seed,
            games: HashMap::new(),
        }
    }

    pub fn game(&self, id: &str) -> Option<&Session> {
        self.games.get(id)
    }

    /// Handles one request. `path` may carry a query string. Returns the
    /// HTTP status and the JSON response body.
    pub fn route(&mut self, method: &str, path: &str, body: &str) -> (u16, String) {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let result = match (method, parts.as_slice()) {
            ("GET", ["api", "config"]) => json(self.config.as_ref()),
            ("GET", ["api", "seats"]) => json(&self.kinds),
            ("POST", ["api", "games"]) => parse(body).and_then(|r| self.create(r)),
            ("POST", ["api", "games", "load"]) => parse(body).and_then(|r| self.load(r)),
            ("POST", ["api", "games", "recover"]) => parse(body).and_then(|r| self.recover(r)),
            ("GET", ["api", "games", id]) => self.get(id),
            ("POST", ["api", "games", id, "actions"]) => {
                parse(body).and_then(|r| self.action(id, r))
            }
            ("GET", ["api", "games", id, "save"]) => self.save(id),
            ("POST", ["api", "games", id, "undo"]) => self.undo(id),
            ("GET", ["api", "games", id, "step"]) => {
                let step = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("step="))
                    .and_then(|v| v.parse().ok());
                match step {
                    Some(step) => self.step(id, step),
                    None => Err(err(400, "missing ?step=N")),
                }
            }
            ("GET", ["api", "games", id, "odds"]) => {
                let number = |name: &str| {
                    let value = query.split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='));
                    value.and_then(|v| v.parse::<u64>().ok())
                };
                match (number("step"), number("from"), number("games")) {
                    (Some(step), Some(from), Some(games)) => self.odds(id, step as usize, from, games),
                    _ => Err(err(400, "missing ?step=N&from=N&games=N")),
                }
            }
            _ => Err(err(404, "no such endpoint")),
        };
        match result {
            Ok(v) => (200, v.to_string()),
            Err((status, message)) => (status, serde_json::json!({ "error": message }).to_string()),
        }
    }

    fn session(&self, id: &str) -> Result<&Session, ApiError> {
        self.games.get(id).ok_or_else(|| err(404, "no such game"))
    }

    fn session_mut(&mut self, id: &str) -> Result<&mut Session, ApiError> {
        self.games
            .get_mut(id)
            .ok_or_else(|| err(404, "no such game"))
    }

    /// The config for a game with these house rules.
    fn config_for(&self, house_rules: &[String]) -> Result<Arc<GameConfig>, ApiError> {
        if house_rules.is_empty() {
            return Ok(self.config.clone());
        }
        let config = self.config.with_house_rules(house_rules);
        config.map(Arc::new).map_err(|e| err(400, e.to_string()))
    }

    fn check_kinds(&self, seats: &[SeatKind]) -> Result<(), ApiError> {
        match seats.iter().find(|k| !self.kinds.contains(k)) {
            Some(k) => Err(err(400, format!("seat kind {k:?} isn't available here"))),
            None => Ok(()),
        }
    }

    fn view_trail(id: &str, s: &Session, trail: Vec<Frame>) -> ApiResult {
        let mut v = view_with(id, s, None);
        v.trail = trail;
        json(v)
    }

    fn create(&mut self, req: NewGame) -> ApiResult {
        self.check_kinds(&req.seats)?;
        let seed = req.seed.unwrap_or_else(self.fresh_seed);
        let mut seats = req.seats;
        if req.shuffle {
            seats = seat_order(seats.len(), seed).into_iter().map(|s| seats[s]).collect();
        }
        let config = self.config_for(&req.house_rules)?;
        let mut session = Session::replay(config, self.bots, seats, seed, &[])
            .map_err(|e| err(400, e))?;
        let trail = session.run_bots();
        let id = format!(
            "{:x}",
            seed ^ (self.games.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        );
        let response = Self::view_trail(&id, &session, trail);
        self.games.insert(id, session);
        response
    }

    fn get(&self, id: &str) -> ApiResult {
        json(view_with(id, self.session(id)?, None))
    }

    fn action(&mut self, id: &str, req: PostAction) -> ApiResult {
        let s = self.session_mut(id)?;
        let Some(p) = s.game.current_player() else {
            return Err(err(409, "the game is over"));
        };
        if s.seats[p.0] != SeatKind::Human {
            return Err(err(409, "it's a bot's turn"));
        }
        let first = s.step(req.action).map_err(|e| err(422, e))?;
        let mut trail = vec![first];
        trail.extend(s.run_bots());
        Self::view_trail(id, s, trail)
    }

    fn save(&self, id: &str) -> ApiResult {
        json(self.session(id)?.saved())
    }

    fn insert(&mut self, id: Option<String>, mut session: Session) -> ApiResult {
        session.run_bots();
        let n = self.games.len() as u64 + 1;
        let id = id.unwrap_or_else(|| {
            format!(
                "{:x}",
                session.game.seed() ^ n.wrapping_mul(0xbf58_476d_1ce4_e5b9)
            )
        });
        let response = json(view_with(&id, &session, None));
        self.games.insert(id, session);
        response
    }

    fn load(&mut self, req: LoadGame) -> ApiResult {
        let SavedGame {
            seats,
            seed,
            history,
            house_rules,
        } = req.saved;
        self.check_kinds(&seats)?;
        let config = self.config_for(&house_rules)?;
        let session = Session::replay(config, self.bots, seats, seed, &history)
            .map_err(|e| err(422, e))?;
        self.insert(req.id, session)
    }

    /// Rebuilds a game's history from its seed and log text, for games on a
    /// server that had no save endpoint. Returns a `SavedGame`.
    fn recover(&self, req: RecoverGame) -> ApiResult {
        let config = self.config_for(&req.house_rules)?;
        let game = Game::new(config, req.seats.len(), req.seed)
            .map_err(|e| err(400, e.to_string()))?;
        let human: Vec<bool> = req.seats.iter().map(|k| *k == SeatKind::Human).collect();
        let r = recover::recover(game, &req.log, &human).map_err(|e| err(422, e))?;
        json(SavedGame {
            seats: req.seats,
            seed: req.seed,
            history: r.history,
            house_rules: req.house_rules,
        })
    }

    /// The game as it stood after its first `step` actions, read-only, for
    /// stepping through a game. Bots aren't consulted: the history is replayed.
    fn step(&self, id: &str, step: usize) -> ApiResult {
        let s = self.session(id)?;
        let (seats, seed, history) = (s.seats.clone(), s.game.seed(), s.game.history());
        let step = step.min(history.len());
        let mut g = Game::new(s.game.shared_config(), seats.len(), seed)
            .map_err(|e| err(500, e.to_string()))?;
        let mut marks = vec![Mark {
            step: 0,
            round: g.round(),
            phase: phase_label(g.phase()),
        }];
        let mut at_step = None;
        let mut last = None;
        let mut next = None;
        let mut log = vec![new_game_entry(seed)];
        for (i, a) in history.iter().enumerate() {
            if i == step {
                at_step = Some((g.clone(), std::mem::take(&mut log)));
            }
            let who = g.current_player().unwrap_or(PlayerId(0));
            let text = g.describe_action(a);
            if i + 1 == step {
                last = Some((who, text.clone()));
            }
            if i == step {
                next = Some((who, text));
            }
            let before = (g.round(), phase_label(g.phase()));
            let events = g.apply_saved(a.clone()).map_err(|e| err(500, e.to_string()))?;
            if i < step {
                for e in &events {
                    log.push(event_entry(log.len(), g.round(), e));
                }
            }
            let after = (g.round(), phase_label(g.phase()));
            if after != before {
                marks.push(Mark {
                    step: i + 1,
                    round: after.0,
                    phase: after.1,
                });
            }
        }
        let total = history.len();
        let (game, log) = at_step.unwrap_or((g, log));
        let session = Session {
            game,
            bots: seats.iter().map(|_| None).collect(),
            seats,
            log,
            online: None,
        };
        let info = ReplayInfo {
            step,
            total,
            marks,
            last,
            next,
        };
        json(view_with(id, &session, Some(info)))
    }

    /// How often each player wins from the position after `step` actions, with
    /// a bot in every seat and the unseen luck drawn again. Plays `games`
    /// finishes, numbered from `from`: the page asks for a few at a time and
    /// adds them up. A number always gives the same luck, so two positions
    /// can be compared.
    fn odds(&self, id: &str, step: usize, from: u64, games: u64) -> ApiResult {
        let s = self.session(id)?;
        let n = s.seats.len();
        let kind = self.kinds.iter().copied().find(|k| *k != SeatKind::Human);
        let kind = kind.ok_or_else(|| err(409, "no bot to play the game out"))?;
        let history = s.game.history();
        let at = &history[..step.min(history.len())];
        let game = Game::replay(s.game.shared_config(), n, s.game.seed(), at).map_err(|e| err(500, e))?;
        let mut wins = vec![0u32; n];
        for luck in from..from.saturating_add(games.min(MAX_ODDS_GAMES)) {
            let mut game = game.with_new_luck(luck);
            let mut bots = make_bots(self.bots, &vec![kind; n], luck.wrapping_mul(31));
            bots.iter_mut().flatten().for_each(|b| b.play_fast());
            while let Some(p) = game.current_player() {
                let bot = bots[p.0].as_mut().ok_or_else(|| err(500, "no bot"))?;
                let action = bot.choose_action(&game, &game.legal_actions());
                game.apply(action).map_err(|e| err(500, e.to_string()))?;
            }
            wins[game.ranking()[0].0] += 1;
        }
        json(serde_json::json!({ "wins": wins }))
    }

    /// Takes back the last human action and everything after it.
    fn undo(&mut self, id: &str) -> ApiResult {
        let factory = self.bots;
        let s = self.session_mut(id)?;
        let config = s.game.shared_config();
        // Who made each action: replay and ask before each one.
        let history = s.game.history().to_vec();
        let mut g = Game::new(config.clone(), s.seats.len(), s.game.seed())
            .map_err(|e| err(500, e.to_string()))?;
        let mut last_human = None;
        for (i, a) in history.iter().enumerate() {
            if g.current_player()
                .is_some_and(|p| s.seats[p.0] == SeatKind::Human)
            {
                last_human = Some(i);
            }
            g.apply_saved(a.clone()).expect("history replays");
        }
        let Some(cut) = last_human else {
            return Err(err(409, "nothing to undo"));
        };
        *s = Session::replay(
            config,
            factory,
            s.seats.clone(),
            s.game.seed(),
            &history[..cut],
        )
        .map_err(|e| err(500, e))?;
        json(view_with(id, s, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use impresario_engine::agent::Agent;
    use impresario_bot_live_input::LiveInputAgent;

    /// A save naming a bot that has since been removed still loads, with
    /// live-input in that seat and the position unchanged.
    #[test]
    fn saves_with_retired_bots_load() {
        fn bot(_: SeatKind, seed: u64) -> Option<Bot> {
            Some(Box::new(LiveInputAgent::new(seed)))
        }
        let config = Arc::new(GameConfig::embedded());
        let mut game = Game::new(config, 3, 7).unwrap();
        let mut agents: Vec<LiveInputAgent> = (1..4).map(LiveInputAgent::new).collect();
        while game.history().len() < 60 || game.current_player() != Some(PlayerId(0)) {
            let p = game.current_player().unwrap();
            let action = agents[p.0].choose_action(&game, &game.legal_actions());
            game.apply(action).unwrap();
        }
        let kinds = vec![SeatKind::Human, SeatKind::LiveInput];
        let mut api = Api::new(GameConfig::embedded(), kinds, bot, || 7);
        for retired in [
            "tuned-1", "tuned-2", "int-event", "search", "oracle", "maestro", "chameleon", "trader",
            "planner", "auctioneer", "showman", "rollout", "house", "greedy", "random",
        ] {
            let save = serde_json::json!({
                "seats": ["human", retired, "live-input"], "seed": 7, "history": game.history(),
            });
            let (status, body) = api.route("POST", "/api/games/load", &save.to_string());
            assert_eq!(status, 200, "{retired}: {body}");
            let v: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["seats"][1], "live-input");
            assert_eq!(v["history_len"], game.history().len());
        }
    }

    /// Shuffling follows the seed, and the save keeps the shuffled seats.
    #[test]
    fn new_games_shuffle_seats_when_asked() {
        fn bot(_: SeatKind, seed: u64) -> Option<Bot> {
            Some(Box::new(LiveInputAgent::new(seed)))
        }
        let kinds = vec![SeatKind::Human, SeatKind::LiveInput];
        let mut api = Api::new(GameConfig::embedded(), kinds, bot, || 7);
        let mut seat_of = |seed: u64, shuffle: Option<bool>| {
            let mut req = serde_json::json!({ "seats": ["human", "live-input", "live-input"], "seed": seed });
            if let Some(on) = shuffle {
                req["shuffle"] = on.into();
            }
            let (status, body) = api.route("POST", "/api/games", &req.to_string());
            assert_eq!(status, 200, "{body}");
            let view: Value = serde_json::from_str(&body).unwrap();
            let id = view["id"].as_str().unwrap();
            let (_, save) = api.route("GET", &format!("/api/games/{id}/save"), "");
            let save: Value = serde_json::from_str(&save).unwrap();
            assert_eq!(save["seats"], view["seats"]);
            let seats = save["seats"].as_array().unwrap();
            assert_eq!(seats.iter().filter(|s| *s == "human").count(), 1);
            seats.iter().position(|s| s == "human").unwrap()
        };
        let seats: Vec<usize> = (0..12).map(|seed| seat_of(seed, Some(true))).collect();
        assert!((0..3).all(|s| seats.contains(&s)), "{seats:?}");
        assert_eq!(seat_of(5, Some(true)), seats[5], "same seed, same seat");
        assert!((0..12).all(|seed| seat_of(seed, None) == 0));
    }

    /// The view's token counts, the markets, the hands and the tokens out of
    /// the game add up to the whole set through a full game.
    #[test]
    fn bag_tokens_count_what_is_left_to_draw() {
        let config = Arc::new(GameConfig::embedded());
        let game = Game::new(config.clone(), 3, 7).unwrap();
        let mut s = Session {
            game,
            seats: vec![SeatKind::Human; 3],
            bots: Vec::new(),
            log: Vec::new(),
            online: None,
        };
        let mut agents: Vec<LiveInputAgent> = (1..4).map(LiveInputAgent::new).collect();
        while let Some(p) = s.game.current_player() {
            let view = serde_json::to_value(view_with("t", &s, None)).unwrap();
            let left = &view["bag_tokens"];
            let sum: u64 = left.as_object().unwrap().values().map(|n| n.as_u64().unwrap()).sum();
            assert_eq!(Some(sum), view["bag_count"].as_u64());
            for (a, total) in &config.rules.assets.total {
                if !a.is_standard() {
                    continue;
                }
                let seen: u32 = s.game.players().iter().map(|p| p.assets.count(*a)).sum::<u32>()
                    + s.game.markets().iter().flatten().filter(|t| *t == a).count() as u32
                    + s.game.discarded().count(*a);
                let left = left[format!("{a:?}")].as_u64().unwrap_or(0) as u32;
                assert_eq!(left + seen, *total, "{a:?}");
            }
            let action = agents[p.0].choose_action(&s.game, &s.game.legal_actions());
            s.game.apply(action).unwrap();
        }
    }

    /// The scores shown while the dice are still to use are the ones the
    /// events are then produced for, if the nobles stay out of it.
    #[test]
    fn event_scores_match_what_producing_offers() {
        fn no_bot(_: SeatKind, _: u64) -> Option<Bot> {
            None
        }
        let config = Arc::new(GameConfig::embedded());
        let mut s = Session::replay(config, no_bot, vec![SeatKind::Human; 3], 7, &[]).unwrap();
        let mut compared = 0;
        while !s.game.is_over() {
            let legal = s.game.legal_actions();
            let view = view_with("", &s, None);
            if !matches!(s.game.phase(), Phase::Producing(_)) {
                assert!(view.event_scores.is_empty());
            }
            for l in &view.legal {
                let (Action::ProduceEvent { program, medals: 0 } | Action::ProduceFinalEvent { program }) = l.action else {
                    continue;
                };
                let score = view.event_scores[&program];
                assert!(l.text.ends_with(&format!(": {score} spectators")), "{} / {score}", l.text);
                compared += 1;
            }
            drop(view);
            let pick = legal.iter().find(|a| matches!(a, Action::EndInvesting | Action::PassAuctions | Action::EndTrading | Action::RollDice | Action::ProduceEvent { .. } | Action::ProduceFinalEvent { .. }));
            s.game.apply(pick.unwrap_or(&legal[0]).clone()).unwrap();
        }
        assert!(compared > 0);
    }

    /// Every roll is in the log with its dice, live and when stepping
    /// through, so the page can show what each player rolled.
    #[test]
    fn log_carries_rolls() {
        fn bot(_: SeatKind, seed: u64) -> Option<Bot> {
            Some(Box::new(LiveInputAgent::new(seed)))
        }
        let mut api = Api::new(GameConfig::embedded(), vec![SeatKind::LiveInput], bot, || 7);
        let (status, body) = api.route(
            "POST",
            "/api/games",
            r#"{"seats":["live-input","live-input","live-input"]}"#,
        );
        assert_eq!(status, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let rolls = |v: &Value| -> Vec<Value> {
            let log = v["log"].as_array().unwrap();
            log.iter().filter(|e| e.get("roll").is_some()).cloned().collect()
        };
        let live = rolls(&v);
        assert_eq!(live.len() as u64, 3 * v["num_rounds"].as_u64().unwrap());
        assert!(live.iter().all(|e| !e["roll"]["dice"].as_array().unwrap().is_empty()));
        let path = format!("/api/games/{}/step?step=99999", v["id"].as_str().unwrap());
        let (_, body) = api.route("GET", &path, "");
        assert_eq!(rolls(&serde_json::from_str(&body).unwrap()), live);
    }

    /// Each player's last `best` entry adds up to their final score, live and
    /// when stepping through, so the page can break the score down.
    #[test]
    fn log_carries_what_final_scores_are_made_of() {
        fn bot(_: SeatKind, seed: u64) -> Option<Bot> {
            Some(Box::new(LiveInputAgent::new(seed)))
        }
        let mut api = Api::new(GameConfig::embedded(), vec![SeatKind::LiveInput], bot, || 7);
        let (status, body) = api.route(
            "POST",
            "/api/games",
            r#"{"seats":["live-input","live-input","live-input"]}"#,
        );
        assert_eq!(status, 200, "{body}");
        let live: Value = serde_json::from_str(&body).unwrap();
        let path = format!("/api/games/{}/step?step=99999", live["id"].as_str().unwrap());
        let (_, body) = api.route("GET", &path, "");
        for v in [live, serde_json::from_str(&body).unwrap()] {
            assert_eq!(v["game_over"], true);
            for (i, p) in v["players"].as_array().unwrap().iter().enumerate() {
                let log = v["log"].as_array().unwrap();
                let last = log.iter().rfind(|e| e["best"]["player"] == i);
                let best = &last.expect("every bot produces")["best"];
                let b: ScoreBreakdown = serde_json::from_value(best["breakdown"].clone()).unwrap();
                assert_eq!(best["spectators"], p["best_score"]);
                assert_eq!(Value::from(b.total()), p["best_score"]);
            }
        }
    }

    /// Games from before a rule changed can still be stepped through and undone.
    #[test]
    fn old_games_replay_and_undo() {
        let save = include_str!("../../bots/live-input/tests/fixtures/online_game_1.json");
        let mut save: Value = serde_json::from_str(save).unwrap();
        let seats = save["seats"].as_array().unwrap().len();
        save["seats"] = serde_json::json!(vec!["human"; seats]);
        let mut api = Api::new(GameConfig::embedded(), vec![SeatKind::Human], |_, _| None, || 7);
        let (status, body) = api.route("POST", "/api/games/load", &save.to_string());
        assert_eq!(status, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let id = v["id"].as_str().unwrap();
        let (status, body) = api.route("GET", &format!("/api/games/{id}/step?step=100"), "");
        assert_eq!(status, 200, "{body}");
        let (status, body) = api.route("POST", &format!("/api/games/{id}/undo"), "");
        assert_eq!(status, 200, "{body}");
    }

    #[test]
    fn a_house_rule_stays_with_its_game() {
        let mut api = Api::new(GameConfig::embedded(), vec![SeatKind::Human], |_, _| None, || 7);
        let body = r#"{"seats":["human","human","human"],"house_rules":["repeat_bonus_8"]}"#;
        let (status, view) = api.route("POST", "/api/games", body);
        assert_eq!(status, 200);
        let id = serde_json::from_str::<Value>(&view).unwrap()["id"].as_str().unwrap().to_string();
        let game = &api.game(&id).unwrap().game;
        assert_eq!(game.config().rules.scoring.previous_program_bonus, 8);
        // The save names the rule, and loading it applies it again.
        let (_, saved) = api.route("GET", &format!("/api/games/{id}/save"), "");
        assert!(saved.contains("repeat_bonus_8"));
        let (status, view) = api.route("POST", "/api/games/load", &saved);
        assert_eq!(status, 200);
        assert!(view.contains(r#""house_rules":["repeat_bonus_8"]"#));
        let (status, _) = api.route("POST", "/api/games", &body.replace("bonus_8", "bonus_9"));
        assert_eq!(status, 400);
    }
}
