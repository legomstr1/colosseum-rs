// Online play: one game shared with other browsers through the Worker's
// Durable Object (crates/impresario-worker). Loaded by local.js when the page
// URL has ?g=CODE.
//
// The server only orders and checks moves. This browser runs the engine
// itself (OnlineClient) and plays every accepted move, its own included,
// through app.js's impresarioPush. The browser the server names as bot
// runner also sends the bots' moves.
import { OnlineClient } from './pkg/impresario_wasm.js';

const TOKEN = (code) => `impresario.online.${code}`;
// Set by app.js to the code of a game this tab has just created or joined by
// code: its player sits down without being asked again.
const SIT = 'impresario.sit';
// How long the other players' browsers give the bot runner's before they
// send a bot's move themselves (a phone that went to sleep stays connected).
const BOT_BACKUP_MS = 5000;

function read(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}
function write(key, value) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch { /* storage off */ }
}

// `local(method, path, body)` is the in-browser API from local.js, used for
// the config, the seat list and step-through views.
export function startOnline(code, local) {
  let ws = null;
  let client = null;
  let you = { seat: null, token: read(TOKEN(code)) };
  let watching = false;
  let everOpened = false;
  let retry = 0;
  let botRunner = null;
  let botPending = null;
  let botTimer = 0;
  let seats = [];
  let seed = 0;
  let houseRules = [];
  let wantAgain = false;

  const o = {
    code,
    state: 'connecting', // connecting | login | lobby | join | playing | missing
    seats: [],
    names: [],
    connected: [],
    standIn: [],
    shuffle: false, // whether starting the game shuffles the seats
    houseRules: [], // ids of the ones turned on
    host: null, // the seat that runs the waiting room
    seat: null, // this browser's seat
    again: null, // {code, name}: the next game, once a player has asked for it
    start,
    // Also takes over a seat whose player isn't connected.
    join(seat, name) {
      name = (name || '').trim();
      write('impresario.name', name);
      send({ join: { seat, name } });
    },
    // The waiting room (state "lobby"); all but stand() are the host's.
    stand() { send({ stand: {} }); },
    addSeat() { send({ addseat: {} }); },
    setSeat(seat, kind) { send({ setseat: { seat, kind } }); },
    removeSeat(seat) { send({ removeseat: { seat } }); },
    setShuffle(on) { send({ setshuffle: { on } }); },
    setHouseRule(id, on) { send({ sethouserule: { id, on } }); },
    startGame() { send({ start: {} }); },
    // After the game: go to the group's next game, opening it if need be.
    playAgain() {
      if (o.again) { goOn(); return; }
      wantAgain = true;
      send({ again: {} });
    },
    watch() {
      watching = true;
      o.state = 'playing';
      show();
    },
  };
  window.impresarioOnline = o;

  function send(msg) {
    if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(msg));
    else window.impresarioToast("Not connected to the game; retrying…");
  }

  function show() {
    window.impresarioShow(client && o.state === 'playing' ? JSON.parse(client.view()) : null);
  }

  // Ask first, so a missing password and a wrong code look different: the
  // WebSocket upgrade can only fail without saying why.
  async function start() {
    if (o.state === 'login' || o.state === 'missing') o.state = 'connecting';
    let status;
    try {
      status = (await fetch(`/api/online/games/${code}`)).status;
    } catch {
      status = 0;
    }
    if (status === 401) o.state = 'login';
    else if (status === 404) o.state = 'missing';
    else if (status === 200) { connect(); return; } else {
      setTimeout(start, 3000);
      return;
    }
    window.impresarioShow(null);
  }

  function connect() {
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    ws = new WebSocket(`${proto}//${location.host}/ws/${code}`);
    ws.onopen = () => {
      everOpened = true;
      retry = 0;
      send({ join: you.token ? { token: you.token } : {} });
    };
    ws.onmessage = (e) => receive(JSON.parse(e.data));
    ws.onclose = () => {
      ws = null;
      // Ask again before retrying: the game may be gone or the login expired.
      const wait = everOpened ? Math.min(15000, 1000 * 2 ** retry++) : 3000;
      setTimeout(start, wait);
    };
  }

  function receive(msg) {
    if (msg.lobby) lobby(msg.lobby);
    else if (msg.hello) hello(msg.hello);
    else if (msg.applied) applied(msg.applied);
    else if (msg.seats) seatsUpdate(msg.seats);
    else if (msg.again) nextGame(msg.again);
    else if (msg.error) window.impresarioToast(msg.error.message);
  }

  // This seat's token holds the same seat in the next game.
  function goOn() {
    if (you.token) write(TOKEN(o.again.code), you.token);
    location.href = `${location.pathname}?g=${o.again.code}`;
  }

  // Whoever asked goes straight there; the others may still be looking at
  // the scores, so they get a button.
  function nextGame(again) {
    o.again = again;
    if (wantAgain) { goOn(); return; }
    window.impresarioToast(`${again.name || 'Someone'} is ready to play again`);
    window.impresarioPatch(() => {});
  }

  function setYou(next) {
    // A stored token that no longer holds a seat here is dropped.
    if (next.token || you.token) write(TOKEN(code), next.token);
    you = next;
    o.seat = you.seat;
  }

  function lobby(l) {
    client = null;
    o.seats = l.seats;
    o.names = l.names;
    o.connected = l.connected;
    o.host = l.host;
    o.shuffle = l.shuffle;
    o.houseRules = l.house_rules;
    o.standIn = [];
    setYou(l.you);
    o.state = 'lobby';
    window.impresarioShow(null);
    const sit = takeSit();
    const open = l.seats.findIndex((k, i) => k === 'human' && !l.names[i]);
    if (sit && you.seat === null && open >= 0) o.join(open, read('impresario.name'));
  }

  // Whether to sit down unasked; true at most once.
  function takeSit() {
    try {
      const sit = sessionStorage.getItem(SIT) === code;
      if (sit) sessionStorage.removeItem(SIT);
      return sit;
    } catch { return false; /* storage off */ }
  }

  function hello(h) {
    takeSit(); // the game has started: which seat to take is their choice
    o.again = h.again || null;
    seats = h.seats;
    seed = h.seed;
    houseRules = h.house_rules;
    o.seats = h.seats;
    o.names = h.names;
    // Starting may have shuffled the seats: who's connected follows.
    if (o.state === 'lobby') { o.connected = []; o.host = null; } else if (o.connected.length !== seats.length) o.connected = seats.map(() => false);
    setYou(h.you);
    client = new OnlineClient(code, JSON.stringify(seats), seed, JSON.stringify(h.history), JSON.stringify(shownNames()), you.seat ?? -1, JSON.stringify(houseRules));
    if (o.standIn.length === seats.length) client.set_stand_ins(JSON.stringify(o.standIn));
    // A finished game has no seats to take: just show it.
    if (client.current_player() < 0) watching = true;
    // A bot's move sent just before the connection dropped may never have
    // arrived: let maybeBot send it again.
    clearTimeout(botTimer);
    botPending = null;
    o.state = you.seat !== null || watching ? 'playing' : 'join';
    show();
    maybeBot();
  }

  function applied({ index, action }) {
    if (!client) return;
    const len = client.history_len();
    if (index < len) return; // already have it
    if (index > len) {
      // Missed a move: reconnecting resends the whole game.
      ws.close();
      return;
    }
    let next;
    try {
      next = JSON.parse(client.apply(JSON.stringify(action)));
    } catch (e) {
      window.impresarioToast(`Out of step with the server (${e}); reconnecting`);
      ws.close();
      return;
    }
    if (o.state === 'playing') window.impresarioPush(next);
    maybeBot();
  }

  // Names as the bench shows them: "Ann · away" while Ann isn't connected.
  // A seat a bot is playing keeps its plain name; app.js labels it "CPU" and
  // names the open ones.
  function shownNames() {
    const over = client && client.current_player() < 0;
    return o.names.map((n, i) => (n && !over && !o.standIn[i] && o.connected.length && !o.connected[i] && seats[i] === 'human' ? `${n} · away` : n));
  }

  function seatsUpdate(s) {
    o.names = s.names;
    o.connected = s.connected;
    o.standIn = s.stand_in;
    botRunner = s.bot_runner;
    const names = shownNames();
    if (client) {
      client.set_names(JSON.stringify(names));
      client.set_stand_ins(JSON.stringify(s.stand_in));
    }
    if (o.state === 'join') window.impresarioShow(null);
    else window.impresarioPatch((v) => { if (v.online) v.online.names = names; });
    maybeBot();
  }

  // The bot runner sends the bots' moves, one at a time, each after the
  // previous one comes back from the server. The other players' browsers
  // back it up; the server ignores whichever copy comes second.
  function maybeBot() {
    if (!client || you.seat === null || botRunner === null || !client.bot_to_act()) return;
    const at = client.history_len();
    const wait = botRunner === you.seat ? 0 : BOT_BACKUP_MS + 500 * you.seat;
    const key = `${at}/${wait}`; // runs again if bot duty moves here
    if (botPending === key) return;
    botPending = key;
    clearTimeout(botTimer);
    botTimer = setTimeout(() => {
      if (botPending !== key || !client || client.history_len() !== at || !client.bot_to_act()) return;
      const action = client.bot_action();
      if (action) send({ action: { index: at, action: JSON.parse(action), bot: true } });
    }, wait);
  }

  const reply = (status, json) => ({ status, json });
  const notOnline = () => reply(409, { error: 'Not available in an online game' });

  // Stands in for the HTTP API while this page plays an online game.
  return (method, path, body) => {
    const [route, query] = path.split('?');
    const parts = route.split('/').filter(Boolean); // api, games, code, ...
    if (parts[1] !== 'games') return local(method, path, body);
    if (parts.length === 3 && method === 'GET' && client) return reply(200, JSON.parse(client.view()));
    const what = parts[3];
    if (what === 'actions' && method === 'POST' && client) {
      send({ action: { index: client.history_len(), action: body.action } });
      return reply(200, null);
    }
    if (what === 'save' && client) return reply(200, JSON.parse(client.save()));
    if (what === 'step' && client) {
      // Replay the moves in a scratch game with no bots, then show it with
      // the real seats and names.
      const saved = JSON.parse(client.save());
      const id = `replay-${code}`;
      const loaded = local('POST', '/api/games/load', { ...saved, seats: saved.seats.map(() => 'human'), id });
      if (loaded.status !== 200) return loaded;
      const r = local('GET', `/api/games/${id}/step?${query}`);
      if (r.status === 200) {
        r.json.id = code;
        r.json.seats = saved.seats;
        r.json.online = JSON.parse(client.view()).online;
      }
      return r;
    }
    if (what === 'undo') return reply(409, { error: 'Undo is off in online games' });
    return notOnline();
  };
}
