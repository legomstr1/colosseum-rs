# Online play: impresario.arc5.io

Status: milestones 1–5 done. The GUI runs in the browser from WebAssembly, and `crates/impresario-worker` relays online games between browsers behind a shared password. Absent players can be stood in for by a bot or taken over. Finished games are archived to D1. It is deployed at impresario.arc5.io; Cloudflare rebuilds it on each push to `main`.

Run it locally:
```bash
crates/impresario-wasm/build.sh                     # dist/: page + engine (needs the wasm32 target and wasm-bindgen-cli 0.2.130)
echo 'SITE_PASSWORD=pick a passphrase' > crates/impresario-worker/.dev.vars
(cd crates/impresario-worker && npx wrangler d1 migrations apply impresario --local)   # once: the games table   # gitignored; without it every request gets 503
cd crates/impresario-worker && npx wrangler dev     # needs worker-build 0.9 (cargo install worker-build)
                                                   # add --var STANDIN_SECONDS:5 to see stand-ins quickly
```
Open http://127.0.0.1:8787, enter a name and press **Create online game**. In the waiting room, share the `?g=CODE` link, set up the seats and press **Start game**. To be several people on one computer, use separate browser profiles or private windows: tabs in one profile share a seat.

Only the **live-input** bot is offered online.

## Goal
Play remotely with a few friends at `impresario.arc5.io`, on Cloudflare's free tier. Expect at most 2–3 games at once, each lasting 10–20 minutes. The engine is deterministic: `Game::replay(seed, history)` rebuilds any state. So the engine and bots run in the browser as WebAssembly, and the server only relays and stores moves.

## Architecture
- **Workers Static Assets** (`[assets]` in `wrangler.toml`, from `dist/`) serve the existing `static/` GUI plus the WebAssembly bundle. Asset requests are free and never run the Worker, so no separate Pages project is needed.
- **One Worker** handles `/api/*` and `/ws/*`.
  - It routes each game to its own **Durable Object** (SQLite-backed, using the WebSocket Hibernation API).
  - It writes finished games to **D1**.
- **Durable Object per game**
  - Holds `seed`, `seats` (human name or bot kind), seat tokens, and the ordered `history`.
  - Validates each move by running `apply` in WebAssembly, then broadcasts it to every connected client.
  - When the game ends, writes one D1 row and clears its own storage.
- **Clients**
  - Each client runs the engine locally and applies the moves it receives, so no server-side views are needed.
  - The **host browser runs the bots** and submits their moves like any other seat, so the Worker never hits its CPU limit. If the host drops, any other connected client can take over bot duty.

## New / changed crates
- **`crates/impresario-wasm`** (new): `wasm-bindgen` wrapper.
  - `new_game(seats, seed)`, `apply(action_json)`, `view(seat)`, `legal_actions()`, `describe_action()`, `bot_move(kind)`, `replay(seed, history)`.
  - Reuse the view-building code from `crates/impresario-web/src/main.rs` (`view_with`, `LegalAction`, `Frame`). Move it into a shared crate or module so the axum server and WebAssembly use the same code.
- **`crates/impresario-worker`**: the Worker plus the `GameRoom` Durable Object, in Rust with `workers-rs` 0.9, linking the engine directly to check moves. Moves are stored one key per move (`h0000000`, ...). The game is rebuilt by replay after the object hibernates.
- **Bots:** the engine has no OS dependencies (only serde and serde_yml), so it compiles to WebAssembly as is.
  - Only live-input is built into WebAssembly.
- **`static/app.js`**
  - Replace `fetch('/api/games/...')` calls with calls into the local WebAssembly engine plus a WebSocket.
  - Read `?game=<id>`; keep the seat token in localStorage.
  - Draw from `mySeat`.
  - Animate incoming moves with the existing `playTrail`.
  - Add a password prompt, create-game and join screens, and a "Copy invite link" button.
  - Disable Undo when more than one human has joined.
- Keep `crates/impresario-web` working for local and offline play.

## Protocol (WebSocket, JSON)
- **HTTP:** `POST /api/online/games {seats}` → `{code}`. `GET /ws/{code}` opens the WebSocket; an unknown code gets 404.
- **Client → server:**
  - `{"join": {"name"?, "seat"?, "token"?}}`: a token that holds a seat gets it back. Otherwise `seat` claims an open human seat, and no seat makes you a spectator. Sending `join` again on the same socket is how a spectator takes a seat.
  - `{"action": {"index", "action", "bot"?}}`: `bot` marks a move sent for a bot, which the server drops without an error when it comes too late.
  - Waiting room only: `{"stand": {}}` gives up your seat, and `join` with another open `seat` moves you there. From the host only: `{"addseat": {}}`, `{"setseat": {"seat", "kind"}}`, `{"sethouserule": {"id", "on"}}`, `{"removeseat": {"seat"}}`, `{"setshuffle": {"on"}}` and `{"start": {}}`.
  - Finished games, seated players only: `{"again": {}}` opens the group's next game.
