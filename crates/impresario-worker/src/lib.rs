//! The Cloudflare Worker for online play (see `docs/ONLINE.md`).
//!
//! Static files (the page and the WebAssembly engine, built into `dist/`)
//! are served by Workers Static Assets and never reach this code. The
//! Worker handles:
//! - `POST /api/login {password}`: checks the shared password (secret
//!   `SITE_PASSWORD`) and sets a signed cookie. Everything below needs it.
//! - `POST /api/online/games {seats}`: makes a game code and sets up its
//!   Durable Object.
//! - `GET /api/online/games/{code}`: whether that game exists.
//! - `GET /ws/{code}`: a WebSocket to that game's Durable Object.
//! - `/api/feedback`: reports from players, as GitHub issues ([`feedback`]).
//!
//! Each game is one [`GameRoom`]. It keeps the seed, the seats, who holds
//! which seat, and the ordered moves. It checks every move with the engine
//! and relays accepted ones to every browser. Browsers run the engine
//! themselves, and the one on bot duty sends the bots' moves.

mod feedback;

use impresario_engine::rng::seat_order;
use impresario_engine::{Action, Game, GameConfig};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use worker::wasm_bindgen::prelude::*;
use worker::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = crypto, js_name = randomUUID)]
    fn random_uuid() -> String;
    #[wasm_bindgen(js_namespace = Date)]
    fn now() -> f64;
}

/// 122 random bits as 32 hex digits.
fn random_hex() -> String {
    random_uuid().replace('-', "")
}

/// A short game code in Crockford base32 (no I, L, O, U).
fn game_code() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let bits = u128::from_str_radix(&random_hex(), 16).unwrap_or(0);
    (0..6)
        .map(|i| ALPHABET[((bits >> (5 * i)) & 31) as usize] as char)
        .collect()
}

/// Seat kinds online play offers. Bots run in a player's browser, which has
/// only live-input built in.
const HUMAN: &str = "human";
const BOT_KINDS: &[&str] = &["live-input"];

#[derive(Clone, Serialize, Deserialize)]
struct Meta {
    seats: Vec<String>,
    seed: u64,
    /// The game code, for the archive row.
    #[serde(default)]
    code: String,
    /// When the game was created (ms since 1970).
    #[serde(default)]
    started: f64,
    /// Still in the waiting room: seats can change and no moves are taken.
    /// Games made before the waiting room existed have no such field and
    /// are already being played.
    #[serde(default)]
    lobby: bool,
    /// Shuffle the seats when the host starts the game. Off for games made
    /// before this existed.
    #[serde(default)]
    shuffle: bool,
    #[serde(default)]
    house_rules: Vec<String>,
}

/// What changes when the host starts the game, stored in one write.
#[derive(Serialize)]
struct Started<'a> {
    meta: &'a Meta,
    claims: &'a [Option<Claim>],
    stand_in: &'a [bool],
}

/// What a new game's object is set up with.
#[derive(Serialize, Deserialize)]
struct Init {
    meta: Meta,
    /// Seats kept for the players of the game before it.
    claims: Vec<Option<Claim>>,
}

