//! The GUI's JSON API, running inside the browser.
//!
//! `static/app.js` normally `fetch`es `/api/...` from `impresario-web`. When
//! this module is loaded it calls [`Local::request`] instead, which runs the
//! same [`impresario_session::Api`] code, so no server is involved. Only the
//! live-input bot is built in, to keep the download small.

use impresario_engine::{Action, GameConfig};
use impresario_session::{Api, Bot, Online, SeatKind, Session};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

fn make_bot(kind: SeatKind, seed: u64) -> Option<Bot> {
    match kind {
        SeatKind::LiveInput => Some(Box::new(impresario_bot_live_input::LiveInputAgent::looking_ahead(
            seed,
        ))),
        _ => None,
    }
}

/// At most 53 bits, so the seed survives JavaScript numbers (the page
/// parses views and saves with `JSON.parse`).
fn fresh_seed() -> u64 {
    let r = (js_sys::Math::random() * (1u64 << 53) as f64) as u64;
    (r ^ js_sys::Date::now() as u64) & ((1 << 53) - 1)
}

/// One API instance holding every game played in this page.
#[wasm_bindgen]
pub struct Local {
    api: Api,
}

#[wasm_bindgen]
impl Local {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Local {
        let kinds = vec![SeatKind::Human, SeatKind::LiveInput];
        Local {
            api: Api::new(GameConfig::embedded(), kinds, make_bot, fresh_seed),
        }
    }

    /// Handles one request like the HTTP server would. Returns
    /// `{status, body}` where `body` is JSON text.
    pub fn request(&mut self, method: &str, path: &str, body: &str) -> Reply {
        let (status, body) = self.api.route(method, path, body);
        Reply { status, body }
    }
}

impl Default for Local {
    fn default() -> Self {
        Self::new()
    }
}

/// One online game as this browser sees it (see `web/online.js`). The
/// server decides the order of moves; this applies them as they arrive.
#[wasm_bindgen]
pub struct OnlineClient {
    id: String,
    session: Session,
    /// Human seats the server has a bot standing in for.
    stand_in: Vec<bool>,
    /// The stand-in bots, made the first time each one plays.
    stand_in_bots: Vec<Option<Bot>>,
}

#[wasm_bindgen]
impl OnlineClient {
    /// `seats` and `history` are JSON, `names` a JSON list of strings,
    /// `me` this browser's seat or -1 for a spectator.
    #[wasm_bindgen(constructor)]
    pub fn new(
        id: &str,
        seats: &str,
        seed: f64,
        history: &str,
        names: &str,
        me: i32,
        house_rules: &str,
    ) -> Result<OnlineClient, String> {
        let seats: Vec<SeatKind> = serde_json::from_str(seats).map_err(|e| e.to_string())?;
        let history: Vec<Action> = serde_json::from_str(history).map_err(|e| e.to_string())?;
        let names: Vec<String> = serde_json::from_str(names).map_err(|e| e.to_string())?;
        let house_rules: Vec<String> =
            serde_json::from_str(house_rules).map_err(|e| e.to_string())?;
        let config = GameConfig::embedded()
            .with_house_rules(&house_rules)
            .map_err(|e| e.to_string())?;
        let mut session = Session::replay(
            Arc::new(config),
            make_bot,
            seats,
            seed as u64,
            &history,
        )?;
        session.online = Some(Online {
            me: usize::try_from(me).ok(),
            names,
        });
        let n = session.seats.len();
        Ok(OnlineClient {
            id: id.to_string(),
            session,
            stand_in: vec![false; n],
            stand_in_bots: (0..n).map(|_| None).collect(),
        })
    }

    /// Moves applied so far; the next move's index.
    pub fn history_len(&self) -> usize {
        self.session.game.history().len()
    }

    /// The seat to act, or -1 when the game is over.
    pub fn current_player(&self) -> i32 {
        self.session
            .game
            .current_player()
            .map_or(-1, |p| p.0 as i32)
    }

    /// Whether the seat to act is played by a bot.
    pub fn bot_to_act(&self) -> bool {
        self.session
            .game
            .current_player()
            .is_some_and(|p| self.session.seats[p.0] != SeatKind::Human || self.stand_in[p.0])
    }

    /// Which human seats a bot is standing in for (JSON list of booleans).
    pub fn set_stand_ins(&mut self, stand_in: &str) -> Result<(), String> {
        let stand_in: Vec<bool> = serde_json::from_str(stand_in).map_err(|e| e.to_string())?;
        if stand_in.len() != self.stand_in.len() {
            return Err("wrong number of seats".into());
        }
        self.stand_in = stand_in;
        Ok(())
    }

    pub fn set_names(&mut self, names: &str) -> Result<(), String> {
        let names: Vec<String> = serde_json::from_str(names).map_err(|e| e.to_string())?;
        if let Some(o) = self.session.online.as_mut() {
            o.names = names;
        }
        Ok(())
    }

    /// Applies a move from the server. Returns the view after it, with a
    /// one-frame `trail`, as JSON.
    pub fn apply(&mut self, action: &str) -> Result<String, String> {
        let action: Action = serde_json::from_str(action).map_err(|e| e.to_string())?;
        Ok(self.session.apply_json(&self.id, action)?.to_string())
    }