- **Server → client:**
  - `{"lobby": {"seats", "names", "connected", "host", "shuffle", "house_rules", "you"}}`: the waiting room, sent on every change to it instead of `hello` and `seats`. Seats can be renumbered, so `you.seat` counts each time. When the host starts, everyone gets `hello`.
  - `{"hello": {"seats", "seed", "history", "house_rules", "names", "you": {"seat", "token"}, "again"}}`; `again` is null until a finished game has a next one.
  - `{"again": {"code", "name"}}`: the next game and who asked for it, sent to everyone. Later askers get the same one.
  - `{"applied": {"index", "action"}}`: sent to everyone, the sender included.
  - `{"seats": {"names", "connected", "bot_runner", "stand_in"}}`: on every join and leave, and when a bot stands in.
  - `{"error": {"message"}}`: sent to the sender only.
- The server checks, before storing and broadcasting a move:
  - `index == history.len()`;
  - the game has started, and the socket holds the seat to act, or holds any seat and the seat to act is a bot (or stood in);
  - the engine accepts the move.
- `bot_runner` is the seat of the earliest-joined connected socket. It moves to another player when that browser leaves. The other players' browsers send a bot's move themselves if it hasn't come after 5 s, because a phone that went to sleep can stay connected.
- Seeds are at most 52 bits, because they pass through JavaScript numbers.
- The page: `?g=CODE` makes `local.js` load `online.js`, which stands in for the HTTP API.
  - Moves, the player's own included, arrive through `window.impresarioPush`.
  - Undo is off; Replay works locally.

## Access control (shared password)
- **The password:** the Worker secret `SITE_PASSWORD` (`npx wrangler secret put SITE_PASSWORD`; `.dev.vars` locally). Use a passphrase of 3–4 words. Without it the Worker answers 503 to everything except static files (fail closed).
- **`POST /api/login {password}`:**
  - **Rate limit:** 5 tries per minute per `CF-Connecting-IP`, counted in memory by one `LoginLimiter` Durable Object; over the limit gives 429. The Workers rate-limit binding was skipped because its free-plan availability couldn't be confirmed.
  - **Check:** HMACs of the given and real passwords compared with `verify_slice`, which is constant time. A wrong password gives 401.
  - **Cookie:** on success, `imp_auth=<expiry ms>.<hex HMAC-SHA256(SHA-256("impresario-auth-v1:" + password), expiry)>`, set with `HttpOnly; SameSite=Lax; Path=/; Max-Age=30 days`, plus `Secure` over https. Changing the password signs everyone out.
- **What the cookie guards:** every other Worker route: `POST /api/online/games`, `GET /api/online/games/{code}` (200 if the game exists, 404 if not) and `/ws/{code}`. Static assets stay public and free.
- **The page:** `online.js` asks `GET /api/online/games/{code}` before opening the WebSocket. 401 shows the password screen (`renderLogin` in `app.js`); so does a 401 from **Create online game**. After logging in, the page carries on where it was.
- Known risks, accepted:
  - The password can spread; fix by changing it.
  - Player names aren't authenticated.
  - Quota exhaustion takes the site down until 00:00 UTC, with no bill.