/// The next game this finished one's players go on to.
#[derive(Clone, Serialize, Deserialize)]
struct Again {
    code: String,
    /// Who asked for it.
    name: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Claim {
    name: String,
    token: String,
    /// When the seat was taken (ms). The longest-seated player hosts.
    #[serde(default)]
    since: f64,
}

/// What a WebSocket is, kept on the socket so it survives hibernation.
#[derive(Clone, Serialize, Deserialize)]
struct Attachment {
    seat: Option<usize>,
    /// When it joined (ms), to pick the bot runner.
    joined: f64,
    /// Whether it has sent `join`, so its seat (or lack of one) is known.
    #[serde(default)]
    ready: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ClientMsg {
    Join {
        #[serde(default)]
        name: String,
        seat: Option<usize>,
        token: Option<String>,
    },
    Action {
        index: usize,
        action: Action,
        /// Sent for a bot, not the player: dropped quietly if it's too late.
        #[serde(default)]
        bot: bool,
    },
    /// Waiting room only: give up this socket's seat.
    Stand {},
    /// Waiting room, host only: open a seat to people or give it to a bot.
    SetSeat {
        seat: usize,
        kind: String,
    },
    /// Waiting room, host only.
    AddSeat {},
    /// Waiting room, host only.
    RemoveSeat {
        seat: usize,
    },
    /// Waiting room, host only: whether starting shuffles the seats.
    SetShuffle {
        on: bool,
    },
    /// Waiting room, host only: turn a house rule on or off.
    SetHouseRule {
        id: String,
        on: bool,
    },
    /// Waiting room, host only: begin play. A bot plays each open seat
    /// until someone takes it.
    Start {},
    /// Finished games, players only: open a waiting room for the same group.
    Again {},
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum ServerMsg<'a> {
    Hello {
        seats: &'a [String],
        seed: u64,
        history: &'a [Action],
        house_rules: &'a [String],
        names: Vec<String>,
        you: You,
        /// Set once a finished game's players have a next one.
        again: Option<&'a Again>,
    },
    /// The waiting room, on every change to it.
    Lobby {
        seats: &'a [String],
        names: Vec<String>,
        connected: Vec<bool>,
        host: Option<usize>,
        shuffle: bool,
        house_rules: &'a [String],
        you: You,
    },
    Seats {
        names: Vec<String>,
        connected: Vec<bool>,
        bot_runner: Option<usize>,
        /// Human seats a bot is playing until their player comes back.
        stand_in: Vec<bool>,
    },
    Applied {
        index: usize,
        action: &'a Action,
    },
    /// The finished game's players have a next game. A seat's token from
    /// this game holds the same seat there.
    Again(&'a Again),
    Error {
        message: String,
    },
}

#[derive(Serialize)]
struct You {
    seat: Option<usize>,
    token: Option<String>,
}

#[derive(Deserialize)]
struct NewGame {
    seats: Vec<String>,
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

// ---------- the shared password ----------

type HmacSha256 = Hmac<Sha256>;
const COOKIE: &str = "imp_auth";
const COOKIE_DAYS: u64 = 30;

/// The key cookies are signed with. It comes from the password, so changing
/// the password signs everyone out.
fn cookie_key(password: &str) -> [u8; 32] {
    Sha256::digest(format!("impresario-auth-v1:{password}").as_bytes()).into()
}

fn sign(key: &[u8], msg: &str) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(msg.as_bytes());
    mac
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Constant-time password check: compare HMACs of both, never the strings.
fn password_matches(given: &str, real: &str) -> bool {
    let key = b"impresario-password-compare";
    let expected = sign(key, real).finalize().into_bytes();
    sign(key, given).verify_slice(&expected).is_ok()
}

/// The cookie value: `<expiry ms>.<hex HMAC of the expiry>`.
fn make_cookie(password: &str, expires_ms: u64) -> String {
    let exp = expires_ms.to_string();
    let tag = sign(&cookie_key(password), &exp).finalize().into_bytes();
    format!("{exp}.{}", hex(&tag))
}

fn cookie_valid(password: &str, value: &str, now_ms: u64) -> bool {
    let Some((exp, tag)) = value.split_once('.') else {
        return false;
    };
    let (Ok(expires), Some(tag)) = (exp.parse::<u64>(), unhex(tag)) else {
        return false;
    };
    expires > now_ms && sign(&cookie_key(password), exp).verify_slice(&tag).is_ok()
}

fn site_password(env: &Env) -> Option<String> {
    env.secret("SITE_PASSWORD")
        .ok()
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn request_cookie(req: &Request, name: &str) -> Option<String> {
    let header = req.headers().get("Cookie").ok()??;
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

fn authed(req: &Request, password: &str) -> bool {
    request_cookie(req, COOKIE).is_some_and(|v| cookie_valid(password, &v, now() as u64))
}

async fn login(mut req: Request, env: &Env, password: &str) -> Result<Response> {
    // At most 5 tries a minute per address, counted in one LoginLimiter.
    let ip = req
        .headers()
        .get("CF-Connecting-IP")?
        .unwrap_or_else(|| "local".into());
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_body(Some(ip.into()));
    let check = Request::new_with_init("https://limiter/try", &init)?;
    let limiter = env
        .durable_object("LIMITER")?
        .id_from_name("login")?
        .get_stub()?;
    if limiter.fetch_with_request(check).await?.status_code() != 200 {
        return json_error(429, "too many tries; wait a minute");
    }
    let body: Login = match serde_json::from_str(&req.text().await?) {
        Ok(b) => b,
        Err(_) => return json_error(400, "bad request"),
    };
    if !password_matches(&body.password, password) {
        return json_error(401, "wrong password");
    }
    let max_age = COOKIE_DAYS * 24 * 3600;
    let value = make_cookie(password, now() as u64 + max_age * 1000);
    let secure = if req.url()?.scheme() == "https" {
        "; Secure"
    } else {
        ""
    };
    let mut res = Response::from_json(&serde_json::json!({ "ok": true }))?;
    res.headers_mut().set(
        "Set-Cookie",
        &format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"),
    )?;
    Ok(res)
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    // Fail closed: without a password nobody gets in.
    let Some(password) = site_password(&env) else {
        return json_error(503, "the server has no SITE_PASSWORD set");
    };
    if req.method() == Method::Post && req.path() == "/api/login" {
        return login(req, &env, &password).await;
    }
    if !authed(&req, &password) {
        return json_error(401, "log in first");
    }
    games(req, env).await
}

/// A game code from a path segment, if it looks like one.
fn parse_code(s: &str) -> Option<String> {
    let code = s.to_ascii_uppercase();
    (code.len() == 6 && code.chars().all(|c| c.is_ascii_alphanumeric())).then_some(code)
}

async fn games(mut req: Request, env: Env) -> Result<Response> {
    let path = req.path();
    if path == "/api/feedback" || path.starts_with("/api/feedback/") {
        return feedback::route(req, &env).await;
    }
    if let Some(code) = path.strip_prefix("/api/online/games/") {
        let Some(code) = parse_code(code) else {
            return json_error(404, "no such game");
        };
        let ask = Request::new("https://room/exists", Method::Get)?;
        return room(&env, &code)?.fetch_with_request(ask).await;
    }
    if req.method() == Method::Post && path == "/api/online/games" {
        let body: NewGame = match req.json().await {
            Ok(b) => b,
            Err(_) => return json_error(400, "bad request"),
        };
        if let Err(e) = check_seats(&body.seats) {
            return json_error(400, &e);
        }
        let code = game_code();
        let claims = vec![None; body.seats.len()];
        if create_room(&env, &code, body.seats, claims, true, Vec::new()).await.is_err() {
            return json_error(500, "couldn't create the game");
        }
        return Response::from_json(&serde_json::json!({ "code": code }));
    }
    if let Some(code) = path.strip_prefix("/ws/") {
        let Some(code) = parse_code(code) else {
            return json_error(404, "no such game");
        };
        return room(&env, &code)?.fetch_with_request(req).await;
    }
    json_error(404, "not found")
}

fn room(env: &Env, code: &str) -> Result<Stub> {
    env.durable_object("GAMES")?.id_from_name(code)?.get_stub()
}

/// Sets up the Durable Object of a new game, in its waiting room.
async fn create_room(
    env: &Env,
    code: &str,
    seats: Vec<String>,
    claims: Vec<Option<Claim>>,
    shuffle: bool,
    house_rules: Vec<String>,
) -> Result<()> {
    let init = Init {
        meta: Meta {
            seats,
            // 52 bits: seeds pass through JavaScript numbers (JSON, storage).
            seed: u64::from_str_radix(&random_hex()[..13], 16).unwrap_or(1),
            code: code.to_string(),
            started: now(),
            lobby: true,
            shuffle,
            house_rules,
        },
        claims,
    };
    let mut req = RequestInit::new();
    req.with_method(Method::Post)
        .with_body(Some(serde_json::to_string(&init)?.into()));
    let req = Request::new_with_init("https://room/init", &req)?;
    let res = room(env, code)?.fetch_with_request(req).await?;
    if res.status_code() != 200 {
        return Err(Error::RustError("the game's object refused".into()));
    }
    Ok(())
}

fn json_error(status: u16, message: &str) -> Result<Response> {
    Ok(Response::from_json(&serde_json::json!({ "error": message }))?.with_status(status))
}

fn check_seats(seats: &[String]) -> std::result::Result<(), String> {
    check_seat_count(seats.len())?;
    if let Some(k) = seats
        .iter()
        .find(|k| *k != HUMAN && !BOT_KINDS.contains(&k.as_str()))
    {
        return Err(format!("seat kind {k} isn't available online"));
    }
    if !seats.iter().any(|k| k == HUMAN) {
        return Err("an online game needs a human seat".into());
    }
    Ok(())
}

fn check_seat_count(n: usize) -> std::result::Result<(), String> {
    let config = GameConfig::embedded();
    if !config.rules.starting_positions.contains_key(&n) {
        return Err(format!("{n} players isn't supported"));
    }
    Ok(())
}

fn new_game(meta: &Meta) -> Result<Game> {
    let config = GameConfig::embedded()
        .with_house_rules(&meta.house_rules)
        .map_err(|e| Error::RustError(e.to_string()))?;
    Game::new(Arc::new(config), meta.seats.len(), meta.seed)
        .map_err(|e| Error::RustError(e.to_string()))
}

/// The game in memory, rebuilt from storage after the object wakes.
struct Loaded {
    meta: Meta,
    game: Game,
    claims: Vec<Option<Claim>>,
    stand_in: Vec<bool>,
    /// Finished and written to D1; storage is cleared. Everyone watches.
    archived: bool,
    /// The next game, once someone has asked to play again.
    again: Option<Again>,
}

/// One finished game as D1 returns it (lists are JSON text).
#[derive(Deserialize)]
struct ArchivedRow {
    seats: String,
    names: String,
    seed: f64,
    history: String,
    house_rules: String,
    started_at: f64,
}

enum SeatEdit {
    Add,
    Set(usize, String),
    Remove(usize),
}

impl Loaded {
    /// Whether the seat's moves come from the bot runner.
    fn bot_plays(&self, seat: usize) -> bool {
        self.meta.seats[seat] != HUMAN || self.stand_in[seat]
    }

    /// What a browser holding `seat` is told about itself.
    fn you(&self, seat: Option<usize>) -> You {
        You {
            seat,
            token: seat.and_then(|s| self.claims[s].as_ref().map(|c| c.token.clone())),
        }
    }

    /// Who runs the waiting room: the connected player seated longest.
    fn host(&self, connected: &[bool]) -> Option<usize> {
        self.claims
            .iter()
            .enumerate()
            .filter(|&(i, _)| connected[i])
            .filter_map(|(i, c)| c.as_ref().map(|c| (i, c.since)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// The seat a browser's stored token holds.
    fn held_seat(&self, token: Option<&str>) -> Option<usize> {
        // Games archived before tokens were kept have empty ones.
        let token = token.filter(|t| !t.is_empty())?;
        self.claims
            .iter()
            .position(|c| c.as_ref().is_some_and(|c| c.token == token))
    }

    /// The seat kinds as played: a seat nobody ever took was a bot's.
    fn played_seats(&self) -> Vec<String> {
        self.meta
            .seats
            .iter()
            .zip(&self.claims)
            .map(|(k, c)| match c {
                None if k == HUMAN => BOT_KINDS[0].to_string(),
                _ => k.clone(),
            })
            .collect()
    }

    /// Claims for the same group's next game's waiting room. Everyone keeps
    /// their seat (until it starts, if it shuffles) and token; `asker` counts as seated longest, which makes them the host.
    fn next_claims(&self, asker: usize, now: f64) -> Vec<Option<Claim>> {
        self.claims
            .iter()
            .enumerate()
            .map(|(i, c)| {
                c.clone().map(|c| Claim {
                    since: if i == asker { now } else { now + 1.0 + i as f64 },
                    ..c
                })
            })
            .collect()
    }

    /// Puts everyone, bots included, in a random seat. Returns the new seat
    /// of each old one. Seat tokens move along with their players.
    fn shuffle_seats(&mut self) -> Vec<usize> {
        let order = seat_order(self.meta.seats.len(), self.meta.seed);
        self.meta.seats = order.iter().map(|&s| self.meta.seats[s].clone()).collect();
        self.claims = order.iter().map(|&s| self.claims[s].clone()).collect();
        self.stand_in = order.iter().map(|&s| self.stand_in[s]).collect();
        let mut moved = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            moved[old] = new;
        }
        moved
    }

    /// Applies a host's change to the waiting room's seats.
    fn edit_seats(&mut self, edit: SeatEdit, connected: &[bool]) -> std::result::Result<(), String> {
        let n = self.meta.seats.len();
        match edit {
            SeatEdit::Add => {
                check_seat_count(n + 1)?;
                self.meta.seats.push(HUMAN.into());
                self.claims.push(None);
                self.stand_in.push(false);
            }
            SeatEdit::Set(s, _) | SeatEdit::Remove(s) if s >= n => {
                return Err("no such seat".into());
            }
            SeatEdit::Set(s, _) | SeatEdit::Remove(s) if connected[s] => {
                return Err("someone is sitting there".into());
            }
            SeatEdit::Set(s, kind) => {
                if kind != HUMAN && !BOT_KINDS.contains(&kind.as_str()) {
                    return Err(format!("seat kind {kind} isn't available online"));
                }
                self.meta.seats[s] = kind;
                self.claims[s] = None;
            }
            SeatEdit::Remove(s) => {
                check_seat_count(n - 1)?;
                self.meta.seats.remove(s);
                self.claims.remove(s);
                self.stand_in.remove(s);
            }
        }
        Ok(())
    }
}

#[durable_object]
pub struct GameRoom {
    state: State,
    env: Env,
    loaded: RefCell<Option<Loaded>>,
    /// How long the seat to act may sit empty before a bot plays it.
    stand_in_ms: i64,
    /// Setting up the next game right now, so two askers don't get two.
    making_again: Cell<bool>,
}

impl DurableObject for GameRoom {
    fn new(state: State, env: Env) -> Self {
        let secs = env
            .var("STANDIN_SECONDS")
            .ok()
            .and_then(|v| v.to_string().parse::<i64>().ok())
            .unwrap_or(120);
        GameRoom {
            state,
            env,
            loaded: RefCell::new(None),
            stand_in_ms: secs.max(1) * 1000,
            making_again: Cell::new(false),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        if !self.load().await? {
            return Response::ok("gone");
        }
        if let Some(p) = self.waiting_seat(None) {
            let stand_in = {
                let mut guard = self.loaded.borrow_mut();
                let l = guard.as_mut().expect("loaded");
                l.stand_in[p] = true;
                l.stand_in.clone()
            };
            self.state.storage().put("stand_in", &stand_in).await?;
            self.broadcast_seats(None)?;
        }
        Response::ok("ok")
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        if req.path() == "/exists" {
            return if self.load().await? {
                Response::from_json(&serde_json::json!({ "ok": true }))
            } else {
                json_error(404, "no such game")
            };
        }
        if req.path() == "/init" {
            let Init { meta, claims } = serde_json::from_str(&req.text().await?)?;
            let storage = self.state.storage();
            if storage.get::<Meta>("meta").await?.is_none() {
                storage.put("claims", &claims).await?;
                storage.put("meta", &meta).await?;
            }
            return Response::ok("ok");
        }
        if req.headers().get("Upgrade")?.as_deref() != Some("websocket") {
            return json_error(426, "expected a WebSocket");
        }
        if !self.load().await? {
            return json_error(404, "no such game");
        }
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.serialize_attachment(Attachment {
            seat: None,
            joined: now(),
            ready: false,
        })?;
        Response::from_websocket(pair.client)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let WebSocketIncomingMessage::String(text) = message else {
            return send(&ws, &error("expected text"));
        };
        if !self.load().await? {
            return send(&ws, &error("no such game"));
        }
        match serde_json::from_str::<ClientMsg>(&text) {
            Ok(ClientMsg::Join { name, seat, token }) => self.join(&ws, name, seat, token).await,
            Ok(ClientMsg::Action { index, action, bot }) => {
                self.action(&ws, index, action, bot).await
            }
            Ok(ClientMsg::Stand {}) => self.stand(&ws).await,
            Ok(ClientMsg::AddSeat {}) => self.edit_seats(&ws, SeatEdit::Add).await,
            Ok(ClientMsg::SetSeat { seat, kind }) => {
                self.edit_seats(&ws, SeatEdit::Set(seat, kind)).await
            }
            Ok(ClientMsg::RemoveSeat { seat }) => {
                self.edit_seats(&ws, SeatEdit::Remove(seat)).await
            }
            Ok(ClientMsg::SetShuffle { on }) => self.set_shuffle(&ws, on).await,
            Ok(ClientMsg::SetHouseRule { id, on }) => self.set_house_rule(&ws, id, on).await,
            Ok(ClientMsg::Start {}) => self.start(&ws).await,
            Ok(ClientMsg::Again {}) => self.again(&ws).await,
            Err(e) => send(&ws, &error(&format!("bad message: {e}"))),
        }
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        self.closed(&ws).await
    }

    async fn websocket_error(&self, ws: WebSocket, _error: Error) -> Result<()> {
        self.closed(&ws).await
    }
}

fn error(message: &str) -> ServerMsg<'static> {
    ServerMsg::Error {
        message: message.to_string(),
    }
}

fn send(ws: &WebSocket, msg: &ServerMsg) -> Result<()> {
    ws.send_with_str(serde_json::to_string(msg)?)
}

fn attachment(ws: &WebSocket) -> Attachment {
    ws.deserialize_attachment()
        .ok()
        .flatten()
        .unwrap_or(Attachment {
            seat: None,
            joined: f64::MAX,
            ready: false,
        })
}

impl GameRoom {
    async fn closed(&self, ws: &WebSocket) -> Result<()> {
        // The closing socket may still be listed; mark it gone first.
        ws.serialize_attachment(Attachment {
            seat: None,
            joined: f64::MAX,
            ready: false,
        })?;
        if self.load().await? {
            self.broadcast_seats(Some(ws))?;
            self.update_alarm(Some(ws)).await?;
        }
        Ok(())
    }

    /// Which seats have a connected socket.
    fn connected(&self, n: usize, skip: Option<&WebSocket>) -> Vec<bool> {
        let mut connected = vec![false; n];
        for w in self.state.get_websockets() {
            if skip.is_some_and(|s| s == &w) {
                continue;
            }
            if let Some(s) = attachment(&w).seat {
                connected[s] = true;
            }
        }
        connected
    }

    /// The seat to act, if it's a human seat with nobody connected and no
    /// bot standing in yet.
    fn waiting_seat(&self, skip: Option<&WebSocket>) -> Option<usize> {
        let guard = self.loaded.borrow();
        let l = guard.as_ref().filter(|l| !l.meta.lobby)?;
        let p = l.game.current_player()?.0;
        let connected = self.connected(l.meta.seats.len(), skip);
        (!l.bot_plays(p) && !connected[p]).then_some(p)
    }

    /// Starts the stand-in countdown when the seat to act sits empty, and
    /// cancels it otherwise, so an old countdown never fires early.
    async fn update_alarm(&self, skip: Option<&WebSocket>) -> Result<()> {
        if self.loaded.borrow().as_ref().is_none_or(|l| l.archived) {
            return Ok(());
        }
        let storage = self.state.storage();
        if self.waiting_seat(skip).is_some() {
            if storage.get_alarm().await?.is_none() {
                storage.set_alarm(self.stand_in_ms).await?;
            }
        } else {
            storage.delete_alarm().await?;
        }
        Ok(())
    }

    /// Loads the game into memory if it isn't there. False if this object
    /// was never set up (an unknown code).
    async fn load(&self) -> Result<bool> {
        if self.loaded.borrow().is_some() {
            return Ok(true);
        }
        let storage = self.state.storage();
        let Some(meta) = storage.get::<Meta>("meta").await? else {
            // A finished game lives in D1; storage keeps only its code.
            return match storage.get::<String>("archived").await? {
                Some(code) => self.load_archived(&code).await,
                None => Ok(false),
            };
        };
        let claims: Vec<Option<Claim>> = storage
            .get("claims")
            .await?
            .unwrap_or_else(|| vec![None; meta.seats.len()]);
        let stand_in: Vec<bool> = storage
            .get("stand_in")
            .await?
            .unwrap_or_else(|| vec![false; meta.seats.len()]);
        // Moves are stored one per key, h0000000, h0000001, ... in order.
        let moves = storage
            .list_with_options(ListOptions::new().prefix("h"))
            .await?;
        let mut game = new_game(&meta)?;
        for value in moves.values() {
            let action: Action = serde_wasm_bindgen::from_value(value?)?;
            game.apply_saved(action)
                .map_err(|e| Error::RustError(format!("stored move is illegal: {}", e.reason)))?;
        }
        let over = game.is_over();
        let again = storage.get("again").await?;
        self.install(Loaded {
            meta,
            game,
            claims,
            stand_in,
            archived: false,
            again,
        });
        if over {
            // A finished game whose archive write failed earlier: retry.
            self.archive().await;
        }
        Ok(true)
    }

    /// Keeps `l` unless another event loaded the game while this one awaited.
    fn install(&self, l: Loaded) {
        let mut slot = self.loaded.borrow_mut();
        if slot.is_none() {
            *slot = Some(l);
        }
    }

    async fn load_archived(&self, code: &str) -> Result<bool> {
        let db = self.env.d1("DB")?;
        let row: Option<ArchivedRow> = db
            .prepare("SELECT seats, names, seed, history, house_rules, started_at FROM games WHERE code = ?")
            .bind(&[JsValue::from_str(code)])?
            .first(None)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let storage = self.state.storage();
        let storage_shuffle = storage.get("shuffle").await?.unwrap_or(true);
        let seats: Vec<String> = serde_json::from_str(&row.seats)?;
        let names: Vec<String> = serde_json::from_str(&row.names)?;
        let history: Vec<Action> = serde_json::from_str(&row.history)?;
        let house_rules: Vec<String> = serde_json::from_str(&row.house_rules)?;
        let meta = Meta {
            lobby: false,
            shuffle: storage_shuffle,
            seats,
            seed: row.seed as u64,
            code: code.to_string(),
            started: row.started_at,
            house_rules,
        };
        let mut game = new_game(&meta)?;
        for action in history {
            game.apply_saved(action)
                .map_err(|e| Error::RustError(format!("archived move is illegal: {}", e.reason)))?;
        }
        let n = meta.seats.len();
        // Kept so its players can go on to another game together. Games
        // archived before that have only the names.
        let claims = storage.get("claims").await?.unwrap_or_else(|| {
            names
                .into_iter()
                .map(|name| {
                    (!name.is_empty()).then(|| Claim {
                        since: 0.0,
                        name,
                        token: String::new(),
                    })
                })
                .collect()
        });
        let again = storage.get("again").await?;
        self.install(Loaded {
            meta,
            game,
            claims,
            stand_in: vec![false; n],
            archived: true,
            again,
        });
        Ok(true)
    }

    /// Writes a finished game to D1, then clears this object's storage but
    /// for its code and who sat where. If the write fails, storage stays and `load` retries.
    async fn archive(&self) {
        if let Err(e) = self.try_archive().await {
            console_error!("archiving failed, will retry: {e}");
        }
    }

    async fn try_archive(&self) -> Result<()> {
        let (values, code, claims, shuffle) = {
            let guard = self.loaded.borrow();
            let Some(l) = guard.as_ref() else {
                return Ok(());
            };
            if l.archived || !l.game.is_over() {
                return Ok(());
            }
            let code = l.meta.code.clone();
            if code.is_empty() {
                return Err(Error::RustError(
                    "game has no code (made before archiving existed)".into(),
                ));
            }
            let scores: Vec<u32> = l.game.players().iter().map(|p| p.best_score).collect();
            let ranking: Vec<usize> = l.game.ranking().iter().map(|p| p.0).collect();
            let values = vec![
                JsValue::from_str(&code),
                JsValue::from_f64(l.meta.started),
                JsValue::from_f64(now()),
                JsValue::from_f64(l.meta.seed as f64),
                JsValue::from_str(&serde_json::to_string(&l.played_seats())?),
                JsValue::from_str(&serde_json::to_string(&Self::names(l))?),
                JsValue::from_str(&serde_json::to_string(&scores)?),
                JsValue::from_str(&serde_json::to_string(&ranking)?),
                JsValue::from_f64(l.game.history().len() as f64),
                JsValue::from_str(&serde_json::to_string(l.game.history())?),
                JsValue::from_str(&serde_json::to_string(&l.meta.house_rules)?),
            ];
            (values, code, l.claims.clone(), l.meta.shuffle)
        };
        self.env
            .d1("DB")?
            .prepare(
                "INSERT OR REPLACE INTO games \
                 (code, started_at, ended_at, seed, seats, names, scores, ranking, moves, history, house_rules) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&values)?
            .run()
            .await?;
        let storage = self.state.storage();
        storage.delete_alarm().await?;
        storage.delete_all().await?;
        storage.put("archived", &code).await?;
        storage.put("claims", &claims).await?;
        storage.put("shuffle", shuffle).await?;
        let again = {
            let mut guard = self.loaded.borrow_mut();
            guard.as_mut().and_then(|l| {
                l.archived = true;
                l.again.clone()
            })
        };
        if let Some(again) = again {
            storage.put("again", &again).await?;
        }
        Ok(())
    }

    fn names(l: &Loaded) -> Vec<String> {
        l.claims
            .iter()
            .map(|c| c.as_ref().map(|c| c.name.clone()).unwrap_or_default())
            .collect()
    }

    async fn join(
        &self,
        ws: &WebSocket,
        name: String,
        seat: Option<usize>,
        token: Option<String>,
    ) -> Result<()> {
        let name: String = name.trim().chars().take(24).collect();
        let n = self
            .loaded
            .borrow()
            .as_ref()
            .expect("loaded")
            .meta
            .seats
            .len();
        if let (Some(from), Some(to)) = (attachment(ws).seat, seat)
            && self.in_lobby()
        {
            return self.change_seat(ws, from, to, name).await;
        }
        // A seat can be taken over while nobody holds it (this socket aside).
        let connected = self.connected(n, Some(ws));
        let (you, claims, stand_in) = {
            let mut guard = self.loaded.borrow_mut();
            let l = guard.as_mut().expect("loaded");
            // A stored token gets its seat back.
            let you = if let Some(s) = l.held_seat(token.as_deref()) {
                You {
                    seat: Some(s),
                    token: token.clone(),
                }
            } else if l.archived {
                // A finished, archived game: everyone else watches.
                You {
                    seat: None,
                    token: None,
                }
            } else if let Some(s) = seat {
                if s >= n || l.meta.seats[s] != HUMAN {
                    return send(ws, &error("that seat isn't a human seat"));
                }
                if connected[s] {
                    return send(ws, &error("that seat is taken"));
                }
                // A new token: whoever held this seat before loses it.
                let token = random_hex();
                let name = match (&l.claims[s], name.is_empty()) {
                    (_, false) => name,
                    (Some(old), true) => old.name.clone(),
                    (None, true) => format!("P{}", s + 1),
                };
                l.claims[s] = Some(Claim {
                    name,
                    token: token.clone(),
                    since: now(),
                });
                You {
                    seat: Some(s),
                    token: Some(token),
                }
            } else {
                You {
                    seat: None,
                    token: None,
                }
            };
            // Its player is back: the bot stands down.
            let mut stand_in = None;
            if let Some(s) = you.seat.filter(|&s| l.stand_in[s]) {
                l.stand_in[s] = false;
                stand_in = Some(l.stand_in.clone());
            }
            (you, l.claims.clone(), stand_in)
        };
        if you.token.is_some() && token.as_deref() != you.token.as_deref() {
            self.state.storage().put("claims", &claims).await?;
        }
        if let Some(stand_in) = stand_in {
            self.state.storage().put("stand_in", &stand_in).await?;
        }
        let mut att = attachment(ws);
        att.seat = you.seat;
        att.ready = true;
        ws.serialize_attachment(&att)?;
        if !self.in_lobby() {
            let guard = self.loaded.borrow();
            let l = guard.as_ref().expect("loaded");
            send(
                ws,
                &ServerMsg::Hello {
                    seats: &l.meta.seats,
                    seed: l.meta.seed,
                    history: l.game.history(),
                    house_rules: &l.meta.house_rules,
                    names: Self::names(l),
                    you,
                    again: l.again.as_ref(),
                },
            )?;
        }
        self.broadcast_seats(None)?;
        self.update_alarm(None).await
    }

    fn in_lobby(&self) -> bool {
        self.loaded.borrow().as_ref().is_some_and(|l| l.meta.lobby)
    }

    /// Stores the waiting room and shows it to everyone.
    async fn save_lobby(&self) -> Result<()> {
        let (meta, claims) = {
            let guard = self.loaded.borrow();
            let l = guard.as_ref().expect("loaded");
            (l.meta.clone(), l.claims.clone())
        };
        let storage = self.state.storage();
        storage.put("meta", &meta).await?;
        storage.put("claims", &claims).await?;
        self.broadcast_seats(None)
    }

    /// Renumbers the seat each socket holds.
    fn reseat(&self, f: impl Fn(usize) -> Option<usize>) -> Result<()> {
        for w in self.state.get_websockets() {
            let mut a = attachment(&w);
            if let Some(s) = a.seat {
                a.seat = f(s);
                w.serialize_attachment(&a)?;
            }
        }
        Ok(())
    }

    /// Moves a seated player to another seat in the waiting room.
    async fn change_seat(
        &self,
        ws: &WebSocket,
        from: usize,
        to: usize,
        name: String,
    ) -> Result<()> {
        {
            let mut guard = self.loaded.borrow_mut();
            let l = guard.as_mut().expect("loaded");
            let open = l.meta.seats.get(to).is_some_and(|k| k == HUMAN) && l.claims[to].is_none();
            if from != to && !open {
                return send(ws, &error("that seat isn't open"));
            }
            let mut claim = l.claims[from].take();
            if let Some(c) = claim.as_mut().filter(|_| !name.is_empty()) {
                c.name = name;
            }
            l.claims[to] = claim;
        }
        self.reseat(|s| Some(if s == from { to } else { s }))?;
        self.save_lobby().await
    }

    async fn stand(&self, ws: &WebSocket) -> Result<()> {
        let Some(seat) = attachment(ws).seat else {
            return Ok(());
        };
        if !self.in_lobby() {
            return send(ws, &error("the game has started"));
        }
        if let Some(l) = self.loaded.borrow_mut().as_mut() {
            l.claims[seat] = None;
        }
        self.reseat(|s| (s != seat).then_some(s))?;
        self.save_lobby().await
    }

    /// Why this socket can't run the waiting room, if it can't.
    fn host_error(&self, ws: &WebSocket) -> Option<&'static str> {
        let guard = self.loaded.borrow();
        let l = guard.as_ref().expect("loaded");
        if !l.meta.lobby {
            return Some("the game has started");
        }
        let host = l.host(&self.connected(l.meta.seats.len(), None));
        (host.is_none() || attachment(ws).seat != host).then_some("only the host can do that")
    }

    async fn edit_seats(&self, ws: &WebSocket, edit: SeatEdit) -> Result<()> {
        if let Some(e) = self.host_error(ws) {
            return send(ws, &error(e));
        }
        let removed = match edit {
            SeatEdit::Remove(s) => Some(s),
            _ => None,
        };
        let result = {
            let mut guard = self.loaded.borrow_mut();
            let l = guard.as_mut().expect("loaded");
            let connected = self.connected(l.meta.seats.len(), None);
            l.edit_seats(edit, &connected)
        };
        if let Err(e) = result {
            return send(ws, &error(&e));
        }
        if let Some(r) = removed {
            self.reseat(|s| Some(if s > r { s - 1 } else { s }))?;
        }
        self.save_lobby().await
    }

    async fn set_shuffle(&self, ws: &WebSocket, on: bool) -> Result<()> {
        if let Some(e) = self.host_error(ws) {
            return send(ws, &error(e));
        }
        if let Some(l) = self.loaded.borrow_mut().as_mut() {
            l.meta.shuffle = on;
        }
        self.save_lobby().await
    }

    async fn set_house_rule(&self, ws: &WebSocket, id: String, on: bool) -> Result<()> {
        if let Some(e) = self.host_error(ws) {
            return send(ws, &error(e));
        }
        if !GameConfig::embedded().rules.house_rules.iter().any(|h| h.id == id) {
            return send(ws, &error("no such house rule"));
        }
        if let Some(l) = self.loaded.borrow_mut().as_mut() {
            l.meta.house_rules.retain(|h| *h != id);
            if on {
                l.meta.house_rules.push(id);
            }
        }
        self.save_lobby().await
    }

    async fn start(&self, ws: &WebSocket) -> Result<()> {
        if let Some(e) = self.host_error(ws) {
            return send(ws, &error(e));
        }
        let (meta, claims, stand_in) = {
            let mut guard = self.loaded.borrow_mut();
            let l = guard.as_mut().expect("loaded");
            // The seat count may have changed since the game was set up.
            l.game = new_game(&l.meta)?;
            if l.meta.shuffle {
                let moved = l.shuffle_seats();
                self.reseat(|s| Some(moved[s]))?;
            }
            let connected = self.connected(l.meta.seats.len(), None);
            l.meta.lobby = false;
            l.meta.started = now();
            l.stand_in = l
                .meta
                .seats
                .iter()
                .zip(&l.claims)
                .zip(&connected)
                .map(|((k, c), here)| k == HUMAN && (c.is_none() || !here))
                .collect();
            (l.meta.clone(), l.claims.clone(), l.stand_in.clone())
        };
        // One write: seats and claims must never be stored out of step.
        self.state
            .storage()
            .put_multiple(Started {
                meta: &meta,
                claims: &claims,
                stand_in: &stand_in,
            })
            .await?;
        {
            let guard = self.loaded.borrow();
            let l = guard.as_ref().expect("loaded");
            for w in self.state.get_websockets() {
                let a = attachment(&w);
                if a.ready {
                    let hello = ServerMsg::Hello {
                        seats: &l.meta.seats,
                        seed: l.meta.seed,
                        history: l.game.history(),
                        house_rules: &l.meta.house_rules,
                        names: Self::names(l),
                        you: l.you(a.seat),
                        again: None,
                    };
                    let _ = send(&w, &hello);
                }
            }
        }
        self.broadcast_seats(None)?;
        self.update_alarm(None).await
    }

    /// Opens a waiting room for the same group's next game and tells
    /// everyone here. Later askers are sent to the same one.
    async fn again(&self, ws: &WebSocket) -> Result<()> {
        let Some(seat) = attachment(ws).seat else {
            return send(ws, &error("only its players can start the next game"));
        };
        let (seats, claims, shuffle, house_rules, name) = {
            let guard = self.loaded.borrow();
            let l = guard.as_ref().expect("loaded");
            if let Some(again) = &l.again {
                return send(ws, &ServerMsg::Again(again));
            }
            if !l.game.is_over() {
                return send(ws, &error("the game isn't over"));
            }
            let name = l.claims[seat].as_ref().map(|c| c.name.clone());
            (
                l.played_seats(),
                l.next_claims(seat, now()),
                l.meta.shuffle,
                l.meta.house_rules.clone(),
                name.unwrap_or_default(),
            )
        };
        // Another player asked a moment ago: the broadcast below answers both.
        if self.making_again.replace(true) {
            return Ok(());
        }
        let again = Again {
            code: game_code(),
            name,
        };
        let made = create_room(&self.env, &again.code, seats, claims, shuffle, house_rules).await;
        self.making_again.set(false);
        if let Err(e) = made {
            console_error!("couldn't set up the next game: {e}");
            return send(ws, &error("couldn't set up the next game; try again"));
        }
        if let Some(l) = self.loaded.borrow_mut().as_mut() {
            l.again = Some(again.clone());
        }
        self.state.storage().put("again", &again).await?;
        for w in self.state.get_websockets() {
            let _ = send(&w, &ServerMsg::Again(&again));
        }
        Ok(())
    }

    fn broadcast_lobby(&self, skip: Option<&WebSocket>) -> Result<()> {
        let guard = self.loaded.borrow();
        let l = guard.as_ref().expect("loaded");
        let connected = self.connected(l.meta.seats.len(), skip);
        for w in self.state.get_websockets() {
            let a = attachment(&w);
            if !a.ready || skip.is_some_and(|s| s == &w) {
                continue;
            }
            let msg = ServerMsg::Lobby {
                seats: &l.meta.seats,
                names: Self::names(l),
                connected: connected.clone(),
                host: l.host(&connected),
                shuffle: l.meta.shuffle,
                house_rules: &l.meta.house_rules,
                you: l.you(a.seat),
            };
            let _ = send(&w, &msg);
        }
        Ok(())
    }

    /// The socket that plays the bots: the earliest joined one with a seat.
    fn bot_runner(&self, skip: Option<&WebSocket>) -> Option<(WebSocket, usize)> {
        self.state
            .get_websockets()
            .into_iter()
            .filter(|w| skip.is_none_or(|s| s != w))
            .filter_map(|w| {
                let a = attachment(&w);
                a.seat.map(|seat| (w, seat, a.joined))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(w, seat, _)| (w, seat))
    }

    fn broadcast_seats(&self, skip: Option<&WebSocket>) -> Result<()> {
        if self.in_lobby() {
            return self.broadcast_lobby(skip);
        }
        let sockets: Vec<WebSocket> = self
            .state
            .get_websockets()
            .into_iter()
            .filter(|w| skip.is_none_or(|s| s != w))
            .collect();
        let msg = {
            let guard = self.loaded.borrow();
            let l = guard.as_ref().expect("loaded");
            ServerMsg::Seats {
                names: Self::names(l),
                connected: self.connected(l.meta.seats.len(), skip),
                bot_runner: self.bot_runner(skip).map(|(_, seat)| seat),
                stand_in: l.stand_in.clone(),
            }
        };
        let text = serde_json::to_string(&msg)?;
        for w in &sockets {
            // A socket that just went away can't be sent to; skip it.
            let _ = w.send_with_str(&text);
        }
        Ok(())
    }

    async fn action(
        &self,
        ws: &WebSocket,
        index: usize,
        action: Action,
        bot: bool,
    ) -> Result<()> {
        let Some(seat) = attachment(ws).seat else {
            return send(ws, &error("join a seat to play"));
        };
        if self.in_lobby() {
            return send(ws, &error("the game hasn't started"));
        }
        let result = {
            let mut guard = self.loaded.borrow_mut();
            let l = guard.as_mut().expect("loaded");
            let len = l.game.history().len();
            let current = l.game.current_player();
            // Someone else sent this bot's move first, or its player is back.
            if bot && (index != len || current.is_none_or(|p| !l.bot_plays(p.0))) {
                return Ok(());
            }
            match current {
                _ if index != len => Err(format!(
                    "out of date: move {index} sent, the game is at move {len}"
                )),
                None => Err("the game is over".to_string()),
                Some(p) => {
                    // Any player's browser may move the bots, so a sleeping
                    // bot runner doesn't hold up the game.
                    if p.0 != seat && !l.bot_plays(p.0) {
                        Err("it isn't your turn".to_string())
                    } else {
                        l.game
                            .apply(action.clone())
                            .map(|_| len)
                            .map_err(|e| e.reason)
                    }
                }
            }
        };
        let index = match result {
            Ok(i) => i,
            Err(e) => return send(ws, &error(&e)),
        };
        // Broadcasts wait for this write to commit (output gate), so no
        // browser sees a move the object could lose.
        self.state
            .storage()
            .put(&format!("h{index:07}"), &action)
            .await?;
        let text = serde_json::to_string(&ServerMsg::Applied {
            index,
            action: &action,
        })?;
        for w in self.state.get_websockets() {
            let _ = w.send_with_str(&text);
        }
        self.update_alarm(None).await?;
        self.archive().await;
        Ok(())
    }
}

/// Counts login attempts per address, in memory. One instance serves every
/// login, so the count holds across the Worker's isolates. Losing it when
/// the object is evicted only resets the count.
#[durable_object]
pub struct LoginLimiter {
    tries: RefCell<HashMap<String, Vec<f64>>>,
}

const LOGIN_TRIES: usize = 5;
const LOGIN_WINDOW_MS: f64 = 60_000.0;

impl DurableObject for LoginLimiter {
    fn new(_state: State, _env: Env) -> Self {
        LoginLimiter {
            tries: RefCell::new(HashMap::new()),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let ip = req.text().await?;
        let t = now();
        let mut tries = self.tries.borrow_mut();
        tries.retain(|_, v| {
            v.retain(|&x| t - x < LOGIN_WINDOW_MS);
            !v.is_empty()
        });
        let mine = tries.entry(ip).or_default();
        if mine.len() >= LOGIN_TRIES {
            return json_error(429, "too many tries");
        }
        mine.push(t);
        Response::ok("ok")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lobby(seats: &[&str]) -> Loaded {
        let meta = Meta {
            seats: seats.iter().map(|s| s.to_string()).collect(),
            seed: 1,
            code: "ABC123".into(),
            started: 0.0,
            lobby: true,
            shuffle: true,
            house_rules: Vec::new(),
        };
        Loaded {
            game: new_game(&meta).unwrap(),
            claims: vec![None; meta.seats.len()],
            stand_in: vec![false; meta.seats.len()],
            meta,
            archived: false,
            again: None,
        }
    }

    fn claim(name: &str, since: f64) -> Option<Claim> {
        Some(Claim {
            name: name.into(),
            token: name.into(),
            since,
        })
    }

    #[test]
    fn host_edits_seats() {
        let mut l = lobby(&[HUMAN, HUMAN, HUMAN]);
        l.claims = vec![claim("Ann", 2.0), None, claim("Bo", 1.0)];
        assert_eq!(l.host(&[true, false, true]), Some(2), "seated longest");
        assert_eq!(l.host(&[true, false, false]), Some(0), "Bo is away");
        assert_eq!(l.host(&[false; 3]), None);

        let here = [true, false, true];
        assert!(l.edit_seats(SeatEdit::Remove(1), &here).is_err(), "3 is the fewest");
        l.edit_seats(SeatEdit::Add, &here).unwrap();
        l.edit_seats(SeatEdit::Add, &[true, false, true, false]).unwrap();
        let here = [true, false, true, false, false];
        assert!(l.edit_seats(SeatEdit::Add, &here).is_err(), "5 is the most");
        assert!(l.edit_seats(SeatEdit::Remove(0), &here).is_err(), "Ann is there");
        assert!(l.edit_seats(SeatEdit::Set(9, HUMAN.into()), &here).is_err());
        assert!(l.edit_seats(SeatEdit::Set(1, "nobody".into()), &here).is_err());
        l.edit_seats(SeatEdit::Set(3, BOT_KINDS[0].into()), &here).unwrap();
        l.edit_seats(SeatEdit::Remove(1), &here).unwrap();
        assert_eq!(l.meta.seats, [HUMAN, HUMAN, BOT_KINDS[0], HUMAN]);
        assert_eq!(l.claims[1].as_ref().unwrap().name, "Bo", "claims shift along");
        assert_eq!((l.claims.len(), l.stand_in.len()), (4, 4));
    }

    #[test]
    fn next_game_keeps_the_group() {
        let mut l = lobby(&[HUMAN, BOT_KINDS[0], HUMAN, HUMAN]);
        l.claims = vec![claim("Ann", 1.0), None, claim("Bo", 2.0), None];
        assert_eq!(
            l.played_seats(),
            [HUMAN, BOT_KINDS[0], HUMAN, BOT_KINDS[0]],
            "a seat nobody took stays a bot's"
        );
        let mut next = lobby(&[HUMAN, BOT_KINDS[0], HUMAN, BOT_KINDS[0]]);
        next.claims = l.next_claims(2, 50.0);
        assert_eq!(next.held_seat(Some("Ann")), Some(0), "same token, same seat");
        assert_eq!(next.held_seat(Some("Bo")), Some(2));
        assert_eq!(next.host(&[true, false, true, false]), Some(2), "Bo asked");
        assert_eq!(next.host(&[true, false, false, false]), Some(0));
    }

    #[test]
    fn shuffling_moves_players_with_their_seats() {
        let mut firsts = std::collections::HashSet::new();
        for seed in 0..50 {
            let mut l = lobby(&[HUMAN, BOT_KINDS[0], HUMAN, HUMAN]);
            l.meta.seed = seed;
            l.claims = vec![claim("Ann", 1.0), None, claim("Bo", 2.0), None];
            l.stand_in[3] = true;
            let moved = l.shuffle_seats();
            assert_eq!(l.held_seat(Some("Ann")), Some(moved[0]));
            assert_eq!(l.held_seat(Some("Bo")), Some(moved[2]));
            assert_eq!(l.meta.seats[moved[1]], BOT_KINDS[0]);
            assert_eq!(l.meta.seats.iter().filter(|k| *k == HUMAN).count(), 3);
            assert!(l.stand_in[moved[3]]);
            firsts.insert(moved.iter().position(|&s| s == 0));
        }
        assert_eq!(firsts.len(), 4, "anyone can go first");
    }

    #[test]
    fn empty_tokens_hold_no_seat() {
        let mut l = lobby(&[HUMAN, HUMAN, HUMAN]);
        l.claims[1] = Some(Claim {
            name: "Ann".into(),
            token: String::new(),
            since: 0.0,
        });
        assert_eq!(l.held_seat(Some("")), None);
        assert_eq!(l.held_seat(None), None);
    }

    #[test]
    fn games_from_before_the_waiting_room_are_already_playing() {
        let meta: Meta =
            serde_json::from_str(r#"{"seats":["human"],"seed":1,"code":"A","started":0}"#).unwrap();
        assert!(!meta.lobby && !meta.shuffle);
        let c: Claim = serde_json::from_str(r#"{"name":"Ann","token":"t"}"#).unwrap();
        assert_eq!(c.since, 0.0);
    }

    #[test]
    fn cookies() {
        let c = make_cookie("open sesame", 5_000);
        assert!(cookie_valid("open sesame", &c, 4_000));
        assert!(!cookie_valid("open sesame", &c, 6_000), "expired");
        assert!(!cookie_valid("new password", &c, 4_000), "password changed");
        let (exp, tag) = c.split_once('.').unwrap();
        assert!(
            !cookie_valid("open sesame", &format!("9{exp}.{tag}"), 4_000),
            "expiry edited"
        );
        assert!(!cookie_valid("open sesame", "garbage", 4_000));
        assert!(password_matches("open sesame", "open sesame"));
        assert!(!password_matches("open sesamE", "open sesame"));
    }
}