    pub fn view(&self) -> String {
        self.session.view_json(&self.id).to_string()
    }

    /// `{seats, seed, history}` JSON.
    pub fn save(&self) -> String {
        serde_json::to_string(&self.session.saved()).expect("saves serialize")
    }

    /// The bot's move for the seat to act, as JSON, if a bot is to act.
    pub fn bot_action(&mut self) -> Option<String> {
        if !self.bot_to_act() {
            return None;
        }
        let p = self.session.game.current_player()?.0;
        let action = if self.session.seats[p] == SeatKind::Human {
            // Seeded like the seat's own bot would be (see make_bots).
            let seed = self.session.game.seed().wrapping_add(p as u64 + 1);
            let bot = self.stand_in_bots[p].get_or_insert_with(|| {
                make_bot(SeatKind::LiveInput, seed).expect("live-input is built in")
            });
            let legal = self.session.game.legal_actions();
            bot.choose_action(&self.session.game, &legal)
        } else {
            self.session.bot_action()?
        };
        Some(serde_json::to_string(&action).expect("actions serialize"))
    }
}

#[wasm_bindgen(getter_with_clone)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two browsers see the same game; only the seat to act gets moves,
    /// and the bot seat's move comes from `bot_action`.
    #[test]
    fn online_clients_agree() {
        let seats = r#"["human","human","live-input"]"#;
        let mut a = OnlineClient::new("g", seats, 11.0, "[]", r#"["Ann","Bo",""]"#, 0, "[]").unwrap();
        let mut b = OnlineClient::new("g", seats, 11.0, "[]", r#"["Ann","Bo",""]"#, 1, "[]").unwrap();
        for i in 0..400 {
            if i == 60 {
                // Bo's browser goes quiet: the server stands a bot in.
                a.set_stand_ins("[false,true,false]").unwrap();
                b.set_stand_ins("[false,true,false]").unwrap();
            }
            let cur = a.current_player();
            if cur < 0 {
                break;
            }
            let action = if a.bot_to_act() {
                a.bot_action().unwrap()
            } else {
                let mover = if cur == 0 { &a } else { &b };
                let v: serde_json::Value = serde_json::from_str(&mover.view()).unwrap();
                assert_eq!(v["human_to_act"], true);
                let other = if cur == 0 { &b } else { &a };
                let w: serde_json::Value = serde_json::from_str(&other.view()).unwrap();
                assert_eq!(w["human_to_act"], false, "only the seat to act gets moves");
                serde_json::to_string(&v["legal"][0]["action"]).unwrap()
            };
            a.apply(&action).unwrap();
            b.apply(&action).unwrap();
        }
        assert_eq!(a.save(), b.save());
        let v: serde_json::Value = serde_json::from_str(&a.view()).unwrap();
        assert_eq!(v["online"]["me"], 0);
        assert_eq!(v["online"]["names"][1], "Bo");
    }

    /// A full game of live-input bots through the API, the way the page
    /// drives it (native build; the same code runs in the browser).
    #[test]
    fn bot_game_through_the_api() {
        let mut api = Api::new(
            GameConfig::embedded(),
            vec![SeatKind::Human, SeatKind::LiveInput],
            make_bot,
            || 7,
        );
        let (status, body) = api.route(
            "POST",
            "/api/games",
            r#"{"seats":["live-input","live-input","live-input"],"seed":3}"#,
        );
        assert_eq!(status, 200, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["game_over"], true);
        let (status, _) = api.route(
            "POST",
            "/api/games",
            r#"{"seats":["human","nobody","nobody"]}"#,
        );
        assert_eq!(status, 400);
    }

    /// The replay's win chances: batches add up to one bigger request, and a
    /// finished game belongs to its winner.
    #[test]
    fn odds_count_every_finish_once() {
        let kinds = vec![SeatKind::Human, SeatKind::LiveInput];
        let mut api = Api::new(GameConfig::embedded(), kinds, make_bot, || 7);
        let seats = r#"{"seats":["live-input","live-input","live-input"],"seed":3}"#;
        let get = |(status, body): (u16, String)| -> serde_json::Value {
            assert_eq!(status, 200, "{body}");
            serde_json::from_str(&body).unwrap()
        };
        let game = get(api.route("POST", "/api/games", seats));
        let (id, total) = (game["id"].as_str().unwrap(), game["history_len"].as_u64().unwrap());
        let winner = game["ranking"][0].as_u64().unwrap() as usize;
        let mut odds = |step: u64, from: u64, games: u64| -> Vec<u64> {
            let path = format!("/api/games/{id}/odds?step={step}&from={from}&games={games}");
            let wins = get(api.route("GET", &path, ""))["wins"].clone();
            serde_json::from_value(wins).unwrap()
        };
        let late = total * 3 / 4;
        let (a, b, both) = (odds(late, 0, 3), odds(late, 3, 3), odds(late, 0, 6));
        assert_eq!(both.iter().sum::<u64>(), 6);
        assert_eq!(a.iter().zip(&b).map(|(x, y)| x + y).collect::<Vec<_>>(), both);
        assert_eq!(odds(total, 0, 5)[winner], 5);
    }
}