## Joining and rejoining (user decisions)
- **Create:** the server returns a 6-character game code; the link is `impresario.arc5.io/?g=<code>`. There is no list of games; you get into one only through its link or by typing its code on the home page.
- **Waiting room** (`Meta.lobby`): a new game has the fewest seats, all open, with the creator in the first. Nobody can move until the host starts.
  - The host is the connected player who has been seated longest, so hosting passes on if the creator leaves and comes back when they return.
  - The host adds and removes seats, and switches each between open and live-input. Seats with someone connected can't be changed.
  - **Shuffle seats** (`Meta.shuffle`, on for new games, host's checkbox): the start puts everyone, bots included, in a random seat (`shuffle_seats`), because some seats win more than others. Claims, tokens and sockets move with their players, so the stored seats are the ones played.
  - At the start, `stand_in` is set for every open seat and every seat whose player isn't connected: a bot plays it until someone takes it or comes back. A seat nobody ever takes is archived as live-input.
  - **House rules** (`Meta.house_rules`, ids from `game_config.yml`, the host's checkboxes): the game is set up with them, Play again keeps them, and the archive row stores them.
  - Games stored before the waiting room existed have no `lobby` field and load as already started.
- **Play again:** when a game ends, the first player to press it gets a new game in its waiting room, and hosts it. The waiting room has everyone in the seat they just had, bots included, and a seat nobody took stays a bot's. The shuffle setting carries over too, so by default the seats are shuffled again at the start.
  - The seat tokens carry over: `online.js` stores this game's token under the new code, so each player lands in their own seat. The others get a **Join** button on the final scores, and show as away until they press it.
  - The host can free or remove the seat of someone who doesn't come.
- **Join:** open the link, enter a name (remembered in localStorage), pick an open human seat. Joining by code from the menu takes the first open seat. The name can be changed in the waiting room. The server issues a random 128-bit seat token, stored in localStorage under the game code.
- **Rejoin, same browser:** reconnects automatically with the stored token.
- **Rejoin, other device:** anyone with the password can take over a human seat whose player isn't connected (the **Take over** button on the join screen sends `join {seat, name}`). It issues a new token; the old one stops working, so the old browser gets the join screen. An empty name keeps the old one.
- **Dropouts (auto-bot):**
  - **Countdown:** after every join, leave and accepted move, the object checks whether the seat to act is a human seat with no connected socket. If so, it sets an alarm `STANDIN_SECONDS` later (`[vars]`, 120 by default), unless one is already set. If not, it deletes the alarm, so a stale one can't fire early.
  - **When the alarm fires:** if the seat is still empty, the object sets `stand_in[seat]`, stores it and broadcasts it in `seats`. The bot runner's browser then plays that seat with a live-input bot (`OnlineClient::bot_action`), and the server accepts those moves like any bot seat's.
  - **Shown as:** benches label Ann's seat "CPU" while a bot stands in and "Ann · away" while Ann is disconnected.
  - **Ending it:** when a player rejoins or takes over the seat, the stand-in ends and they play their next decision.
- **Bot duty:** assigned to the creator if connected, otherwise to the connected client that joined earliest. When the client on duty disconnects, the Durable Object passes duty to the next one.
- **Spectators:** connect without a seat and receive the same move stream.

## Feedback
**Send feedback** (the menu, and the Game menu during play) turns a bug or an idea into an issue on `legomstr1/impresario`, so players don't need a GitHub account. The page shows it only once the site password has been entered, for local games too. The code is `crates/impresario-worker/src/feedback.rs`.

- **`GET /api/feedback`:** 200 if reports can be sent, 401 without the cookie, 503 without `GITHUB_TOKEN`. The page asks once when it loads and again after logging in.
- **`POST /api/feedback {kind, text, game?, screenshot?}`:** `kind` is `bug` or `idea` (labels `bug` or `enhancement`, plus `from app`); `screenshot` is a JPEG in base64, at most 1.9 MB of it (the page shrinks pictures to fit).
- **The repository is public, so issues are too,** and the form says so. An issue has what was typed, the browser, and the game: code, seed, round and move, so the position can be found again. It has no player names. Text is escaped: it can't format, load a picture, notify an `@name` or link another issue.
- **Screenshots** can show names, so they stay out of GitHub: the `Reports` Durable Object keeps them, and `GET /api/feedback/{id}.jpg` needs the password's cookie. If GitHub refuses an issue, its screenshot is deleted and the sender is told.
- **Limit:** 20 reports an hour from everyone together (then 429), because the issues are opened in the owner's name.
- **The token:** the Worker secret `GITHUB_TOKEN`, a fine-grained token for this repository only, with Issues: read and write. To try it locally without posting anything, put `GITHUB_TOKEN` (any text) and `GITHUB_ISSUES=http://127.0.0.1:<port>` in `.dev.vars` and run something there that answers 201.

## Storage
Finished games go to D1 for later analysis. There is no page or API for browsing them; use `wrangler d1`.

- **Table `games`** (`crates/impresario-worker/migrations/0001_games.sql`), one row per finished game:
  - `code`, `started_at`, `ended_at` (ms since 1970), `seed`, `moves`;
  - JSON text columns: `seats`, `names` (by seat, "" for bots), `scores` (`best_score` by seat), `ranking` (seat indexes, winner first) and `history` (the engine's `Action`s).
  - `seed` + `seats` + `history` is a `SavedGame`, so any row replays exactly with `Game::replay`. It also loads in the local GUI: save `{seats, seed, history}` as JSON and use Game → Load from file. Or `POST` it to `impresario-web`'s `/api/games/load`.
  - A tested 3-player game took 5.3 KB of history, so a 500 MB database holds roughly 50–90k games.
- **Archive flow** (`GameRoom::try_archive`):
  - When a move ends the game, the object `INSERT OR REPLACE`s the row.
  - Only after that write succeeds does it delete its alarm and all its storage, keeping just `archived = <code>`, `claims` and `shuffle` (so its players can still play again) and `again`.
  - If the write fails, storage stays, and the next `load` of that finished game retries.
  - Opening the code later (a reload, an old invite link) loads the game back from D1 as read-only. Its players' browsers keep their seats, everyone else joins as a spectator, and the page goes straight to watching the final board.
- **Getting data out:**
  ```bash
  cd crates/impresario-worker
  npx wrangler d1 execute impresario --remote --command "SELECT code, ended_at, names, scores, ranking FROM games ORDER BY ended_at DESC"
  npx wrangler d1 export impresario --remote --output games.sql      # everything, as SQL
  # wins per player (bots count under their seat kind):
  npx wrangler d1 execute impresario --remote --command \
    "SELECT coalesce(nullif(json_extract(names, '$[' || json_extract(ranking, '$[0]') || ']'), ''), json_extract(seats, '$[' || json_extract(ranking, '$[0]') || ']')) AS winner, count(*) AS wins FROM games GROUP BY winner ORDER BY wins DESC"
  ```
  Use `--local` instead of `--remote` against `wrangler dev`'s copy.

## Free-tier budget (per 20-min, 5-player game)
- **Durable Object requests:** about 50 (WebSocket messages count 20 to 1).
- **Durable Object duration:** at most 1,200 s, out of about 104,000 s per day.
- **D1 writes:** 1 row per game.
- **Daily ceiling:** about 86–250 games per day. 2–3 concurrent games is fine.

## Deploy
- `crates/impresario-worker/wrangler.toml`: the Worker with static assets from `dist/`, the `GAMES` and `LIMITER` Durable Object bindings (SQLite-backed), the `DB` D1 binding, and the custom domain `impresario.arc5.io`.
- D1: the `impresario` database exists, with migrations 0001 and 0002 applied. After adding a migration, run `npx wrangler d1 migrations apply impresario --remote`.
- DNS: nothing to add by hand. `wrangler deploy` creates the record and certificate for the custom domain in `[[routes]]`. It needs `impresario.arc5.io` to have no CNAME already.
- Build: `crates/impresario-wasm/build.sh`, then `npx wrangler deploy` from `crates/impresario-worker`.
- Or let Cloudflare build on push (Workers Builds), with these settings on the Worker:
  - root directory `crates/impresario-worker`;
  - build command `./ci-build.sh` (installs the Rust tools, then builds `dist/`);
  - deploy command `PATH="$HOME/.cargo/bin:$PATH" npx wrangler deploy`.

## Milestones
1. ✅ `impresario-wasm` builds; the local GUI runs fully in the browser (hotseat, bots in the browser) with no server. The API moved into `crates/impresario-session`, shared by the axum server and WebAssembly.
2. ✅ Worker plus Durable Object relay with seat tokens; two browsers play one game. Tested with two Playwright browser contexts through `wrangler dev`:
   - a full game, with both browsers ending in the same state;
   - reload rejoins the same seat;
   - out-of-turn, stale-index and spectator moves are rejected;
   - games survive a restart;
   - bot duty moves to another player when the runner leaves.
3. ✅ Password gate, invite links, claiming and reclaiming seats, auto-bot after timeout, bot duty passed to another client. Tested through `wrangler dev`:
   - **Gate, raw HTTP and WebSocket:** without the cookie, create, exists and the WebSocket all get 401. A wrong password gets 401, and the 6th try in a minute gets 429. A tampered or expired cookie gets 401. Changing the password signs old cookies out. With no password set, the server answers 503.
   - **Three Playwright browsers:**
     - A logs in through the password screen (a wrong password first) and creates the game; B logs in and joins.
     - B closes: A sees "Bo · away", then "Bo · bot" about 3 s into B's turn (`STANDIN_SECONDS:3`), and the game keeps going.
     - C logs in and uses **Take over** on B's seat.
     - B returns: its token has been dropped, so it gets the join screen.
     - A and C finish the game in the same state.
4. ✅ D1 archive of finished games, for later analysis (no browsing UI, by choice). Tested through `wrangler dev`:
   - a two-browser game wrote exactly one row, whose names, scores, ranking and move count matched both browsers;
   - replaying the row's `seed`/`seats`/`history` through the engine gave the same ranking and scores;
   - the object's storage kept only `archived`;
   - after a restart the invite link loaded the finished game from D1 for a new browser (watching, with names), and a seat request got a spectator.
5. ✅ Deployed to impresario.arc5.io through Workers Builds.

## Verification
- **Engine:** a test that compiles and runs on `wasm32` (`wasm-pack test --node`) replaying a recorded bot game and checking that the final scores match native.
- **Relay:** `wrangler dev` with two browser profiles. Check that a move with the wrong token is rejected and that a reload gets the seat back.
- **Budget:** confirm the Durable Object and D1 dashboards stay far below the free limits after a game night.
