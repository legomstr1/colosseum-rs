// Impresario web client ("Stage Bench" layout). Talks to the JSON API in
// impresario-web and redraws the page from each view the server returns.
//
// Layout: a top bar (round and phase tracker, programs, log), a ring board
// with square spaces whose shape adapts to the window, a stage in the
// middle of the ring that shows only the current phase's choices, and a
// bench of player seats underneath. The board itself takes clicks for noble
// moves and arena expansion.
'use strict';

// ---------- presentation theme (not game rules) ----------
// bg and fg: the tile and its icon; dark: the one hue the dark theme draws both from.
const TOKENS = {
  Gladiator:    { bg: '#fcd4d4', fg: '#b3343a', dark: '#ff7b80' },
  Ship:         { bg: '#cdeef0', fg: '#1b7f88', dark: '#4fd0dc' },
  Musician:     { bg: '#dcf5d2', fg: '#4c9a2a', dark: '#86d865' },
  Comedian:     { bg: '#fdeca0', fg: '#8f6c00', dark: '#f2cc45' },
  Priest:       { bg: '#ffffff', fg: '#5b616e', dark: '#e6e8ee' },
  Horse:        { bg: '#ead9c6', fg: '#85552a', dark: '#d99e6a' },
  Lion:         { bg: '#ffd8b5', fg: '#c25a0c', dark: '#ff9a4a' },
  Chariot:      { bg: '#e6dafc', fg: '#6a45c2', dark: '#b195ff' },
  Cage:         { bg: '#eceef2', fg: '#7a808c', dark: '#a9b2c2' },
  Torch:        { bg: '#9aa0aa', fg: '#2f333a', dark: '#ffc27a' },
  Scenery:      { bg: '#cfe2fb', fg: '#2c66b3', dark: '#74adff' },
  Decoration:   { bg: '#dde6bd', fg: '#5c6a1c', dark: '#c3d15c' },
  Joker:        { bg: '#ffffff', fg: '#3b3f48', dark: '#ffffff' },
  Emperor:      { bg: '#fff1b8', fg: '#94700a', dark: '#ffd45e' },
  SpecialEvent: { bg: '#efe6ff', fg: '#7a4fc0', dark: '#e795e0' },
};
const NOBLES = {
  Emperor: { bg: '#ffd6d2', fg: '#a8241a', dark: '#ff8a88' },
  Consul:  { bg: '#d6e6ff', fg: '#1f57b8', dark: '#8dbbff' },
  Senator: { bg: '#ffeaa0', fg: '#7a5a00', dark: '#f7cf55' },
};
// Tokens that can't change hands in a trade.
const UNTRADEABLE = new Set(['Emperor', 'SpecialEvent']);
const SEAT_LABEL = {
  human: 'Human', 'live-input': 'Live-input',
};
// Seat kinds this server offers (GET /api/seats); every kind until it answers.
let seatKinds = Object.keys(SEAT_LABEL);
const defaultBot = () => seatKinds.find((k) => k !== 'human') || 'human';
const PHASES = ['Investing', 'Acquiring', 'Trading', 'Producing', 'Closing'];
const ROMAN = ['', 'I', 'II', 'III', 'IV', 'V', 'VI', 'VII', 'VIII', 'IX', 'X', 'XI', 'XII'];

// ---------- state ----------
let config = null;
let view = null;
let ui = freshUi();
let setup = { seats: ['human', 'live-input', 'live-input'], shuffle: true, houseRules: [], seed: '', more: false };
let handlers = [];
let showPrograms = false;
let showMarkets = false;
let showLog = false;
let showSupply = false; // the panel under the Supply button; stays open while playing
let logSeen = 0; // log entries before this index have been seen in the drawer
let ringObserver = null;
let odds = null; // the replay's win chances (see runOdds)
let replaySeq = 0; // discards step views that arrive after a newer request
// Move-by-move playback of what the server just applied (see playTrail).
const SPEEDS = { slow: 1800, normal: 1050, fast: 520, off: 0 };
const SPEED_LABEL = { slow: 'Slow', normal: 'Normal', fast: 'Fast', off: 'Off' };
let speed = (() => { try { return localStorage.getItem('impresario.speed') || 'normal'; } catch { return 'normal'; } })();
if (!(speed in SPEEDS)) speed = 'normal';
let lastPartner = null; // who you last built a trade offer for
let playback = null; // {frame, i, total, prevOffer, skipped, wake}
let playSeq = 0; // a newer playback, or any other view change, stops the current one
let lastMoves = {}; // seat -> its latest move, shown on the bench
const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

function freshUi() {
  return { die: null, noble: null, medal: false, market: null, bid: {}, medals: null, trade: null };
}

// ---------- helpers ----------
const $app = document.getElementById('app');
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const icon = (name) => `<svg class="ic" viewBox="0 0 512 512" aria-hidden="true"><path fill="currentColor" d="${ICON_PATHS[name]}"/></svg>`;
const CHECK = '<svg class="ic" viewBox="0 0 512 512" aria-hidden="true"><path d="M96 272l112 112L416 144" fill="none" stroke="currentColor" stroke-width="56" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const on = (fn) => { handlers.push(fn); return handlers.length - 1; };
const kind = (a) => (typeof a === 'string' ? a : Object.keys(a)[0]);
const body = (a) => (typeof a === 'string' ? {} : a[kind(a)]);
const phaseName = (p) => (typeof p === 'string' ? p : Object.keys(p)[0]);
const phaseBody = (p) => (typeof p === 'string' ? {} : p[phaseName(p)]);
// Bots get Roman names, drawn at random per game. They follow from the game's
// code (online) or seed, so every browser, reload and replay shows the same.
const ROMAN_NAMES = ['Agrippa', 'Albia', 'Antonia', 'Aquila', 'Atticus', 'Aurelia', 'Balbus', 'Brutus', 'Camilla', 'Cassius',
  'Cato', 'Cicero', 'Claudia', 'Cornelia', 'Corvus', 'Crassus', 'Decimus', 'Drusilla', 'Fabius', 'Faustina',
  'Felix', 'Flavia', 'Gaius', 'Galba', 'Gracchus', 'Hadrian', 'Horatia', 'Julia', 'Junius', 'Lavinia',
  'Livia', 'Lucius', 'Marcella', 'Marius', 'Maximus', 'Nerva', 'Octavia', 'Otho', 'Plautus', 'Pompey',
  'Portia', 'Priscus', 'Quintus', 'Regulus', 'Rufus', 'Sabina', 'Scipio', 'Seneca', 'Septimus', 'Servilia',
  'Severus', 'Silvanus', 'Sulla', 'Tacitus', 'Tiberius', 'Titus', 'Tullia', 'Valeria', 'Varro', 'Virgil'];
function botName(key, seat) {
  let h = 2166136261;
  for (const c of String(key)) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  // Draw without repeats: seat k takes the k-th name of a seeded shuffle.
  const names = [...ROMAN_NAMES];
  for (let k = 0; ; k++) {
    h = Math.imul(h ^ (h >>> 15), 2246822507) + 0x6d2b79f5 | 0;
    const j = k + ((h ^ (h >>> 13)) >>> 0) % (names.length - k);
    [names[k], names[j]] = [names[j], names[k]];
    if (k === seat) return names[k];
  }
}
// Online games carry player names, and a seat without one is a bot's.
// In local games human seats are P1, P2...
function pName(i) {
  if (!view || (!view.online && isHuman(i))) return `P${i + 1}`;
  return view.online ? view.online.names[i] || botName(view.id, i) : botName(view.seed, i);
}
// Engine text calls players P1, P2...; `named` puts their names in instead
// (without the "away" note the bench shows).
const named = (text) => text.replace(/\bP(\d+)\b/g, (m, k) => (k > n() ? m : pName(k - 1)).replace(/ · away$/, ''));
// The faint text after a seat's name. Online, every seat a bot is playing is
// "CPU", a human seat it stands in for included; locally the kind of bot shows.
function seatLabel(i) {
  if (!view.online) return SEAT_LABEL[view.seats[i]];
  const standIn = !view.game_over && window.impresarioOnline?.standIn[i];
  return !isHuman(i) || !view.online.names[i] || standIn ? 'CPU' : SEAT_LABEL.human;
}
const pColor = (i) => `var(--p${i % 5})`;
const rules = () => config.rules;
const boardSize = () => rules().board.size;
const event = (id) => config.events.find((e) => e.id === id);
const legalOf = (...kinds) => view.legal.filter((l) => kinds.includes(kind(l.action)));
const isHuman = (i) => view.seats[i] === 'human';
const n = () => view.players.length;

// The seat the screen is drawn for: the human to act, else the first human.
function me() {
  if (view.online && !view.replay) return view.online.me ?? 0;
  if ((view.human_to_act || view.replay) && view.current_player !== null) return view.current_player;
  const h = view.seats.indexOf('human');
  return h >= 0 ? h : 0;
}
// Spectators of an online game have no seat, so nobody is "You".
const youOr = (i) => (i === me() && isHuman(i) && !(view.online && view.online.me == null) ? 'You' : pName(i));

function countList(list) {
  const out = {};
  for (const a of list) out[a] = (out[a] || 0) + 1;
  return out;
}
// Assets maps in a stable order (the order of TOKENS).
function entries(map) {
  return Object.keys(TOKENS).filter((a) => map[a] > 0).map((a) => [a, map[a]]);
}
function subtract(have, minus) {
  const out = { ...have };
  for (const [a, k] of Object.entries(minus)) out[a] = (out[a] || 0) - k;
  return out;
}
const sumMap = (m) => Object.values(m).reduce((s, x) => s + x, 0);

const tileColors = (t) => `--c:${t.bg};--f:${t.fg};--d:${t.dark}`;
// One token tile. Player tokens are always drawn one tile each.
function tok(asset, size = '') {
  const t = TOKENS[asset] || { bg: '#eee', fg: '#555', dark: '#aaa' };
  const cls = ['tok', size, asset === 'Joker' ? 'joker' : '', t.bg === '#ffffff' ? 'white' : ''].join(' ');
  return `<span class="${cls}" style="${tileColors(t)}" title="${asset}" data-a="${asset}">${icon(asset)}</span>`;
}
// A player's tokens: one column per type; star types get a gold outline.
function seatToks(i, size = 'xs') {
  const list = entries(view.players[i].assets);
  const starOf = new Set(view.stars.filter(([, h]) => h === i).map(([a]) => a));
  return `<span class="toks" data-loc="p${i}">${list.map(([a, k]) => `<span class="tcol ${starOf.has(a) ? 'starcol' : ''}" title="${a}${starOf.has(a) ? ' (star)' : ''}">${
    Array.from({ length: k }, () => tok(a, size)).join('')}</span>`).join('')}</span>`;
}
// An event's needs as a row; with `have`, tokens the holder lacks are faded.
function needRow(ev, have = null, size = '') {
  const left = have ? { ...have } : null;
  return `<span class="mrow need">${ev.requirements.map((a) => {
    const ok = !left || left[a] > 0;
    if (left && ok) left[a] -= 1;
    return tok(a, `${size} ${ok ? '' : 'miss'}`);
  }).join('')}</span>`;
}
function matched(ev, have) {
  const left = { ...have };
  let k = 0;
  for (const a of ev.requirements) if (left[a] > 0) { left[a] -= 1; k += 1; }
  return k;
}
// Tokens still missing for an event, counting Jokers as stand-ins.
function missingFor(ev, have) {
  return Math.max(0, ev.requirements.length - matched(ev, have) - (have.Joker || 0));
}
// Spectators by tokens missing: all present, one missing, two missing...
function falloff(ev, cur = null, mini = false) {
  const cells = [ev.base_score, ...ev.penalty_scores];
  return `<span class="falloff ${mini ? 'mini' : ''}">${Array.from({ length: mini ? cells.length : 7 }, (_, i) => (i < cells.length
    ? `<span class="${i ? '' : 'base'} ${i === cur ? 'cur' : ''}" title="${i} missing: ${cells[i]} spectators">${cells[i]}</span>`
    : '<span class="none"></span>')).join('')}</span>`;
}
// The arena an event needs, as a broken stadium outline.
function arenaIcon(ev) {
  const k = rules().arena.squares_required_by_event_size[ev.size];
  let x = 8;
  let d = 'M8 2A6 6 0 0 0 8 14';
  for (let i = 2; i < k; i++) { x += 3; d += `M${x} 2h6M${x} 14h6`; x += 6; }
  x += 3;
  d += `M${x} 2A6 6 0 0 1 ${x} 14`;
  return `<svg class="arena-ic" viewBox="0 0 ${x + 8} 16" style="width:${(x + 8) * 1.05}px"><title>Needs an arena of ${k}</title><path d="${d}" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>`;
}
const repeatIcon = (name, k, title) => (k ? `<span class="icons-n" title="${k} ${title}">${Array.from({ length: k }, () => icon(name)).join('')}</span>` : '');
const roman = (face) => (Array.isArray(face) ? `${ROMAN[Math.min(...face)]}–${ROMAN[Math.max(...face)]}` : ROMAN[face] || String(face));
const medalsIn = (text) => Number((text.match(/with (\d+) medals/) || [])[1] || 0);
const spectatorsIn = (text) => Number((text.match(/(\d+) spectators/) || [])[1] || 0);

function toast(lines) {
  const el = document.getElementById('toast');
  const list = Array.isArray(lines) ? lines : [lines];
  el.innerHTML = list.map((l) => `<span>${esc(l)}</span>`).join('');
  el.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { el.hidden = true; }, 3800);
}

// The page talks to impresario-web over HTTP, or, in the static build, to
// the same API compiled to WebAssembly (window.impresarioLocal, local.js).
async function api(path, data) {
  if (window.impresarioLocal) {
    const r = window.impresarioLocal(data === undefined ? 'GET' : 'POST', path, data);
    if (r.status !== 200) throw new Error(r.json.error || `error ${r.status}`);
    return r.json;
  }
  const res = await fetch(path, data === undefined ? {} : {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data),
  });
  const json = await res.json();
  if (!res.ok) throw new Error(json.error || res.statusText);
  return json;
}

async function act(action) {
  if (view.replay) { toast('This is a past position. Use "Play from here" to continue from it.'); return; }
  if (playback) return;
  try {
    const before = view.log.length;
    const next = await api(`/api/games/${view.id}/actions`, { action });
    ui = freshUi();
    showPrograms = false;
    showMarkets = false;
    // Online, the move comes back from the server through impresarioPush.
    if (next) await playTrail(next, before);
    else render();
  } catch (e) {
    toast(e.message);
  }
}

// ---------- light or dark ----------
// applyTheme (index.html) sets <html data-theme>; the colors are all in style.css.
const THEMES = { auto: 'Auto', light: 'Light', dark: 'Dark' };
let theme = applyTheme();
// A row of choices rather than a <select>: every move redraws the page, which
// would snap a dropdown shut while it's being used.
const pickRow = (kind, name, title, labels, now) => `<div class="pick ${kind}pick" role="group" aria-label="${name}" title="${title}"><span>${name}</span> <span class="opts">${
  Object.entries(labels).map(([k, label]) => `<button data-pick="${kind}" data-val="${k}" aria-pressed="${k === now}">${label}</button>`).join('')}</span></div>`;
const themePick = () => pickRow('theme', 'Theme', 'Auto follows your device', THEMES, theme);
function pick(btn) {
  const { pick: kind, val } = btn.dataset;
  if (kind === 'theme') setTheme(val); else setSpeed(val);
  for (const b of document.querySelectorAll(`[data-pick="${kind}"]`)) b.setAttribute('aria-pressed', b.dataset.val === val);
}
function setTheme(t) {
  theme = t;
  try { localStorage.setItem('impresario.theme', t); } catch { /* storage blocked */ }
  applyTheme();
}

// ---------- menu screen ----------
// Every screen without a game (the menu, password, waiting room, joining)
// stands in front of the arena at sunset (arena.svg).
const menuPage = (inner, cls = '') => `<div class="menu">${themePick()}<div class="setup ${cls}">${inner}</div></div>`;
const MENU_TABS = [['local', 'Local'], ['host', 'Host'], ['join', 'Join']];
let menuTab = 'local';
const CREDITS = `<div class="hint credits">Icons by Lorc, Delapouite and Cathelineau from <a href="https://game-icons.net" target="_blank" rel="noopener">game-icons.net</a>, under <a href="https://creativecommons.org/licenses/by/3.0/" target="_blank" rel="noopener">CC BY 3.0</a>.</div>`;

function pickMenuTab(id) {
  menuTab = id;
  render();
  document.getElementById(`tab-${id}`)?.focus();
}

function renderSetup() {
  // Without the online server (impresario-web) there's only local play.
  const canHost = window.impresarioCanHost;
  const tab = canHost ? menuTab : 'local';
  const tabs = canHost ? `<div class="menu-tabs" role="tablist">${MENU_TABS.map(([id, label]) =>
    `<button role="tab" id="tab-${id}" aria-controls="menu-panel" aria-selected="${id === tab}" tabindex="${id === tab ? 0 : -1}" data-h="${on(() => pickMenuTab(id))}">${label}</button>`).join('')}</div>` : '';
  const panel = { local: localPanel, host: hostPanel, join: joinPanel }[tab]();
  return menuPage(`
      <h1>Impresario</h1>
      <div class="tagline">Produce the most spectacular event in Rome.</div>
      <div class="menu-box">${tabs}<div class="menu-panel" id="menu-panel" ${canHost ? `role="tabpanel" aria-labelledby="tab-${tab}"` : ''}>${panel}</div></div>
      <button class="btn dark" data-h="${on(pickSaveFile)}">Load a saved game</button>
      ${canReport ? `<button class="btn dark" data-h="${on(openFeedback)}">Send feedback</button>` : ''}
      ${CREDITS}`);
}

// Some seats win more than others, so games seat everyone (bots too) at random unless this is off.
const shuffleBox = (checked) => `<label class="check"><input type="checkbox" id="shuffle" ${checked ? 'checked' : ''}>Shuffle seats when the game starts</label>`;

// A box per house rule in the data, ticked for those in `active`.
const houseBoxes = (active) => (rules().house_rules || []).map((h) =>
  `<label class="check"><input type="checkbox" data-house="${esc(h.id)}" ${active.includes(h.id) ? 'checked' : ''}>${esc(h.name)}</label>`).join('');
const houseNames = (active) => (rules().house_rules || []).filter((h) => active.includes(h.id)).map((h) => esc(h.name));

const nameField = () => `<label class="field">Your name<input class="input" id="pname" maxlength="24" placeholder="Name" value="${esc(savedName())}"></label>`;

function localPanel() {
  const counts = Object.keys(rules().starting_positions).map(Number);
  const [min, max] = [Math.min(...counts), Math.max(...counts)];
  const seats = setup.seats.map((s, i) => {
    // With one kind of bot the seat just switches; otherwise pick from the list.
    const pick = seatKinds.length === 2
      ? `<button class="btn seat-switch" aria-label="Player ${i + 1}: ${s === 'human' ? 'person' : 'bot'}, press to change" data-h="${on(() => { setup.seats[i] = s === 'human' ? defaultBot() : 'human'; render(); })}">${s === 'human' ? 'Person' : 'Bot'}</button>`
      : `<select class="input seat-kind" aria-label="Player ${i + 1}" data-seat="${i}">${seatKinds.map((k) =>
        `<option value="${k}" ${s === k ? 'selected' : ''}>${k === 'human' ? 'Person' : `${SEAT_LABEL[k]} bot`}</option>`).join('')}</select>`;
    return `<div class="seat-row"><span class="dot" style="--pc:${pColor(i)}"></span><b>Player ${i + 1}</b><span class="spacer"></span>${pick}</div>`;
  }).join('');
  return `
        <div class="menu-seats">${seats}</div>
        <div class="menu-pair">
          <button class="btn" ${setup.seats.length >= max ? 'disabled' : ''} data-h="${on(() => { setup.seats.push(defaultBot()); render(); })}">Add player</button>
          <button class="btn" ${setup.seats.length <= min ? 'disabled' : ''} data-h="${on(() => { setup.seats.pop(); render(); })}">Remove</button>
        </div>
        ${shuffleBox(setup.shuffle)}
        ${houseBoxes(setup.houseRules)}
        <button class="btn primary big" data-h="${on(startGame)}">Start game</button>
        <details id="menu-more" ${setup.more ? 'open' : ''}><summary>More options</summary>
          <label class="field">Seed<input class="input" id="seed" inputmode="numeric" placeholder="Random" value="${esc(setup.seed)}"></label></details>`;
}

const hostPanel = () => `
        ${nameField()}
        <button class="btn primary big" data-h="${on(createOnline)}">Create online game</button>
        <div>You get a link to share. Pick seats and add bots while friends arrive.</div>`;

const joinPanel = () => `
        ${nameField()}
        <label class="field">Game code<input class="input" id="joincode" maxlength="6" placeholder="6 letters and digits" autocomplete="off"></label>
        <button class="btn primary big" data-h="${on(joinByCode)}">Join game</button>`;

// ---------- online play (see crates/impresario-wasm/web/online.js) ----------
// The site password screen: shown when the server answers 401, then `then`
// runs (retry creating the game, or connect to it).
let login = null; // {then, error, busy}

async function submitLogin() {
  const password = document.getElementById('password').value;
  login.busy = true;
  login.error = '';
  render();
  try {
    const res = await fetch('/api/login', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ password }),
    });
    if (res.ok) {
      const then = login.then;
      login = null;
      checkFeedback();
      then();
      render();
      return;
    }
    login.error = res.status === 429 ? 'Too many tries. Wait a minute and try again.'
      : res.status === 401 ? 'Wrong password.' : `The server said ${res.status}.`;
  } catch {
    login.error = "Couldn't reach the game server.";
  }
  login.busy = false;
  render();
  document.getElementById('password')?.focus();
}

function renderLogin() {
  return menuPage(`
      <h1>Impresario</h1>
      <div class="tagline">Online games are for friends. Enter the password you were given.</div>
      <form class="card" id="loginform"><h3>Password</h3>
        <input class="input" id="password" type="password" autocomplete="current-password" ${login.busy ? 'disabled' : ''}>
        ${login.error ? `<div class="hint err" style="margin-top:8px">${esc(login.error)}</div>` : ''}
        <div class="btns" style="margin-top:12px"><button class="btn primary big" type="submit" ${login.busy ? 'disabled' : ''}>Enter</button></div>
      </form>`);
}

function savedName() {
  try { return localStorage.getItem('impresario.name') || ''; } catch { return ''; }
}
function saveName(name) {
  try { localStorage.setItem('impresario.name', name); } catch { /* storage off */ }
}
// The name typed on this screen, remembered; asks for one if it's empty.
function typedName() {
  const el = document.getElementById('pname');
  const name = el ? el.value.trim() : savedName();
  if (!name) { toast('Enter your name first'); el?.focus(); return null; }
  saveName(name);
  return name;
}

function joinByCode() {
  if (!typedName()) return;
  const el = document.getElementById('joincode');
  const code = el.value.trim().toUpperCase();
  if (!/^[0-9A-Z]{6}$/.test(code)) { toast('A game code has 6 letters and digits'); el.focus(); return; }
  try { sessionStorage.setItem('impresario.sit', code); } catch { /* storage off */ }
  location.href = `${location.pathname}?g=${code}`;
}

// Makes a game with the fewest seats, all open; the rest is decided in its
// waiting room (renderLobby).
async function createOnline() {
  if (!typedName()) return;
  const seats = Array(Math.min(...Object.keys(rules().starting_positions).map(Number))).fill('human');
  try {
    const res = await fetch('/api/online/games', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ seats }),
    });
    if (res.status === 401) {
      login = { then: createOnline, error: '', busy: false };
      render();
      document.getElementById('password')?.focus();
      return;
    }
    const json = await res.json();
    if (!res.ok) throw new Error(json.error || res.statusText);
    try { sessionStorage.setItem('impresario.sit', json.code); } catch { /* storage off */ }
    location.href = `${location.pathname}?g=${json.code}`;
  } catch (e) {
    toast(e.message === 'Failed to fetch' ? "Couldn't reach the game server" : e.message);
  }
}

const inviteLink = () => `${location.origin}${location.pathname}?g=${window.impresarioOnline.code}`;

async function copyInvite() {
  try { await navigator.clipboard.writeText(inviteLink()); toast('Invite link copied'); } catch { toast(inviteLink()); }
}

function leaveOnline() {
  const o = window.impresarioOnline;
  const go = () => { location.href = location.pathname; };
  // Free the seat for someone else; once play starts it stays yours.
  if (o.state === 'lobby' && o.seat !== null) { o.stand(); setTimeout(go, 200); } else go();
}

// The waiting room: seats fill up and change until the host starts the game.
function renderLobby(o) {
  const counts = Object.keys(rules().starting_positions).map(Number);
  const [min, max] = [Math.min(...counts), Math.max(...counts)];
  const seated = o.seat !== null;
  const hosting = seated && o.host === o.seat;
  const bot = defaultBot();
  const sit = (i) => { const name = seated ? '' : typedName(); if (name !== null) o.join(i, name); };
  const small = (label, fn, title = '', cls = '') => `<button class="btn small ${cls}" title="${esc(title)}" data-h="${on(fn)}">${label}</button>`;
  const rows = o.seats.map((k, i) => {
    const name = o.names[i];
    const here = o.connected[i];
    const btns = [];
    let who;
    if (k !== 'human') {
      who = `<b>${botName(o.code, i)}</b><span class="muted">${SEAT_LABEL[k] || k} bot</span>`;
      if (hosting) btns.push(small('Open to a player', () => o.setSeat(i, 'human')));
    } else if (name) {
      who = `<b>${esc(name)}</b><span class="muted">${[i === o.seat ? 'you' : '', i === o.host ? 'host' : '', here ? '' : 'away'].filter(Boolean).join(' · ')}</span>`;
      if (!here && !seated) btns.push(small('Take over', () => sit(i), `Play as ${name} from here; their old browser loses the seat`));
      if (!here && hosting) btns.push(small('Free seat', () => o.setSeat(i, 'human'), `Let someone else sit here instead of ${name}`));
    } else {
      who = '<span class="muted">Open seat</span>';
      btns.push(small(seated ? 'Move here' : 'Sit here', () => sit(i), '', seated ? '' : 'primary'));
      if (hosting) btns.push(small('Give to a bot', () => o.setSeat(i, bot)));
    }
    if (hosting && !(name && here) && o.seats.length > min) btns.push(small('Remove', () => o.removeSeat(i), 'Remove this seat'));
    return `<div class="seat-row lobby-seat"><span class="dot" style="--pc:${pColor(i)}"></span><span class="num">P${i + 1}</span>${who}<span class="seat-btns">${btns.join('')}</span></div>`;
  }).join('');
  const open = o.seats.filter((k, i) => k === 'human' && !o.names[i]).length;
  const hostName = o.host !== null ? o.names[o.host] : '';
  const away = o.seats.map((k, i) => (k === 'human' && o.names[i] && !o.connected[i] ? o.names[i] : '')).filter(Boolean);
  const note = hosting ? (away.length ? `${esc(new Intl.ListFormat('en').format(away))} ${away.length === 1 ? "isn't" : "aren't"} here yet. If you start now, bots play the empty seats until someone takes them.` : open ? `${open === 1 ? 'A bot plays the open seat' : `Bots play the ${open} open seats`} until someone takes ${open === 1 ? 'it' : 'one'}.` : 'Every seat is filled.')
    : seated ? `Waiting for ${esc(hostName)} to start the game.`
      : open ? 'Pick an open seat to play.' : `Every seat is taken. ${hostName ? `Ask ${esc(hostName)} to add one, or stay` : 'Stay'} here to watch.`;
  return menuPage(`
      <h1>Impresario</h1>
      <div class="card"><h3>Invite friends</h3>
        <div class="row"><input class="input" id="invite" readonly value="${esc(inviteLink())}" style="flex:1;min-width:0"><button class="btn" data-h="${on(copyInvite)}">Copy link</button></div>
        <div class="muted" style="margin-top:8px">Or give them the game code: <b>${esc(o.code)}</b></div></div>
      <div class="card"><h3>Your name</h3><input class="input" id="pname" aria-label="Your name" maxlength="24" placeholder="Name" value="${esc(seated ? o.names[o.seat] : savedName())}"></div>
      <div class="card"><h3>Seats (${o.seats.length})</h3>
        <div style="display:flex;flex-direction:column;gap:10px">${rows}</div>
        ${hosting ? `<div class="btns" style="margin-top:12px;justify-content:flex-start"><button class="btn small" ${o.seats.length >= max ? `disabled title="${max} players at most"` : ''} data-h="${on(() => o.addSeat())}">Add seat</button>${shuffleBox(o.shuffle)}</div>`
    : o.shuffle ? '<div class="muted" style="margin-top:12px">Seats are shuffled when the game starts.</div>' : ''}</div>
      ${hosting && (rules().house_rules || []).length ? `<div class="card"><h3>House rules</h3>${houseBoxes(o.houseRules)}</div>`
    : houseNames(o.houseRules).length ? `<div class="card"><h3>House rules</h3>${houseNames(o.houseRules).join('<br>')}</div>` : ''}
      <div class="note" id="lobbynote">${note}</div>
      <div class="row"><button class="btn big" data-h="${on(leaveOnline)}">Leave</button><span class="spacer"></span>
        ${hosting ? `<button class="btn primary big" data-h="${on(() => o.startGame())}">Start game</button>` : ''}</div>`, 'lobby');
}

// Before this browser has a seat: pick one, or watch.
function renderJoin() {
  const o = window.impresarioOnline;
  if (o.state === 'missing') {
    return menuPage(`<h1>Impresario</h1><div class="card">There's no game ${esc(o.code)}. Check the link, or <a href="${location.pathname}">start a new game</a>.</div>`);
  }
  if (o.state === 'lobby') return renderLobby(o);
  if (o.state !== 'join') {
    return menuPage(`<h1>Impresario</h1><div class="tagline">Connecting to game ${esc(o.code)}…</div>`);
  }
  const sit = (i) => { const name = typedName(); if (name !== null) o.join(i, name); };
  const rows = o.seats.map((kind, i) => {
    const taken = o.names[i];
    let right;
    if (kind !== 'human') right = `<span class="muted">${botName(o.code, i)} · ${SEAT_LABEL[kind] || kind} bot</span>`;
    else if (taken && o.connected[i]) right = `<span class="muted">${esc(taken)}</span>`;
    else if (taken) {
      right = `<span class="muted">${esc(taken)} (away${o.standIn[i] ? ', a bot is playing' : ''})</span>
        <button class="btn small" title="Play this seat from here; ${esc(taken)}'s old browser loses it" data-h="${on(() => sit(i))}">Take over</button>`;
    }
    else right = `<span class="muted">${o.standIn[i] ? 'Open, a bot is playing' : 'Open'}</span>
        <button class="btn small primary" data-h="${on(() => sit(i))}">Sit here</button>`;
    return `<div class="seat-row"><span class="dot" style="--pc:${pColor(i)}"></span><b style="width:28px">P${i + 1}</b><span class="spacer"></span>${right}</div>`;
  }).join('');
  return menuPage(`
      <h1>Impresario</h1>
      <div class="tagline">Online game <b>${esc(o.code)}</b>. This game has started. Pick a seat to play, or watch.</div>
      <div class="card"><h3>Your name</h3><input class="input" id="pname" maxlength="24" placeholder="Name" value="${esc(savedName())}"></div>
      <div class="card"><h3>Seats</h3><div style="display:flex;flex-direction:column;gap:10px">${rows}</div></div>
      <div class="row"><button class="btn big" data-h="${on(copyInvite)}">Copy invite link</button><span class="spacer"></span>
        <button class="btn big" data-h="${on(() => o.watch())}">Just watch</button></div>`);
}

// Hooks for online.js: show a game, play moves as they arrive, small updates.
window.impresarioShow = (next) => {
  stopPlayback();
  lastMoves = {}; // moves may have been missed; the log fills these in
  view = next;
  if (view) logSeen = view.log.length;
  render();
};
const pushQueue = [];
let pushing = false;
window.impresarioPush = async (next) => {
  pushQueue.push(next);
  if (pushing) return;
  pushing = true;
  try {
    while (pushQueue.length) {
      const n = pushQueue.shift();
      // Leave a step-through alone; the newest move shows when it ends.
      if (view && view.replay) { pushQueue.length = 0; break; }
      await playTrail(n, view ? view.log.length : 0);
    }
  } finally {
    pushing = false;
  }
};
window.impresarioPatch = (fn) => {
  if (view) fn(view);
  if (!playback) render();
};
window.impresarioToast = (msg) => toast(msg);

async function startGame() {
  const seed = setup.seed.trim();
  const req = { seats: setup.seats, shuffle: setup.shuffle, house_rules: setup.houseRules };
  if (seed !== '') req.seed = Number(seed);
  try {
    stopPlayback();
    const next = await api('/api/games', req);
    ui = freshUi();
    logSeen = 0;
    lastMoves = {};
    location.hash = next.id;
    await playTrail(next, 0);
  } catch (e) {
    toast(e.message);
  }
}

// ---------- feedback ----------
// A bug or an idea becomes a GitHub issue (crates/impresario-worker,
// feedback.rs). It's offered only once the site password has been entered. The
// dialog is outside #app, so other players' moves don't redraw what's typed.
let canReport = false;
const $feedback = document.getElementById('feedback');
const REPORT_KINDS = { bug: ['Bug', 'What happened?'], idea: ['Idea', 'What would you like?'] };
const PICTURE_SIDE = 2000; // pixels, on the longer side
const PICTURE_MAX = 1900000; // the server's limit, in base64
const report = { kind: 'bug', text: '', picture: null, busy: false, error: '' };

async function checkFeedback() {
  if (!window.impresarioCanHost || canReport) return;
  try { canReport = (await fetch('/api/feedback')).ok; } catch { return; }
  if (canReport && config && !playback) render();
}

function openFeedback() {
  report.error = '';
  drawFeedback();
  $feedback.showModal();
  typeFeedback();
}

// Carries on at the end of what's written.
function typeFeedback() {
  const el = document.getElementById('fb-text');
  el.focus();
  el.setSelectionRange(el.value.length, el.value.length);
}

function drawFeedback() {
  const { kind, text, picture, busy, error } = report;
  const off = busy ? 'disabled' : '';
  $feedback.innerHTML = `<form id="fb-form">
    <div class="fb-head"><h2 id="fb-title">Send feedback</h2><button type="button" class="btn small ghost" data-fb="close">Close</button></div>
    <div class="pick" role="group" aria-label="Kind"><span class="opts">${Object.entries(REPORT_KINDS).map(([k, [label]]) =>
      `<button type="button" data-fb="${k}" aria-pressed="${k === kind}">${label}</button>`).join('')}</span></div>
    <textarea class="input" id="fb-text" rows="6" maxlength="5000" required aria-label="${REPORT_KINDS[kind][1]}" placeholder="${REPORT_KINDS[kind][1]}" ${off}>${esc(text)}</textarea>
    ${picture ? `<div class="fb-shot"><img src="data:image/jpeg;base64,${picture}" alt="Your screenshot"><button type="button" class="btn small" data-fb="remove" ${off}>Remove</button></div>`
      : `<label class="btn fb-add">Add a screenshot<input type="file" id="fb-file" accept="image/*" ${off}></label>`}
    <div class="hint">Posted publicly on GitHub, without your name. Only people with the password can open the screenshot.</div>
    ${error ? `<div class="hint err" role="alert">${esc(error)}</div>` : ''}
    <button class="btn primary big" ${off}>${busy ? 'Sending…' : 'Send'}</button></form>`;
}

// As a JPEG in base64, small enough to send.
async function shrinkPicture(file) {
  const url = URL.createObjectURL(file);
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    for (let side = PICTURE_SIDE; side >= 500; side /= 2) {
      const k = Math.min(1, side / Math.max(img.naturalWidth, img.naturalHeight));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(img.naturalWidth * k));
      canvas.height = Math.max(1, Math.round(img.naturalHeight * k));
      const ctx = canvas.getContext('2d');
      ctx.fillStyle = '#fff'; // JPEG has no transparency
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      const data = canvas.toDataURL('image/jpeg', 0.85).split(',')[1];
      if (data && data.length <= PICTURE_MAX) return data;
    }
  } finally {
    URL.revokeObjectURL(url);
  }
  throw new Error('too big');
}

async function addPicture(file) {
  if (!file || report.busy) return;
  try {
    report.picture = await shrinkPicture(file);
    report.error = '';
  } catch {
    report.error = "That picture can't be used.";
  }
  drawFeedback();
}

// What the player is looking at, to find the position again.
function reportedGame() {
  if (!view) return '';
  const o = window.impresarioOnline;
  const step = view.replay ? view.replay.step : view.history_len;
  return `${o ? `online ${o.code}` : 'local'}, seed ${view.seed}, ${view.seats.length} players, round ${view.round}, ${phaseName(view.phase)}, move ${step}`;
}

async function sendFeedback() {
  if (report.busy || !report.text.trim()) return;
  report.busy = true;
  report.error = '';
  drawFeedback();
  try {
    const res = await fetch('/api/feedback', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ kind: report.kind, text: report.text, game: reportedGame(), screenshot: report.picture }),
    });
    if (res.ok) {
      report.text = '';
      report.picture = null;
      $feedback.close();
      toast('Sent. Thank you!');
    } else if (res.status === 401) {
      report.error = 'Your login has expired. Copy your text, then reload and enter the password again.';
    } else {
      report.error = (await res.json()).error;
    }
  } catch {
    report.error = "Couldn't reach the game server.";
  }
  report.busy = false;
  drawFeedback();
}

$feedback.addEventListener('submit', (e) => { e.preventDefault(); sendFeedback(); });
$feedback.addEventListener('input', (e) => { if (e.target.id === 'fb-text') report.text = e.target.value; });
$feedback.addEventListener('change', (e) => { if (e.target.id === 'fb-file') addPicture(e.target.files[0]); });
$feedback.addEventListener('paste', (e) => {
  const file = [...e.clipboardData.files].find((f) => f.type.startsWith('image/'));
  if (file) { e.preventDefault(); addPicture(file); }
});
// The game's keyboard shortcuts stay out of the dialog.
$feedback.addEventListener('keydown', (e) => e.stopPropagation());
$feedback.addEventListener('click', (e) => {
  const what = e.target.closest('[data-fb]')?.dataset.fb;
  if (e.target === $feedback || what === 'close') { $feedback.close(); return; }
  if (!what || report.busy) return;
  if (what === 'remove') report.picture = null; else report.kind = what;
  drawFeedback();
  typeFeedback();
});

// ---------- top bar ----------
function tracker() {
  const ph = phaseName(view.phase);
  const now = view.game_over ? PHASES.length : PHASES.indexOf(ph);
  const round = Math.min(view.round, view.num_rounds);
  const pips = Array.from({ length: view.num_rounds }, (_, i) =>
    `<span class="${i + 1 < round || view.game_over ? 'done' : i + 1 === round ? 'now' : ''}"></span>`).join('');
  const phases = PHASES.map((p, i) => `<span class="ph ${i < now ? 'done' : i === now ? 'now' : ''}"><i></i>${p}</span>`).join('');
  return `<div class="tracker"><div class="rnd"><span class="big">${view.game_over ? 'Game over' : `Round ${round}<small> / ${view.num_rounds}</small>`}</span><span class="pips">${pips}</span></div>
    <div class="phases">${phases}</div></div>`;
}
function topBar() {
  const unseen = view.log.slice(logSeen).filter((e) => e.kind === 'event').length;
  return `<div class="bar"><span class="brand">Impresario</span>${tracker()}<span class="spacer"></span>
    <button class="iconbtn" data-h="${on(togglePrograms)}" title="Programs for sale">Programs <kbd>P</kbd></button>
    <button class="iconbtn" data-h="${on(toggleMarkets)}" title="Tokens up for auction">Markets <kbd>M</kbd></button>
    <button class="iconbtn" data-h="${on(toggleLog)}" title="Log">Log ${unseen && !showLog ? `<span class="badge">${unseen > 99 ? '99+' : unseen}</span>` : ''}<kbd>L</kbd></button>
    ${supplyButton()}
    <span class="gamebtns">
      ${view.replay ? '' : `<button class="btn small" ${canUndo() ? `data-h="${on(undo)}"` : 'disabled'} title="Take back your last move (U)">Undo</button>
      <button class="btn small" ${view.history_len ? `data-h="${on(enterReplay)}"` : 'disabled'} title="Step through the game so far (R)">Replay</button>`}
      <details class="gamemenu" ${$app.querySelector('details.gamemenu[open]') ? 'open' : ''}><summary class="btn small" title="Seed ${view.seed}">Game ▾</summary><div class="gm-list">
        <button class="btn small ghost" data-h="${on(saveGame)}" title="Download this game as a file">Save to file</button>
        ${view.online ? `<button class="btn small ghost" data-h="${on(copyInvite)}">Copy invite link</button>
        <button class="btn small ghost" data-h="${on(leaveOnline)}">Leave game</button>` : `<button class="btn small ghost" data-h="${on(pickSaveFile)}" title="Open a saved game file">Load from file</button>
        <button class="btn small ghost" data-h="${on(newGame)}">New game</button>`}
        ${canReport ? `<button class="btn small ghost" data-h="${on(openFeedback)}">Send feedback</button>` : ''}
        ${houseNames(view.house_rules).map((n) => `<div class="muted">${n}</div>`).join('')}
        ${pickRow('speed', 'Animations', 'How moves are played back', SPEED_LABEL, speed)}
        ${themePick()}</div></details></span></div>`;
}

// What's left in the shared supply: the counts show on the button, and the
// panel under it lists the tokens still to be drawn, by type. It isn't a modal,
// so it can stay open while bidding or watching.
function supplyButton() {
  const medals = view.supply.medals;
  const total = rules().assets.total;
  const cells = Object.keys(TOKENS).filter((a) => total[a]).map((a) => {
    const left = view.bag_tokens[a] || 0;
    return `<span class="sup-cell ${left ? '' : 'out'}" title="${a}: ${left} of ${total[a]} left to draw">${tok(a)}<b>${left}</b><small>/ ${total[a]}</small></span>`;
  }).join('');
  const panel = `<div class="sup-panel"><div class="sup-row"><span class="sup-medal">${icon('medal')}</span><span>Medals</span><span class="spacer"></span><b>${medals}</b><small>/ ${rules().supply.medals}</small></div>
      <div class="sup-row"><span>Tiles left to draw</span><span class="spacer"></span><b>${view.bag_count}</b><small>/ ${sumMap(total)}</small></div>
      <div class="sup-grid">${cells}</div></div>`;
  return `<span class="supply"><button class="iconbtn ${showSupply ? 'open' : ''}" aria-expanded="${showSupply}" data-h="${on(toggleSupply)}" title="Left in the supply: ${medals} medals, ${view.bag_count} tiles to draw"><span class="word">Supply</span>
      <span class="sup-n">${icon('medal')}${medals}</span><span class="bag mini">${view.bag_count}</span><kbd>S</kbd></button>${showSupply ? panel : ''}</span>`;
}
function toggleSupply() {
  showSupply = !showSupply;
  render();
}

// ---------- save, load, undo, step through ----------
const canUndo = () => !view.replay && !view.online && view.history_len > 0 && view.seats.includes('human');

async function saveGame() {
  try {
    const saved = await api(`/api/games/${view.id}/save`);
    const blob = new Blob([JSON.stringify(saved, null, 1)], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    const stamp = new Date().toISOString().slice(0, 16).replace(/[:T]/g, '-');
    a.download = `impresario-${saved.seed}-${stamp}.json`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    toast(`Saved ${saved.history.length} moves`);
  } catch (e) {
    toast(e.message);
  }
}

function pickSaveFile() {
  let input = document.getElementById('loadfile');
  if (!input) {
    input = document.createElement('input');
    input.type = 'file';
    input.accept = '.json,application/json';
    input.id = 'loadfile';
    input.className = 'loadfile';
    document.body.appendChild(input);
  }
  input.value = '';
  input.click();
}

async function loadSaveFile(file) {
  try {
    const saved = JSON.parse(await file.text());
    if (!Array.isArray(saved.seats) || !Array.isArray(saved.history) || saved.seed === undefined) throw new Error('Not a saved Impresario game');
    await openLoaded({ seats: saved.seats, seed: saved.seed, history: saved.history, house_rules: saved.house_rules });
    toast(`Loaded ${saved.history.length} moves`);
  } catch (e) {
    toast(e.message);
  }
}

async function openLoaded(saved) {
  closeOdds();
  replaySeq++;
  stopPlayback();
  lastMoves = {};
  view = await api('/api/games/load', saved);
  ui = freshUi();
  showLog = false;
  showPrograms = false;
  logSeen = view.log.length;
  location.hash = view.id;
  render();
}

async function undo() {
  stopPlayback();
  lastMoves = {};
  try {
    view = await api(`/api/games/${view.id}/undo`, {});
    ui = freshUi();
    logSeen = Math.min(logSeen, view.log.length);
    render();
  } catch (e) {
    toast(e.message);
  }
}

async function enterReplay() {
  closeOdds();
  // In an online game still being played they would be advice.
  if (!view.online || view.game_over) odds = { seen: new Map(), pool: null, order: null, busy: new Set() };
  // Start one move back from now, so the first thing on screen is a change.
  await gotoStep(Math.max(0, view.history_len - 1));
}

async function gotoStep(step) {
  stopPlayback();
  const seq = ++replaySeq;
  try {
    const v = await api(`/api/games/${view.id}/step?step=${Math.max(0, step)}`);
    if (seq !== replaySeq) return;
    lastMoves = {}; // as of this step, not the live game: from the log
    view = v;
    scrubStep = null;
    ui = freshUi();
    showPrograms = false;
    logSeen = view.log.length;
    const held = document.activeElement?.id === 'wchart';
    render();
    if (held) document.getElementById('wchart')?.focus({ preventScroll: true });
    runOdds();
  } catch (e) {
    toast(e.message);
  }
}

// ---------- the replay's win chances ----------
// The chart is the replay's scrubber. Its lines are how often each player wins
// when bots play a position out with new luck. They are worked out while the
// replay is open: first the position on screen and the start of every phase,
// then every move, then the same again with more finishes. A finish number
// always gets the same luck, so moves compare fairly.
const ODDS_GAMES = 400; // finishes for the position on screen
const ODDS_LEVELS = [32, 96, 192]; // finishes for the rest of the line
const ODDS_SHOWN = 16; // finishes before a point is drawn: fewer would jump about
let scrubStep = null; // where a drag on the chart is, until it's let go

function closeOdds() {
  scrubStep = null;
  odds?.pool?.then((p) => p.close()).catch(() => {});
  odds = null;
}

// The web build plays in background workers; the local server plays for the page.
async function openOddsPool(id) {
  if (window.impresarioOdds) return window.impresarioOdds(await api(`/api/games/${id}/save`));
  const run = (lane, step, from, games) => api(`/api/games/${id}/odds?step=${step}&from=${from}&games=${games}`);
  return { lanes: 1, run, close: () => {} };
}

const tallyAt = (step) => {
  if (!odds.seen.has(step)) odds.seen.set(step, { wins: view.players.map(() => 0), games: 0, next: 0 });
  return odds.seen.get(step);
};
const shares = (step) => {
  const t = odds?.seen.get(step);
  return t && t.games >= ODDS_SHOWN ? t.wins.map((w) => w / t.games) : null;
};

// Every move, spread out first: each round of them halves the gaps.
function spreadSteps(total) {
  const seen = new Set();
  for (let gap = 64; gap >= 1; gap /= 2) for (let s = 0; s <= total; s += gap) seen.add(s);
  return seen.add(total);
}

// The next batch for a lane. The first one stays on the position on screen
// until it is as sharp as it gets; with only one, the line comes first.
function nextOdds(lane, lanes) {
  const { step, total, marks } = view.replay;
  const want = (steps, games) => {
    for (const s of steps) {
      const t = tallyAt(s);
      if (t.next < games) return [s, t];
    }
    return null;
  };
  const here = (games) => want([step], games);
  const line = () => {
    const starts = [...marks.map((m) => m.step), total];
    let job = want(starts, ODDS_LEVELS[0]);
    for (const games of ODDS_LEVELS) job ||= want(odds.order, games);
    return job;
  };
  if (lane === 0 && lanes > 1) return here(ODDS_GAMES) || line();
  return here(ODDS_LEVELS[0]) || line() || here(ODDS_GAMES);
}

// Puts every idle lane to work.
async function runOdds() {
  const o = odds;
  if (!o || !view.replay) return;
  o.order ||= [...spreadSteps(view.replay.total)];
  try {
    o.pool ||= openOddsPool(view.id);
    const pool = await o.pool;
    await Promise.all(Array.from({ length: pool.lanes }, async (_, lane) => {
      if (o.busy.has(lane)) return;
      o.busy.add(lane);
      while (o === odds && view.replay) {
        const job = nextOdds(lane, pool.lanes);
        if (!job) break;
        const [step, tally] = job;
        const from = tally.next;
        const games = pool.lanes > 1 && step !== view.replay.step ? 8 : 4;
        tally.next += games;
        const { wins } = await pool.run(lane, step, from, games);
        wins.forEach((w, i) => { tally.wins[i] += w; });
        tally.games += games;
        queueChart();
      }
      o.busy.delete(lane);
    }));
  } catch (e) {
    if (o !== odds) return;
    closeOdds();
    drawChart();
    toast(`Win chances aren't available: ${e.message}`);
  }
}

let chartQueued = false;
function queueChart() {
  if (chartQueued) return;
  chartQueued = true;
  requestAnimationFrame(() => { chartQueued = false; drawChart(); });
}

const CHART_PAD = 8;
const percent = (s) => `${Math.round(100 * s)}%`;

function drawChart() {
  const box = document.getElementById('wchart');
  if (!box || !view?.replay) return;
  const { total, marks } = view.replay;
  const cur = scrubStep ?? view.replay.step;
  const w = box.clientWidth;
  const h = box.clientHeight;
  const top = 20;
  const x = (s) => CHART_PAD + (s / total) * (w - 2 * CHART_PAD);
  const y = (v) => top + (1 - v) * (h - top - 3);
  const line = (x1, y1, x2, y2, cls) => `<line class="${cls}" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}"/>`;

  // Rounds are heavy lines with their number; the phases inside them faint ones.
  const spans = marks.map((m, k) => ({ ...m, end: marks[k + 1]?.step ?? total })).filter((m) => m.end > m.step);
  const rounds = [];
  spans.forEach((p) => {
    const last = rounds[rounds.length - 1];
    if (last?.round === p.round) last.end = p.end; else rounds.push({ round: p.round, step: p.step, end: p.end });
  });
  let svg = odds ? [0, .25, .5, .75, 1].map((v) => line(CHART_PAD, y(v), w - CHART_PAD, y(v), 'grid')).join('') : '';
  svg += spans.map((p) => (rounds.some((r) => r.step === p.step) ? '' : line(x(p.step), top, x(p.step), y(0), 'phase'))).join('');
  svg += rounds.map((r) => {
    const room = x(r.end) - x(r.step);
    const label = room > 58 ? `Round ${r.round}` : room > 20 ? `R${r.round}` : '';
    return `${line(x(r.step), 2, x(r.step), y(0), 'round')}<text class="rname" x="${x(r.step) + 6}" y="12">${label}</text>`;
  }).join('');

  if (odds) {
    const points = [];
    for (let s = 0; s <= total; s++) {
      const share = shares(s);
      if (share) points.push([s, share]);
    }
    view.players.forEach((_, i) => {
      const d = (list) => list.map(([s, v], k) => `${k ? 'L' : 'M'}${x(s).toFixed(1)} ${y(v[i]).toFixed(1)}`).join('');
      // The line is split at the playhead and fades past it.
      const after = points.findIndex(([s]) => s >= cur);
      let past = points;
      let ahead = [];
      if (after >= 0) {
        const [s1, v1] = points[after];
        const [s0, v0] = points[after - 1] || points[after];
        const f = s1 === s0 ? 1 : (cur - s0) / (s1 - s0);
        const here = cur >= s0 ? [cur, v1.map((v, k) => v0[k] + f * (v - v0[k]))] : null;
        past = here ? [...points.slice(0, after), here] : [];
        ahead = here ? [here, ...points.slice(after)] : points;
      }
      svg += `<path class="odds-line" style="--pc:${pColor(i)}" d="${d(past)}"/><path class="odds-line ahead" style="--pc:${pColor(i)}" d="${d(ahead)}"/>`;
    });
    svg += `<text class="half" x="${w - 10}" y="${y(.5) - 3}">50%</text>`;
  }

  const share = shares(cur);
  svg += line(x(cur), 0, x(cur), h, 'head') + `<circle class="knob" cx="${x(cur)}" cy="7" r="7"/>`;
  if (share) svg += share.map((v, i) => `<circle class="odds-dot" style="--pc:${pColor(i)}" cx="${x(cur)}" cy="${y(v)}" r="4"/>`).join('');
  box.innerHTML = `<svg width="${w}" height="${h}" aria-hidden="true">${svg}</svg>`;
  box.setAttribute('aria-valuenow', cur);
  box.setAttribute('aria-valuetext', `Move ${cur} of ${total}${share ? `. Win chances: ${share.map((v, i) => `${pName(i)} ${percent(v)}`).join(', ')}` : ''}`);
  const key = document.getElementById('wkey');
  if (key) {
    key.innerHTML = view.players.map((_, i) => `<span><span class="dot" style="--pc:${pColor(i)}"></span>${esc(pName(i))} <b>${share ? percent(share[i]) : '–'}</b></span>`).join('');
  }
}

// Which move is under the pointer, and the phase it's in.
function chartStep(box, clientX) {
  const r = box.getBoundingClientRect();
  const f = (clientX - r.left - CHART_PAD) / (r.width - 2 * CHART_PAD);
  return Math.round(Math.max(0, Math.min(1, f)) * view.replay.total);
}

function chartTip(box, clientX) {
  const tip = document.getElementById('wtip');
  const step = chartStep(box, clientX);
  const mark = view.replay.marks.filter((m) => m.step <= step).pop();
  const share = shares(step);
  const where = mark.phase === 'GameOver' ? 'Game over' : `Round ${mark.round} · ${mark.phase}`;
  const rows = share ? share.map((v, i) => [v, i]).sort((a, b) => b[0] - a[0])
    .map(([v, i]) => `<div><span><span class="dot" style="--pc:${pColor(i)}"></span>${esc(pName(i))}</span><b>${percent(v)}</b></div>`).join('') : '';
  tip.innerHTML = `<b>${where}</b> <span class="muted">· move ${step}</span>${rows}`;
  tip.hidden = false;
  const r = box.getBoundingClientRect();
  const at = clientX - r.left;
  tip.style.left = `${at + 14 + tip.offsetWidth > r.width ? at - 14 - tip.offsetWidth : at + 14}px`;
}

// Drag or click to move the replay; the position loads when it's let go.
document.addEventListener('pointerdown', (e) => {
  const box = e.target.closest('#wchart');
  if (!box || e.button !== 0) return;
  e.preventDefault();
  box.focus({ preventScroll: true });
  const move = (ev) => {
    scrubStep = chartStep(box, ev.clientX);
    const label = document.getElementById('replay-label');
    if (label) label.textContent = `Move ${scrubStep} / ${view.replay.total}`;
    drawChart();
  };
  const done = (ev) => {
    removeEventListener('pointermove', move);
    removeEventListener('pointerup', done);
    removeEventListener('pointercancel', done);
    // The playhead stays where it was dropped while that position loads.
    if (ev.type === 'pointerup' && view?.replay && scrubStep !== view.replay.step) { gotoStep(scrubStep); return; }
    scrubStep = null;
    if (view) render();
  };
  addEventListener('pointermove', move);
  addEventListener('pointerup', done);
  addEventListener('pointercancel', done);
  move(e);
});
document.addEventListener('pointermove', (e) => {
  const box = e.target.closest?.('#wchart');
  if (box && view?.replay) chartTip(box, e.clientX);
  else { const tip = document.getElementById('wtip'); if (tip) tip.hidden = true; }
});
addEventListener('resize', () => queueChart());

async function exitReplay() {
  closeOdds();
  replaySeq++;
  stopPlayback();
  try {
    view = await api(`/api/games/${view.id}`);
    ui = freshUi();
    logSeen = view.log.length;
    render();
  } catch (e) {
    toast(e.message);
  }
}

// Starts a new game from this position; the original stays as it was.
async function playFromHere() {
  try {
    const from = view.id;
    const step = view.replay.step;
    const saved = await api(`/api/games/${from}/save`);
    await openLoaded({ seats: saved.seats, seed: saved.seed, history: saved.history.slice(0, step), house_rules: saved.house_rules });
    toast(`Playing on from move ${step}. The original game is still at #${from}`);
  } catch (e) {
    toast(e.message);
  }
}

function phaseJump(dir) {
  const r = view.replay;
  const steps = r.marks.map((m) => m.step);
  const target = dir < 0 ? steps.filter((s) => s < r.step).pop() : steps.find((s) => s > r.step);
  gotoStep(target ?? (dir < 0 ? 0 : r.total));
}

function replayBar() {
  const r = view.replay;
  const ph = view.game_over ? 'Game over' : `Round ${Math.min(view.round, view.num_rounds)} · ${phaseName(view.phase)}`;
  const move = (m, label) => (m ? `<span>${label}</span><span class="who-chip" style="--pc:${pColor(m[0])}">${esc(pName(m[0]))}</span><b>${esc(named(m[1]))}</b>` : '');
  const b = (label, title, fn, ok) => `<button class="btn small" title="${title}" ${ok ? `data-h="${on(fn)}"` : 'disabled'}>${label}</button>`;
  return `<div class="replay">
    ${b('|◀', 'Start (Home)', () => gotoStep(0), r.step > 0)}
    ${b('◀◀', 'Previous phase (Shift+←)', () => phaseJump(-1), r.step > 0)}
    ${b('◀', 'Previous move (←)', () => gotoStep(r.step - 1), r.step > 0)}
    ${b('▶', 'Next move (→)', () => gotoStep(r.step + 1), r.step < r.total)}
    ${b('▶▶', 'Next phase (Shift+→)', () => phaseJump(1), r.step < r.total)}
    ${b('▶|', 'Latest (End)', () => gotoStep(r.total), r.step < r.total)}
    <span class="rlabel" id="replay-label">Move ${r.step} / ${r.total}</span><span class="muted">${ph}</span>
    ${odds ? '<div class="wkey" id="wkey"></div>' : ''}
    <span class="spacer"></span>
    ${b('Play from here', 'Start a new game from this position (the original is kept)', playFromHere, r.step < r.total)}
    <button class="btn small primary" data-h="${on(exitReplay)}" title="Back to the live game (Esc)">Back to game</button>
    <div class="ract">${move(r.last, 'Last:')}${r.last && r.next ? '<span class="spacer"></span>' : ''}${move(r.next, 'Next:')}</div>
    <div class="wwrap">
      <div class="wchart${odds ? '' : ' bare'}" id="wchart" role="slider" tabindex="0" aria-label="Move" aria-valuemin="0" aria-valuemax="${r.total}" aria-valuenow="${r.step}"></div>
      <div class="wtip" id="wtip" hidden></div>
    </div>
  </div>`;
}
// The two shops open at any time, whoever's turn it is.
function togglePrograms() {
  showPrograms = !showPrograms;
  showMarkets = false;
  render();
}
function toggleMarkets() {
  showMarkets = !showMarkets;
  showPrograms = false;
  render();
}
function toggleLog() {
  showLog = !showLog;
  if (!showLog) logSeen = view.log.length;
  render();
}

// ---------- ring board ----------
// Every rectangle whose border has as many squares as the board, kept to
// reasonable proportions; the one with the biggest squares wins.
function fitShape(W, H, g) {
  const sum = boardSize() / 2 + 2;
  const minSide = Math.max(4, Math.round(sum * 0.3));
  let best = null;
  for (let w = minSide; w <= sum - minSide; w++) {
    const h = sum - w;
    const s = Math.floor(Math.min((W - (w - 1) * g) / w, (H - (h - 1) * g) / h));
    if (!best || s > best.s || (s === best.s && w > best.w)) best = { w, h, s };
  }
  best.s = Math.max(24, Math.min(best.s, 130));
  return best;
}
// Square i on a w×h border, clockwise from the top-left corner.
function rectPos(i, w, h) {
  if (i < w - 1) return [0, i];
  if (i < w - 1 + h - 1) return [i - (w - 1), w - 1];
  if (i < 2 * (w - 1) + h - 1) return [h - 1, (w - 1) - (i - (w - 1) - (h - 1))];
  return [(h - 1) - (i - 2 * (w - 1) - (h - 1)), 0];
}
function arenaOwner(sq) {
  const N = boardSize();
  for (const p of view.players) {
    if ((sq - p.arena.start + N) % N < p.arena.len) return p.id;
  }
  return null;
}
function expansionSquare(arena, side) {
  const N = boardSize();
  return side === 'Left' ? (arena.start - 1 + N) % N : (arena.start + arena.len) % N;
}

const diceLeft = () => { const t = phaseBody(view.phase); return (t.used || []).flatMap((u, i) => (u ? [] : [i])); };
// The dice that are on: one, 'both' or null. The last die has to be used, so
// it's on by itself; before that nothing is until it's tapped.
function activeDie() {
  const left = diceLeft();
  if (left.length < 2) return left.length ? left[0] : null;
  return ui.die;
}
function toggleDie(i) {
  const left = diceLeft();
  if (left.length < 2) return;
  if (ui.die === null) ui.die = i;
  else if (ui.die === 'both') ui.die = left.find((j) => j !== i);
  else ui.die = ui.die === i ? null : 'both';
  ui.noble = null;
  drawRing();
}
// Spectators the nobles in your arena add to an event.
const nobleSpectators = (nobles) => nobles.reduce((sum, nb) => sum + (arenaOwner(nb.position) === me() ? rules().noble_spectators[nb.kind] : 0), 0);
// What a noble move changes for you: spectators in your arena, and a medal
// when a die lands it on a resting place.
function moveGain(noble, to) {
  const moved = view.nobles.map((nb, i) => (i === noble ? { ...nb, position: to } : nb));
  return {
    spectators: nobleSpectators(moved) - nobleSpectators(view.nobles),
    medal: !ui.medal && view.supply.medals > 0 && rules().noble_positions.some(([sq]) => sq === to),
  };
}
function gainTag({ spectators: s, medal }) {
  if (!s && !medal) return '';
  return `<span class="gain ${s < 0 ? 'down' : s ? '' : 'medal'}">${s ? `${s > 0 ? '+' : '−'}${Math.abs(s)}` : ''}${medal ? icon('medal') : ''}</span>`;
}
// Pointing at a move shows on the program cards what they'd score after it.
function previewGain(el) {
  const by = el ? Number(el.dataset.gain) : 0;
  document.querySelectorAll('.pscore[data-score]').forEach((p) => {
    p.classList.toggle('next', by !== 0);
    p.lastElementChild.textContent = Number(p.dataset.score) + by;
  });
}
// Where nobles can go now: {square: [{noble, label, action}]}, plus the nobles that can move.
function boardMoves() {
  const N = boardSize();
  const targets = {};
  const movable = new Set();
  const add = (noble, to, label, action) => {
    movable.add(noble);
    if (ui.noble !== null && ui.noble !== noble) return;
    (targets[to] ||= []).push({ noble, label, action });
  };
  if (!view.human_to_act) return { targets, movable };
  if (ui.medal) {
    for (const l of legalOf('MedalMoveNoble')) {
      const b = body(l.action);
      const pos = view.nobles[b.noble].position;
      add(b.noble, ((pos + b.delta) % N + N) % N, `${b.delta > 0 ? '+' : ''}${b.delta}`, l.action);
    }
    return { targets, movable };
  }
  const die = activeDie();
  const face = (i) => String(phaseBody(view.phase).dice[i]);
  for (const l of legalOf('MoveNoble', 'MoveNobleCombined')) {
    const b = body(l.action);
    if (die === null) break;
    // Two equal dice have the same moves, listed for the first of them only.
    const match = die === 'both' ? kind(l.action) === 'MoveNobleCombined' : kind(l.action) === 'MoveNoble' && face(b.die) === face(die);
    if (match) add(b.noble, (view.nobles[b.noble].position + b.distance) % N, `+${b.distance}`, l.action);
  }
  return { targets, movable };
}

function ringHtml(W, H, stage) {
  const g = 5;
  const { w, h, s } = fitShape(W, H, g);
  const N = boardSize();
  const rest = new Set(rules().noble_positions.map(([sq]) => sq));
  const { targets, movable } = boardMoves();
  const grow = {};
  for (const l of legalOf('ExpandArena')) grow[expansionSquare(view.players[me()].arena, body(l.action).side)] = l;
  const at = {};
  view.nobles.forEach((nb, i) => (at[nb.position] ||= []).push(i));
  let cells = '';
  for (let sq = 0; sq < N; sq++) {
    const [r, c] = rectPos(sq, w, h);
    const owner = arenaOwner(sq);
    const tg = targets[sq];
    const cls = ['sq', rest.has(sq) ? 'rest' : '', owner !== null ? 'arena' : '', tg ? 'target' : ''].join(' ');
    const title = `Square ${sq}${owner !== null ? ` · ${esc(pName(owner))}'s arena` : ''}${rest.has(sq) ? ' · resting place' : ''}`;
    const nobles = (at[sq] || []).map((i) => {
      const nb = view.nobles[i];
      const style = tileColors(NOBLES[nb.kind]);
      return movable.has(i)
        ? `<button class="noble ${ui.noble === i ? 'sel' : ''}" style="${style}" title="${nb.kind}" data-noble="${i}" data-h="${on(() => { ui.noble = ui.noble === i ? null : i; drawRing(); })}">${icon(nb.kind)}</button>`
        : `<span class="noble" style="${style}" title="${nb.kind}" data-noble="${i}">${icon(nb.kind)}</span>`;
    }).join('');
    const ghosts = (tg || []).map((t) => {
      const nb = view.nobles[t.noble];
      const gain = moveGain(t.noble, sq);
      return `<button class="gmove" data-gain="${gain.spectators}" title="Move ${nb.kind} ${t.label} to ${sq}" data-h="${on(() => act(t.action))}"><span class="noble" style="${tileColors(NOBLES[nb.kind])}">${icon(nb.kind)}</span>${tg.length > 1 || ui.noble === null ? '' : `<span class="d">${t.label}</span>`}${gainTag(gain)}</button>`;
    }).join('');
    const growBtn = grow[sq] ? `<button class="grow" style="--pc:${pColor(me())}" title="${esc(grow[sq].text)}" data-h="${on(() => act(grow[sq].action))}">+</button>` : '';
    cells += `<div class="${cls}" data-sq="${sq}" style="grid-row:${r + 1};grid-column:${c + 1};${owner !== null ? `--pc:${pColor(owner)}` : ''}" title="${title}"><span class="num">${sq}</span>${nobles ? `<span class="nobles">${nobles}</span>` : ''}${ghosts ? `<span class="ghosts">${ghosts}</span>` : ''}${growBtn}</div>`;
  }
  const inside = stage === null ? '' : `<div class="stage-wrap" style="grid-row:2/${h};grid-column:2/${w}">${stage}</div>`;
  return `<div class="ring" style="--s:${s}px;grid-template-columns:repeat(${w},${s}px);grid-template-rows:repeat(${h},${s}px)">${cells}${inside}</div>`;
}

// Draws the ring (and the stage) into #ring at whatever size it has.
function drawRing() {
  const el = document.getElementById('ring');
  if (!el || !view) return;
  const narrow = window.innerWidth < 900;
  const r = el.getBoundingClientRect();
  const stage = stageHtml();
  if (narrow) {
    const w = Math.min(r.width, document.documentElement.clientWidth - 24);
    el.innerHTML = `${ringHtml(w, w, null)}<div class="stage-out" style="--s:60px">${stage}</div>`;
  } else {
    el.innerHTML = ringHtml(r.width, r.height, stage);
  }
}

// ---------- the stage: one phase at a time ----------
function stageHtml() {
  const cur = view.current_player;
  const pc = pColor(cur ?? me());
  if (playback) return spectateStage();
  if (view.game_over) return `<div class="stage idle over">${gameOverInner()}</div>`;
  // An offer between others, or yours waiting for its answer, looks like one to you, minus the buttons.
  if (phaseName(view.phase) === 'Trading' && phaseBody(view.phase).offer && !view.human_to_act) {
    return `<div class="stage trade" style="--pc:${pc}">${tradingStage(() => [])}</div>`;
  }
  if (!view.human_to_act && !view.replay) {
    return `<div class="stage idle watch"><div class="thinking"><span class="who-chip" style="--pc:${pc}">${esc(pName(cur))}</span>${phaseName(view.phase) === 'Trading' ? 'is deciding what to trade' : ''}<span class="dots"><i></i><i></i><i></i></span></div>${watchScene()}</div>`;
  }
  const ph = phaseName(view.phase);
  const handled = new Set(['ExchangeMedalForCoins', 'ExchangeSpecialEventForMedal']);
  const take = (...kinds) => { kinds.forEach((k) => handled.add(k)); return legalOf(...kinds); };
  let inner = '';
  let cls = '';
  if (ph === 'Investing') inner = investingStage(take);
  else if (ph === 'Acquiring') inner = acquiringStage(take);
  else if (ph === 'Trading') { inner = tradingStage(take); cls = 'trade'; }
  else if (ph === 'Producing') inner = producingStage(take);
  else if (ph === 'Closing') inner = closingStage(take);
  // Anything this stage doesn't draw still gets a plain button.
  const rest = view.legal.filter((l) => !handled.has(kind(l.action)));
  const extra = rest.length ? `<div class="st-foot">${rest.map((l) => `<button class="btn small" data-h="${on(() => act(l.action))}">${esc(named(l.text))}</button>`).join('')}</div>` : '';
  return `<div class="stage ${cls}" style="--pc:${pc}">${inner}${extra}</div>`;
}

// While someone else decides: their roll, the latest moves, and the shops, to
// look at but not buy from.
function watchScene() {
  const none = () => [];
  const ph = phaseName(view.phase);
  if (ph === 'Acquiring') return `${acquiringStage(none)}${recentMoves()}`;
  const now = { Investing: () => investingStage(none, true), Producing: diceScene }[ph];
  return `${now ? now() : ''}${recentMoves()}<div class="st-row mkstrip">${view.markets.map((m, i) =>
    `<div class="mk ${m.length ? '' : 'empty'}" title="Market ${i + 1}" data-loc="m${i}">${m.map((a) => tok(a)).join('')}</div>`).join('')}</div>`;
}

// Investing: one tile per kind of investment, priced; programs open the list.
function investingStage(take, watching = false) {
  const inv = rules().investing;
  const buy = take('BuyProgram');
  const expand = take('ExpandArena');
  const ticket = take('BuySeasonTicket');
  const loge = take('BuildLoge');
  const special = take('PlaySpecialEvent');
  const medals = take('SpendMedalsForInvestment');
  const end = take('EndInvesting');
  const cheapest = Math.min(...view.programs_for_sale.map((id) => event(id).cost));
  const tile = (inner, label, price, list, onClick) => {
    const ok = list.length > 0;
    const h = ok ? on(onClick || (() => act(list[0].action))) : null;
    return `<button class="opt" ${ok ? `data-h="${h}"` : 'disabled'} title="${esc(ok ? list[0].text : label)}"><span class="oi">${inner}</span><span>${label}</span>${price !== '' ? `<span class="price">${price}</span>` : ''}</button>`;
  };
  const remaining = phaseBody(view.phase).remaining || 0;
  return `<div class="st-row">
      ${tile(arenaIcon({ size: rules().arena.squares_required_by_event_size.length - 1 }), 'Program', `${icon('coins')}${Number.isFinite(cheapest) ? `${cheapest}+` : '–'}`, watching ? [{ text: 'See the programs for sale' }] : buy, togglePrograms)}
      ${tile('<span class="plus">+</span>', 'Arena', `${icon('coins')}${rules().arena.expansion_cost}`, expand, expand.length > 1 ? () => toast('Click the + square on the board to pick a side') : null)}
      ${tile(icon('ticket'), 'Season ticket', `${icon('coins')}${inv.season_ticket_cost}`, ticket)}
      ${tile(icon('loge'), 'Loge', `${icon('coins')}${inv.emperor_loge_cost}`, loge)}
      ${special.length ? tile(icon('SpecialEvent'), 'Extra', '', special) : ''}
      ${medals.length ? tile(icon('medal'), 'Extra', `${icon('medal')}${inv.extra_investment_medal_cost}`, medals) : ''}
      ${watching ? '' : tile(`<span class="plus">${CHECK}</span>`, 'Done', '', end)}</div>
    ${watching ? '' : `<div class="st-row"><span class="purse" title="Your coins">${icon('coins')}${view.players[me()].coins}</span>
      ${remaining ? `<span class="remaining" title="${remaining} investment${remaining === 1 ? '' : 's'} left">${Array.from({ length: remaining }, () => '<i></i>').join('')}</span>` : ''}</div>`}`;
}

// Acquiring: markets as big tiles; pick one and an opening bid, or bid on the live auction.
function acquiringStage(take) {
  const ph = phaseBody(view.phase);
  const auction = ph.auction;
  const starts = take('StartAuction');
  const bids = take('Bid');
  const passBid = take('PassBid');
  const passInit = take('PassAuctions');
  const marketTile = (m, i, clickable) => {
    const content = m.length ? m.map((a) => tok(a)).join('') : '';
    // During an auction only the market being bid on is highlighted.
    const on_ = auction ? auction.market === i : ui.market === i;
    const cls = `mk ${m.length ? '' : 'empty'} ${on_ ? 'on' : ''}`;
    return clickable
      ? `<button class="${cls}" title="Market ${i + 1}" data-loc="m${i}" data-h="${on(() => { ui.market = i; drawRing(); })}">${content}</button>`
      : `<div class="${cls}" title="Market ${i + 1}" data-loc="m${i}">${content}</div>`;
  };
  if (auction) {
    const amounts = bids.map((l) => body(l.action).amount).sort((a, b) => a - b);
    const bidders = auction.in_bidding.map((inb, i) => `<span class="who-chip ${inb ? '' : 'out'}" style="--pc:${pColor(i)}">${esc(youOr(i))}</span>`).join('');
    // Every market stays in view so bidders can weigh what else is on offer.
    return `<div class="st-row">${view.markets.map((m, i) => marketTile(m, i, false)).join('')}</div>
      <div class="st-row"><span class="highbid" title="High bid">${icon('coins')}${auction.high_bid}</span><span class="who-chip" style="--pc:${pColor(auction.high_bidder)}">${esc(youOr(auction.high_bidder))}</span></div>
      <div class="st-row">${bidders}</div>
      <div class="st-row">${amounts.length ? `${stepper('bid', amounts)}<button class="btn primary big" data-h="${on(() => act({ Bid: { amount: ui.bid[bidKey('bid')] } }))}">Bid</button>` : ''}
        ${passBid.length ? `<button class="btn big" data-h="${on(() => act('PassBid'))}">Pass</button>` : ''}</div>`;
  }
  const openable = new Set(starts.map((l) => body(l.action).market));
  if (ui.market !== null && !openable.has(ui.market)) ui.market = null;
  if (ui.market === null && openable.size) ui.market = [...openable][0];
  const opening = starts.filter((l) => body(l.action).market === ui.market).map((l) => body(l.action).bid).sort((a, b) => a - b);
  return `<div class="st-row">${view.markets.map((m, i) => marketTile(m, i, openable.has(i))).join('')}</div>
    <div class="st-row">${opening.length ? `${stepper(`open${ui.market}`, opening)}<button class="btn primary big" data-h="${on(() => act({ StartAuction: { market: ui.market, bid: ui.bid[bidKey(`open${ui.market}`)] } }))}">Open auction</button>` : ''}
      ${passInit.length ? `<button class="btn big ghost" title="${esc(passInit[0].text)}" data-h="${on(() => act('PassAuctions'))}">Pass for the round</button>` : ''}
      <span class="bag" title="Tokens left to draw">${view.bag_count}</span></div>`;
}
// Amounts are remembered per position, so the next auction starts at its
// minimum. Online the old position is redrawn after your move and before it
// comes back, which would otherwise carry that auction's amount over.
const bidKey = (key) => `${key}@${view.history_len}`;
// A coin stepper over a sorted list of allowed values.
function stepper(name, values) {
  const key = bidKey(name);
  if (!values.includes(ui.bid[key])) ui.bid[key] = values[0];
  const i = values.indexOf(ui.bid[key]);
  const dec = on(() => { ui.bid[key] = values[Math.max(0, i - 1)]; drawRing(); });
  const inc = on(() => { ui.bid[key] = values[Math.min(values.length - 1, i + 1)]; drawRing(); });
  return `<span class="stepper"><button ${i === 0 ? 'disabled' : ''} data-h="${dec}">−</button><span>${icon('coins')}${ui.bid[key]}</span><button ${i === values.length - 1 ? 'disabled' : ''} data-h="${inc}">+</button></span>`;
}

// Trading: two panels side by side, one per player. Each shows whose it is, what
// they give and to whom, and what they keep. Your own panel is always on the left;
// between two other players, the one making the offer is.
function tradingStage(take) {
  const offer = phaseBody(view.phase).offer;
  const mine = me();
  take('AcceptTrade', 'RejectTrade', 'EndTrading');
  if (ui.trade) return tradeBuilder();
  if (offer && offer.to === mine && !view.replay) {
    const t = offer.terms;
    const accept = legalOf('AcceptTrade');
    const counter = () => {
      ui.trade = { to: offer.from, counter: true, was: offer, give: { ...t.receive }, giveCoins: t.receive_coins, receive: { ...t.give }, receiveCoins: t.give_coins };
      drawRing();
    };
    return `${offerHead(offer)}${dealPanels(offer)}${tradeFoot(`
      <button class="btn big no" data-h="${on(() => act('RejectTrade'))}">Reject</button>
      <button class="btn big" ${view.can_counter ? `data-h="${on(counter)}"` : 'disabled title="No counter-offers left this turn"'}>Counter</button>
      <button class="btn big yes" ${accept.length ? `data-h="${on(() => act('AcceptTrade'))}"` : 'disabled title="You can\'t accept these terms"'}>Accept</button>`)}`;
  }
  if (view.can_propose && ensureTrade()) return tradeBuilder();
  return offer ? `${offerHead(offer)}${dealPanels(offer)}${tradeFoot()}` : tradeFoot();
}
// A fresh offer to build whenever the human may propose one, to the player they
// last dealt with.
function ensureTrade() {
  if (!ui.trade && view.can_propose && phaseName(view.phase) === 'Trading') {
    const others = view.players.map((p) => p.id).filter((i) => i !== me());
    pickPartner(others.includes(lastPartner) ? lastPartner : others[0]);
  }
  return ui.trade;
}
// Starts over with another partner, keeping what you put on the table.
function pickPartner(i) {
  lastPartner = i;
  const { give = {}, giveCoins = 0 } = ui.trade || {};
  ui.trade = { to: i, counter: false, give, giveCoins, receive: {}, receiveCoins: 0 };
}
// Stepping through past moves shows every player by name, whoever was to act.
const isYou = (i) => !view.replay && youOr(i) === 'You';
// The name to use in a sentence: no "away" note, escaped.
const tradeName = (i, you = 'You') => (isYou(i) ? you : esc(pName(i).replace(/ · away$/, '')));
const tradeChip = (i, you) => `<span class="who-chip" style="--pc:${pColor(i)}"><span class="nm">${tradeName(i, you)}</span></span>`;
// Whose turn it is to trade, in order.
function orderStrip() {
  const now = (view.start_player + phaseBody(view.phase).turn) % n();
  const seats = Array.from({ length: n() }, (_, k) => (view.start_player + k) % n());
  return `<span class="order" title="Players trade in this order"><span class="muted">Turn order</span>${seats.map((i) =>
    `<span class="odot ${i === now ? 'now' : ''}" style="--pc:${pColor(i)}">${tradeName(i)}</span>`).join('<span class="osep">›</span>')}</span>`;
}
// A trade move being played can end the phase, and then there is no order to show.
const tradeFoot = (buttons = '') => `<div class="trow tfoot">${phaseName(view.phase) === 'Trading' ? orderStrip() : ''}<span class="spacer"></span>${buttons}</div>`;
const tradeable = (map) => Object.fromEntries(Object.entries(map).filter(([a]) => !UNTRADEABLE.has(a)));
// A hand: one tile per token in a row. `click(asset)` makes tiles buttons.
function handRow(map, click, verb = '') {
  const list = entries(map);
  if (!list.length) return '<span class="muted">No tokens</span>';
  return `<span class="hand">${list.map(([a, k]) => `<span class="hgrp">${Array.from({ length: k }, () => (click
    ? `<button class="tokbtn" title="${verb} ${a}" data-h="${on(() => click(a))}">${tok(a)}</button>` : tok(a))).join('')}</span>`).join('')}</span>`;
}
// One player's side of a deal. `o`: label (what the tray holds), gives and coins
// (what's in it), net (coins they gain), hand and handLabel; while building also
// take, put and step, to move tokens and coins.
function tradeSide(i, o) {
  const p = view.players[i];
  const items = entries(o.gives).flatMap(([a, k]) => Array.from({ length: k }, () => (o.take
    ? `<button class="tokbtn" title="Take back ${a}" data-h="${on(() => o.take(a))}">${tok(a)}</button>` : tok(a)))).join('');
  const coins = o.step
    ? `<span class="cstep"><button title="Fewer coins" ${o.coins <= 0 ? 'disabled' : `data-h="${on(() => o.step(-1))}"`}>−</button><span>${icon('coins')}${o.coins}</span><button title="More coins" ${o.coins >= p.coins ? 'disabled' : `data-h="${on(() => o.step(1))}"`}>+</button></span>`
    : o.coins ? `<span class="cpile">${icon('coins')}${o.coins}</span>` : '';
  return `<div class="tside" style="--pc:${pColor(i)}">
    <div class="tsh">${tradeChip(i)}<span class="spacer"></span><span class="tcoins" title="${o.net ? 'Coins now, and after this trade' : 'Coins'}">${icon('coins')}${p.coins}${o.net ? `<span class="after">→ ${p.coins + o.net}</span>` : ''}</span></div>
    <div class="tgive"><div class="tlabel">${o.label}</div><div class="tray">${items || (o.coins && !o.step ? '' : '<span class="muted">Nothing</span>')}${coins}</div></div>
    <div class="tkeep"><span class="tlabel">${o.handLabel}</span>${handRow(o.hand, o.put, o.verb)}</div></div>`;
}
const swapIcon = '<div class="tswap" aria-hidden="true">⇄</div>';
// An offer as two panels. `state` is open, accepted (the tokens have already
// changed hands) or rejected (they never will).
function dealPanels(o, state = 'open') {
  const t = o.terms;
  const flip = isYou(o.to);
  const verb = (i) => ({ open: isYou(i) ? 'give' : 'gives', accepted: 'gave', rejected: 'would have given' }[state]);
  const side = (i, to, gives, coins, gets) => tradeSide(i, {
    label: `<b>${tradeName(i)}</b> ${verb(i)} <b>${tradeName(to, 'you')}</b>`,
    gives, coins,
    net: state === 'open' ? gets - coins : 0,
    hand: tradeable(state === 'open' ? subtract(view.players[i].assets, gives) : view.players[i].assets),
    handLabel: state === 'open' ? (isYou(i) ? 'You keep' : 'Keeps') : state === 'accepted' ? 'Now has' : 'Still has',
  });
  const from = side(o.from, o.to, t.give, t.give_coins, t.receive_coins);
  const to = side(o.to, o.from, t.receive, t.receive_coins, t.give_coins);
  return `<div class="tdeal ${state}">${flip ? to : from}${swapIcon}${flip ? from : to}</div>`;
}
// Who is offering to whom, and who has to answer.
function offerHead(o) {
  const ph = phaseBody(view.phase);
  const counter = o.from !== (view.start_player + ph.turn) % n();
  const verb = `${counter ? 'make' : 'offer'}${isYou(o.from) ? '' : 's'} ${tradeChip(o.to, 'you')} a ${counter ? 'counter-offer' : 'trade'}`;
  const wait = isYou(o.to) ? '<span class="stamp wait mine">Your answer?</span>' : `<span class="stamp wait">Waiting for ${tradeName(o.to)}</span>`;
  return `<div class="thead">${tradeChip(o.from)} ${verb}${wait}</div>`;
}
function tradeBuilder() {
  const tr = ui.trade;
  const mine = me();
  const them = tr.to;
  const add = (side) => (a) => { tr[side][a] = (tr[side][a] || 0) + 1; drawRing(); };
  const remove = (side) => (a) => { tr[side][a] -= 1; if (!tr[side][a]) delete tr[side][a]; drawRing(); };
  const coins = (key, max) => (d) => { tr[key] = Math.max(0, Math.min(max, tr[key] + d)); drawRing(); };
  const terms = { give: tr.give, give_coins: tr.giveCoins, receive: tr.receive, receive_coins: tr.receiveCoins };
  const mini = (assets, c) => `${entries(assets).flatMap(([a, k]) => Array.from({ length: k }, () => tok(a, 'sm'))).join('')}${c ? `<span class="cpile">${icon('coins')}${c}</span>` : ''}` || 'nothing';
  const head = tr.counter
    ? `<div class="thead">Your counter-offer to ${tradeChip(them)}<span class="was">They offered ${mini(tr.was.terms.give, tr.was.terms.give_coins)} for your ${mini(tr.was.terms.receive, tr.was.terms.receive_coins)}</span></div>`
    : `<div class="thead">Offer a trade to ${view.players.map((p) => p.id).filter((i) => i !== mine).map((i) =>
      `<button class="pdot ${them === i ? 'on' : ''}" style="--pc:${pColor(i)}" aria-pressed="${them === i}" data-h="${on(() => { if (i !== them) { pickPartner(i); render(); } })}">${tradeName(i)}</button>`).join('')}</div>`;
  const empty = !sumMap(tr.give) && !sumMap(tr.receive) && !tr.giveCoins && !tr.receiveCoins;
  const done = legalOf('EndTrading');
  const name = tradeName(them);
  return `${head}<div class="tdeal">${tradeSide(mine, {
    label: `<b>You</b> give <b>${name}</b>`, gives: tr.give, coins: tr.giveCoins, net: tr.receiveCoins - tr.giveCoins,
    hand: subtract(tradeable(view.players[mine].assets), tr.give), handLabel: 'Tap to give', verb: 'Give',
    put: add('give'), take: remove('give'), step: coins('giveCoins', view.players[mine].coins),
  })}${swapIcon}${tradeSide(them, {
    label: `<b>${name}</b> gives <b>you</b>`, gives: tr.receive, coins: tr.receiveCoins, net: tr.giveCoins - tr.receiveCoins,
    hand: subtract(tradeable(view.players[them].assets), tr.receive), handLabel: 'Tap to ask', verb: 'Ask for',
    put: add('receive'), take: remove('receive'), step: coins('receiveCoins', view.players[them].coins),
  })}</div>${tradeFoot(`
    ${tr.counter ? `<button class="btn big ghost" data-h="${on(() => { ui.trade = null; drawRing(); })}">Back</button>` : done.length ? `<button class="btn big ghost" data-h="${on(() => act('EndTrading'))}">Done trading</button>` : ''}
    <button class="btn primary big" ${empty ? 'disabled' : `data-h="${on(() => act(tr.counter ? { CounterTrade: { terms } } : { ProposeTrade: { to: them, terms } }))}"`}>${tr.counter ? 'Send counter-offer' : `Send offer to <span class="nm">${name}</span>`}</button>`)}`;
}

// Producing: dice (Roman numerals) turn on and off, and those that are on pick
// which moves the board shows: both on moves one noble by their total. Program
// cards produce once the dice are used.
function producingStage(take) {
  const ph = phaseBody(view.phase);
  const mine = me();
  take('MoveNoble', 'MoveNobleCombined');
  const rollNow = take('RollDice');
  const medalMoves = take('MedalMoveNoble');
  const produce = take('ProduceEvent', 'ProduceFinalEvent');
  const skip = take('SkipEvent');
  const die = activeDie();
  const dieBtn = (face, i) => {
    const used = ph.used[i];
    const txt = roman(face);
    const lit = !used && (die === i || die === 'both');
    return `<button class="bigdie ${used ? 'used' : ''} ${lit ? 'on' : ''}" aria-pressed="${lit}" ${used ? 'disabled' : `data-h="${on(() => toggleDie(i))}"`} title="${used ? 'Used' : `Move ${Array.isArray(face) ? face.join(', ') : face}`}"><span class="roman ${txt.length > 3 ? 'long' : ''}">${txt}</span></button>`;
  };
  // Once every die is used they only take room from the programs.
  const dice = ph.rolled && !ph.used.every(Boolean) ? `<div class="dicepair toggles ${die === null ? 'none' : ''}">${ph.dice.map(dieBtn).join('')}</div>` : '';
  // Before the roll the dice are blank, and medals can still move nobles.
  const { loge_count, base_count } = rules().dice;
  const roll = rollNow.length ? `<button class="rollbtn" data-h="${on(() => act('RollDice'))}">
    <span class="dicepair">${'<span class="bigdie"></span>'.repeat(view.players[mine].loge ? loge_count : base_count)}</span><span class="btn primary big">Roll</span></button>` : '';
  // Medals to spend on the event (each adds spectators). In the last round the
  // engine spends them all, SpecialEvent tokens included.
  const lastRound = view.round >= view.num_rounds;
  const medalValues = lastRound ? [] : [...new Set(produce.map((l) => body(l.action).medals))].sort((a, b) => a - b);
  if (!medalValues.includes(ui.medals)) ui.medals = medalValues[0] ?? 0;
  const spend = lastRound ? medalsIn(produce[0]?.text || '') : ui.medals;
  // Produced programs stay here: an event can be produced again.
  const cards = view.players[mine].programs.map((pr) => {
    const ev = event(pr.id);
    const options = produce.filter((l) => body(l.action).program === pr.id);
    const l = options.find((x) => body(x.action).medals === spend) || options[0];
    const missing = missingFor(ev, view.players[mine].assets);
    // Before the event can be produced: what it would score as things stand.
    const score = l ? spectatorsIn(l.text) : ph.rolled || ui.medal ? view.event_scores[pr.id] : undefined;
    const inner = `<span class="pt"><span class="pno sm">${ev.id}</span>${arenaIcon(ev)}<b>${esc(ev.name)}</b></span>
      ${falloff(ev, missing <= ev.penalty_scores.length ? missing : null)}${needRow(ev, view.players[mine].assets, 'sm')}
      ${score === undefined ? '' : `<span class="pscore" data-score="${score}">${icon('spectators')}<span>${score}</span></span>`}`;
    return l ? `<button class="pcard" title="${esc(named(l.text))}" data-h="${on(() => act(l.action))}">${inner}</button>` : `<div class="pcard off">${inner}</div>`;
  }).join('');
  const medalPick = (lastRound ? !spend : medalValues.length < 2) ? ''
    : lastRound ? `<span class="medalpick">${icon('medal')}<b>${spend}</b></span><span class="muted">${spend === 1 ? 'Your medal is' : 'All your medals are'} counted in the scores</span>`
      : `<span class="medalpick">${icon('medal')}${stepperPlain(medalValues)}</span>`;
  const tools = [
    medalMoves.length ? `<button class="btn small ${ui.medal ? 'primary' : ''}" title="Spend a medal to move a noble" data-h="${on(() => { ui.medal = !ui.medal; ui.noble = null; drawRing(); })}">${icon('medal')} move</button>` : '',
    medalPick,
    skip.length ? `<button class="btn small ghost" data-h="${on(() => act('SkipEvent'))}">Skip</button>` : '',
  ].join('');
  return `<div class="prod">${roll}${dice}<div class="pcards">${cards || ''}</div></div>${tools.trim() ? `<div class="st-foot pinned">${tools}</div>` : ''}`;
}
function stepperPlain(values) {
  const i = values.indexOf(ui.medals);
  const dec = on(() => { ui.medals = values[Math.max(0, i - 1)]; drawRing(); });
  const inc = on(() => { ui.medals = values[Math.min(values.length - 1, i + 1)]; drawRing(); });
  return `<span class="stepper"><button ${i === 0 ? 'disabled' : ''} data-h="${dec}">−</button><span>${ui.medals}</span><button ${i === values.length - 1 ? 'disabled' : ''} data-h="${inc}">+</button></span>`;
}

// Closing: this round's events as a podium, then the discard or the donation.
function closingStage(take) {
  const ph = phaseBody(view.phase);
  const discards = take('DiscardAsset');
  const requests = take('RequestAsset');
  const results = view.players.map((p) => [p.id, p.last_event && p.last_event.round === view.round ? p.last_event.spectators : 0])
    .sort((a, b) => b[1] - a[1]);
  const top = Math.max(1, results[0][1]);
  const podium = `<div class="podium">${results.map(([i, s]) => `<div class="step" style="--pc:${pColor(i)};--h:${s / top}">
    <span class="who">${esc(youOr(i))}</span><span class="bar">${ph.podium_winner === i ? icon('podium') : ''}<b>${s || '–'}</b></span></div>`).join('')}</div>`;
  const pick = (list) => `<span class="toks bigtoks">${list.map((l) => `<button class="tokbtn" title="${esc(named(l.text))}" data-h="${on(() => act(l.action))}">${tok(body(l.action).asset)}</button>`).join('')}</span>`;
  return `${podium}
    ${discards.length ? `<div class="st-row"><span class="muted">Discard one</span>${pick(discards)}</div>` : ''}
    ${requests.length ? `<div class="st-row"><span class="who-chip" style="--pc:${pColor(ph.podium_winner)}">${esc(pName(ph.podium_winner))}</span><span class="muted">gives you one</span>${pick(requests)}</div>` : ''}`;
}

// The final ranking as a table of where the points came from. A final score
// is one event, the player's best, so its sources add up to the total. The
// stage is wide and short, so there each player is a row; on a phone each is
// a column.
const SCORE_PARTS = [
  ['base', 'Program', 'The program itself, less for missing tokens'],
  ['previous_programs', 'Earlier programs', 'Other programs produced before it'],
  ['season_tickets', 'Season tickets', ''],
  ['stars', 'Star awards', 'Stars held for tokens the event used'],
  ['nobles', 'Nobles', 'Nobles in the arena'],
  ['podiums', 'Podiums', ''],
  ['medals', 'Medals', 'Medals spent on the event'],
];
// What to do after a game. Online, the first player to press Play again opens
// a waiting room with the same group; the others then join it.
function againButtons() {
  const small = (label, fn, cls = '') => `<button class="btn small ${cls}" data-h="${on(fn)}">${label}</button>`;
  if (view.replay) return '';
  if (!view.online) return small('Play again', playAgainLocal, 'primary') + small('New game', newGame);
  const o = window.impresarioOnline;
  const next = o.again ? small(o.seat === null ? 'Watch next game' : `Join ${esc(o.again.name || 'the')}${o.again.name ? "'s" : ''} next game`, () => o.playAgain(), 'primary')
    : o.seat !== null ? small('Play again', () => o.playAgain(), 'primary') : '';
  return next + small('Leave', newGame);
}
// The same players again, with a new seed.
function playAgainLocal() {
  setup.seats = [...view.seats];
  setup.houseRules = [...view.house_rules];
  setup.seed = '';
  startGame();
}
function gameOverInner() {
  const wide = window.innerWidth >= 900; // as in drawRing
  const across = wide ? 'col' : 'row'; // what a source of points heads
  const nil = '<td class="nil">–</td>';
  const again = `<div class="again">${againButtons()}</div>`;
  const heads = [
    `<td>${wide ? again : ''}</td>`,
    `<th scope="${across}">Best event</th>`,
    ...SCORE_PARTS.map(([, label, tip]) => `<th scope="${across}" title="${tip}">${label}</th>`),
    `<th scope="${across}" class="ftotal">Total</th>`,
  ];
  const lines = view.ranking.map((i) => {
    const entry = view.log.findLast((e) => e.best && e.best.player === i);
    const b = entry ? entry.best.breakdown : {};
    const ev = entry && event(entry.best.program);
    return [
      `<th scope="${wide ? 'row' : 'col'}" class="fwho" style="--pc:${pColor(i)}" title="${esc(youOr(i))} (${seatLabel(i)})"><span class="fname">${esc(youOr(i))}</span></th>`,
      ev ? `<td class="fev" title="${esc(ev.name)}, round ${entry.round}"><span class="pno xs">${ev.id}</span><span class="evname">${esc(ev.name)}</span></td>` : nil,
      ...SCORE_PARTS.map(([key]) => (b[key] ? `<td>${b[key]}${key === 'base' && b.missing_assets ? ` <small>${b.missing_assets} missing</small>` : ''}</td>` : nil)),
      `<td class="ftotal">${view.players[i].best_score}</td>`,
    ];
  });
  const grid = [heads, ...lines];
  const rows = wide ? grid : heads.map((_, r) => grid.map((line) => line[r]));
  return `<table class="final ${wide ? 'wide' : ''}">${rows.map((r) => `<tr>${r.join('')}</tr>`).join('')}</table>${wide ? '' : again}`;
}

// ---------- bench ----------
function extras(p) {
  return `${p.loge ? `<span title="Emperor's loge">${icon('loge')}</span>` : ''}${repeatIcon('ticket', p.season_tickets, 'season tickets')}${repeatIcon('medal', p.medals, 'medals')}${repeatIcon('podium', p.podiums, 'podiums')}`;
}
// A held program: the tokens it needs (faded: not held) and its spectator
// fall-off with the score the owner would get now highlighted; the arena
// outline turns red when the owner's arena is too small.
// Produced ones (ticked) show the same, since an event can be produced again.
function programRow(pr, owner) {
  const ev = event(pr.id);
  const p = view.players[owner];
  const missing = missingFor(ev, p.assets);
  const cur = missing <= ev.penalty_scores.length ? missing : null;
  const small = p.arena.len < rules().arena.squares_required_by_event_size[ev.size];
  return `<div class="prow detail ${pr.produced ? 'done' : ''}" data-prog="${pr.id}" title="${esc(ev.name)}${pr.produced ? ' (produced)' : ''}">
    <div class="pr1"><span class="pno sm">${ev.id}</span><span class="${small ? 'too-small' : ''}" title="${small ? 'Arena too small' : ''}">${arenaIcon(ev)}</span><b>${esc(ev.name)}</b>${pr.produced ? CHECK : ''}${falloff(ev, cur, true)}</div>
    ${needRow(ev, p.assets, 'xs')}</div>`;
}
function anytimeButtons() {
  if (!view.human_to_act) return '';
  const ex = legalOf('ExchangeMedalForCoins', 'ExchangeSpecialEventForMedal');
  return ex.length ? `<span class="anytime">${ex.map((l) => `<button class="btn small" title="${esc(named(l.text))}" data-h="${on(() => act(l.action))}">${
    kind(l.action) === 'ExchangeMedalForCoins' ? `${icon('medal')}→${icon('coins')}` : `${icon('SpecialEvent')}→${icon('medal')}`}</button>`).join('')}</span>` : '';
}
function mySeat(i) {
  const p = view.players[i];
  return `<div class="seat me ${view.current_player === i ? 'turn' : ''} ${acted(i)}" style="--pc:${pColor(i)}" data-seat="${i}">
    <div class="col-a"><div class="sh"><span class="dot"></span><b>${esc(youOr(i))}</b><span class="muted kind">${esc(pName(i))}${view.start_player === i ? ' · starts' : ''}</span><span class="spacer"></span><span class="best" title="Best event" data-best="${i}">${icon('spectators')}${p.best_score}</span></div>
      <div class="sm"><span class="coins" title="Coins" data-coins="${i}">${icon('coins')}${p.coins}</span><span class="ex">${extras(p)}</span><span>arena ${p.arena.len}</span><span class="spacer"></span>${anytimeButtons()}</div>
      ${seatToks(i, 'sm')}</div>
    <div class="col-b">${youOr(i) === 'You' ? '' : lastMoveLine(i)}${[...p.programs].sort((a, b) => a.produced - b.produced).map((pr) => programRow(pr, i)).join('')}</div></div>`;
}
function oppSeat(i) {
  const p = view.players[i];
  const ph = phaseName(view.phase);
  const offer = ph === 'Trading' ? phaseBody(view.phase).offer : null;
  const partner = (ui.trade && ui.trade.to === i) || (offer && (offer.from === i || offer.to === i));
  const pickable = ui.trade && !ui.trade.counter;
  const pills = p.programs.map((pr) => { const ev = event(pr.id); return `<span class="ppill ${pr.produced ? 'done' : ''}" data-prog="${pr.id}" title="${ev.id} · ${esc(ev.name)}"><span class="pno xs">${ev.id}</span>${pr.produced ? CHECK : arenaIcon(ev)}</span>`; }).join('');
  return `<div class="seat opp ${view.current_player === i ? 'turn' : ''} ${partner ? 'partner' : ''} ${acted(i)}" style="--pc:${pColor(i)}" data-seat="${i}" ${pickable ? `data-h="${on(() => { if (ui.trade.to !== i) { pickPartner(i); render(); } })}"` : ''}>
    <div class="sh"><span class="dot"></span><b>${esc(pName(i))}</b><span class="muted kind">${seatLabel(i)}${view.start_player === i ? ' · starts' : ''}</span><span class="spacer"></span><span class="best" title="Best event" data-best="${i}">${icon('spectators')}${p.best_score}</span></div>
    <div class="sm"><span class="coins" title="Coins" data-coins="${i}">${icon('coins')}${p.coins}</span><span class="ex">${extras(p)}</span><span class="spacer"></span><span class="ppills">${pills}</span></div>
    ${seatToks(i, 'xs')}${lastMoveLine(i)}
    <div class="pop">${[...p.programs].sort((a, b) => a.produced - b.produced).map((pr) => programRow(pr, i)).join('')}</div></div>`;
}
function bench() {
  const mine = me();
  const seats = view.players.map((p) => p.id); // in player order, mine wider
  const cols = seats.map((i) => `minmax(0, ${i === mine ? 2.6 : 1}fr)`).join(' ');
  return `<div class="bench" style="--cols:${cols}">${seats.map((i) => (i === mine ? mySeat(i) : oppSeat(i))).join('')}</div>`;
}

// ---------- programs for sale ----------
function programsModal() {
  const mine = view.players[me()];
  const buyable = new Map(legalOf('BuyProgram').map((l) => [body(l.action).program, l]));
  const rows = view.programs_for_sale.map(event).map((ev) => {
    const l = buyable.get(ev.id);
    const inner = `<span class="pno">${ev.id}</span><span class="cost">${icon('coins')}${ev.cost}</span>
      <span class="t">${esc(ev.name)}${arenaIcon(ev)}</span>${falloff(ev)}
      <span class="hold">hold <b>${matched(ev, mine.assets)}</b>/${ev.requirements.length}</span>${needRow(ev, mine.assets, 'sm')}`;
    return l
      ? `<button class="plist-row" title="${esc(named(l.text))}" data-h="${on(() => act(l.action))}">${inner}</button>`
      : `<div class="plist-row ${ev.cost > mine.coins ? 'dim' : ''}">${inner}</div>`;
  }).join('');
  return `<div class="modal" data-h="${on(togglePrograms)}"><div class="panel" data-stop>
    <div class="mhead"><h2>Programs for sale</h2><span class="muted">${view.programs_for_sale.length} left</span><span class="spacer"></span>
      ${buyable.size ? '<span class="hint">Click one to buy it</span>' : ''}<button class="btn small ghost" data-h="${on(togglePrograms)}">Close <kbd>Esc</kbd></button></div>
    <div class="plist-head"><span>No.</span><span>Cost</span><span>Program</span><span class="falloff head">${[0, 1, 2, 3, 4, 5, 6].map((k) => `<span>${k}</span>`).join('')}</span><span></span></div>
    <div class="plist-head" style="padding-top:0;border:0;margin-top:-4px"><span></span><span></span><span></span><span style="text-transform:none;letter-spacing:0">${icon('spectators')} spectators by tokens missing</span><span></span></div>
    <div class="plist-body">${rows || '<div class="hint" style="padding:12px">Sold out</div>'}</div>
    <div class="plist-foot"><span>Faded tokens: ones you don't hold</span><span>Programs can be bought while investing</span></div></div></div>`;
}

// ---------- markets ----------
function marketsModal() {
  const rows = view.markets.map((m, i) => `<div class="mlist-row"><span class="muted">Market ${i + 1}</span><span class="mrow">${m.map((a) => tok(a)).join('') || '<span class="muted">Empty</span>'}</span></div>`).join('');
  return `<div class="modal" data-h="${on(toggleMarkets)}"><div class="panel narrow" data-stop>
    <div class="mhead"><h2>Markets</h2><span class="spacer"></span><button class="btn small ghost" data-h="${on(toggleMarkets)}">Close <kbd>Esc</kbd></button></div>
    <div class="plist-body">${rows}</div>
    <div class="plist-foot"><span>${view.bag_count} tokens left to draw</span><span>Markets are auctioned while acquiring</span></div></div></div>`;
}

// ---------- log ----------
function logDrawer() {
  const lines = view.log.map((e) => `<div class="e ${e.kind} ${e.n >= logSeen && e.kind === 'event' ? 'new' : ''}">${esc(named(e.text))}</div>`).join('');
  return `<div class="drawer"><div class="row"><b>Log</b><span class="spacer"></span><span class="hint">seed ${view.seed}</span><button class="btn small ghost" data-h="${on(toggleLog)}">Close <kbd>L</kbd></button></div><div class="log" id="log">${lines}</div></div>`;
}

function newGame() {
  if (window.impresarioOnline) { leaveOnline(); return; }
  replaySeq++;
  closeOdds();
  stopPlayback();
  showSupply = false;
  lastMoves = {};
  view = null;
  showLog = false;
  showPrograms = false;
  showMarkets = false;
  history.replaceState(null, '', location.pathname);
  render();
}

// ---------- playback: each move the server applied, one at a time ----------
// A response to an action carries a `trail`: one frame per action applied
// (the human's own, then every bot move up to the next human decision), each
// with the events it caused and the state after it. The page shows the frames
// in turn with a caption and animations, then the final view.
function setSpeed(s) {
  speed = s in SPEEDS ? s : 'normal';
  try { localStorage.setItem('impresario.speed', speed); } catch { /* storage blocked */ }
  if (speed === 'off') skipPlayback();
  else if (playback) drawRing();
}
function stopPlayback() {
  playSeq++;
  if (playback) {
    const wake = playback.wake;
    playback = null;
    if (wake) wake();
  }
}
function skipPlayback() {
  if (!playback) return;
  playback.skipped = true;
  if (playback.wake) playback.wake();
}
function pause(ms) {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    playback.wake = () => { clearTimeout(t); resolve(); };
  });
}
const evKinds = (f) => f.events.map(kind);
const SLOW_EVENTS = ['TradeProposed', 'TradeAccepted', 'AuctionWon', 'EventProduced', 'PhaseStarted', 'RoundStarted', 'GameOver'];
function frameTime(f) {
  let t = SPEEDS[speed];
  if (view.online ? f.actor === view.online.me : isHuman(f.actor)) t *= 0.55; // you know what you did; just show it land
  if (evKinds(f).some((k) => SLOW_EVENTS.includes(k))) t *= 1.35;
  return t;
}
// "P2 bid 9" about P2 -> "bid 9".
const isBy = (text, i) => text.startsWith(`P${i + 1} `);
const stripActor = (text, i) => (isBy(text, i) ? text.slice(`P${i + 1} `.length) : text);
const moveLines = (f, log) => log.slice(f.log_from, f.log_to).filter((e) => e.kind === 'event').map((e) => e.text);
function noteMove(f, log) {
  const own = moveLines(f, log).find((t) => isBy(t, f.actor));
  lastMoves[f.actor] = own ? stripActor(own, f.actor) : f.action;
}

async function playTrail(next, logBefore) {
  const frames = next.trail || [];
  delete next.trail;
  stopPlayback();
  const seq = playSeq;
  if (!frames.length || speed === 'off' || document.hidden) {
    frames.forEach((f) => noteMove(f, next.log));
    view = next;
    render();
    if (speed === 'off') {
      const fresh = view.log.slice(logBefore).filter((e) => e.kind === 'event').map((e) => named(e.text));
      if (fresh.length) toast(fresh.length > 4 ? [...fresh.slice(0, 3), `…and ${fresh.length - 3} more (log: L)`] : fresh);
    }
    return;
  }
  for (let i = 0; i < frames.length; i++) {
    const f = frames[i];
    const prevOffer = view && phaseName(view.phase) === 'Trading' ? phaseBody(view.phase).offer : null;
    playback = { frame: f, i, total: frames.length, prevOffer, skipped: false, wake: null };
    noteMove(f, next.log);
    showFrame({
      ...f.state, id: next.id, log: next.log.slice(0, f.log_to), legal: [], human_to_act: false, can_propose: false, can_counter: false,
    }, f);
    await pause(frameTime(f));
    if (seq !== playSeq) return;
    if (playback.skipped) {
      frames.slice(i + 1).forEach((g) => noteMove(g, next.log));
      break;
    }
  }
  playback = null;
  view = next;
  render();
}

function showFrame(next, f) {
  const prev = view;
  const snap = prev && !reduceMotion ? snapshot() : null;
  view = next;
  render();
  if (snap) animateFrame(prev, f, snap);
}

// Where every token and noble is on screen now, to animate from after a redraw.
function snapshot() {
  const toks = {};
  document.querySelectorAll('[data-loc]').forEach((loc) => {
    const m = (toks[loc.dataset.loc] = {});
    loc.querySelectorAll('.tok[data-a]').forEach((t) => (m[t.dataset.a] ||= []).push({ rect: t.getBoundingClientRect(), html: t.outerHTML }));
  });
  return { toks };
}

// Events that change a seat's tickets, loge, medals or podiums.
const EXTRAS_EVENTS = ['SeasonTicketBought', 'LogeBuilt', 'PodiumAwarded', 'EmperorTokenConverted', 'MedalExchangedForCoins', 'SpecialEventExchanged', 'ExtraInvestment'];
function animateFrame(prev, f, snap) {
  const dur = Math.max(350, Math.min(900, frameTime(f) * 0.7));
  const used = {};
  const won = new Set();
  const marks = [];
  const at = (sel) => document.querySelector(sel);
  for (const e of f.events) {
    const k = kind(e);
    const b = body(e);
    if (k === 'NobleMoved') slideNoble(prev, b, dur);
    else if (k === 'AuctionWon') { won.add(b.market); b.assets.forEach((a) => fly(snap, `m${b.market}`, `p${b.player}`, a, dur, used)); }
    else if (k === 'TradeAccepted') {
      for (const [a, c] of Object.entries(b.terms.give)) for (let j = 0; j < c; j++) fly(snap, `p${b.from}`, `p${b.to}`, a, dur, used);
      for (const [a, c] of Object.entries(b.terms.receive)) for (let j = 0; j < c; j++) fly(snap, `p${b.to}`, `p${b.from}`, a, dur, used);
    } else if (k === 'AssetDonated') fly(snap, `p${b.from}`, `p${b.to}`, b.asset, dur, used);
    else if (k === 'AssetDiscarded') fly(snap, `p${b.player}`, null, b.asset, dur, used);
    else if (k === 'MarketsRefilled') popMarkets(prev, won);
    else if (k === 'DiceRolled') document.querySelectorAll('.bigdie').forEach(roll);
    else if (k === 'ArenaExpanded') pop(at(`.ring .sq[data-sq="${b.square}"]`));
    else if (k === 'ProgramBought') pop(at(`[data-seat="${b.player}"] [data-prog="${b.program}"]`));
    else if (k === 'EventProduced') bubble(at(`[data-best="${b.player}"]`), `${icon('spectators')}${b.spectators}`, 'score');
    else if (k === 'StarAwardChanged' && b.to !== null) pop(at(`[data-seat="${b.to}"] .starcol[title^="${b.asset}"]`));
    else if (k === 'RoundStarted') marks.unshift(`Round ${b.round}`);
    else if (k === 'PhaseStarted') marks.push(b.phase);
    else if (k === 'GameOver') marks.push('Game over');
    else if (EXTRAS_EVENTS.includes(k)) pop(at(`[data-seat="${b.player}"] .ex`));
  }
  view.players.forEach((p, i) => {
    const d = p.coins - (prev.players[i] ? prev.players[i].coins : p.coins);
    if (d) bubble(at(`[data-coins="${i}"]`), `${d > 0 ? '+' : '−'}${Math.abs(d)}${icon('coins')}`, d > 0 ? 'gain' : 'loss');
  });
  if (marks.length) banner(marks);
}

// A token leaves `from` (as drawn before the redraw) and lands in `to` (as
// drawn now); with no `to` it fades away. `used` hands out a different tile
// each time the same kind of token moves between the same places.
function fly(snap, from, to, asset, dur, used) {
  const src = (snap.toks[from] && snap.toks[from][asset]) || [];
  const sk = `${from}|${asset}`;
  used[sk] = (used[sk] || 0) + 1;
  const s = src[src.length - used[sk]];
  let t = null;
  if (to !== null) {
    const list = [...document.querySelectorAll(`[data-loc="${to}"] .tok[data-a="${asset}"]`)];
    const tk = `>${to}|${asset}`;
    used[tk] = (used[tk] || 0) + 1;
    t = list[list.length - used[tk]] || null;
  }
  if (!s) { pop(t); return; }
  const g = ghost(s);
  const done = () => g.remove();
  if (!t) {
    g.animate([{ opacity: 1 }, { opacity: 0, transform: 'translateY(-22px) scale(.6)' }], { duration: dur, easing: 'ease-in', fill: 'forwards' }).finished.then(done, done);
    return;
  }
  const r = t.getBoundingClientRect();
  const dx = r.left - s.rect.left;
  const dy = r.top - s.rect.top;
  const sc = r.width / s.rect.width;
  const lift = Math.min(70, Math.hypot(dx, dy) * 0.25);
  g.animate([
    { transform: 'translate(0,0) scale(1)' },
    { transform: `translate(${dx / 2}px,${dy / 2 - lift}px) scale(${((1 + sc) / 2) * 1.3})`, offset: 0.5 },
    { transform: `translate(${dx}px,${dy}px) scale(${sc})` },
  ], { duration: dur, easing: 'ease-in-out', fill: 'forwards' }).finished.then(done, done);
  t.animate([{ opacity: 0 }, { opacity: 0 }], { duration: dur });
}
function ghost(s) {
  const g = document.createElement('div');
  g.className = 'fly-tok';
  g.style.cssText = `left:${s.rect.left}px;top:${s.rect.top}px;--tok:${s.rect.width}px`;
  g.innerHTML = s.html;
  document.body.appendChild(g);
  return g;
}
// Market tokens that weren't there before (a won market counts as empty).
function popMarkets(prev, won) {
  view.markets.forEach((m, i) => {
    const left = countList(won.has(i) ? [] : prev.markets[i] || []);
    let j = 0;
    document.querySelectorAll(`[data-loc="m${i}"] .tok`).forEach((t) => {
      const a = t.dataset.a;
      if (left[a] > 0) left[a] -= 1;
      else pop(t, 90 * j++);
    });
  });
}
// A noble walks square by square to where it now stands.
function slideNoble(prev, b, dur) {
  const N = boardSize();
  const i = view.nobles.findIndex((nb, j) => nb.kind === b.kind && nb.position === b.to && prev.nobles[j] && prev.nobles[j].position === b.from);
  const el = i < 0 ? null : document.querySelector(`.ring [data-noble="${i}"]`);
  if (!el) return;
  const center = (sq) => {
    const r = document.querySelector(`.ring .sq[data-sq="${sq}"]`).getBoundingClientRect();
    return [r.left + r.width / 2, r.top + r.height / 2];
  };
  let d = ((b.to - b.from) % N + N) % N;
  let dir = 1;
  if (d > N / 2) { d = N - d; dir = -1; }
  if (!d) return;
  const [ex, ey] = center(b.to);
  const kf = [];
  for (let k = 0; k <= d; k++) {
    const [x, y] = center(((b.from + dir * k) % N + N) % N);
    kf.push({ transform: `translate(${x - ex}px,${y - ey}px) scale(${k === 0 || k === d ? 1 : 1.15})` });
  }
  if (el.parentElement) el.parentElement.style.zIndex = 5;
  el.animate(kf, { duration: Math.min(dur * 1.3, 150 * d + 280), easing: 'ease-in-out' });
}
function pop(el, delay = 0) {
  if (!el) return;
  el.animate([
    { transform: 'scale(.3)', opacity: 0 },
    { transform: 'scale(1.18)', opacity: 1, offset: 0.65 },
    { transform: 'scale(1)', opacity: 1 },
  ], { duration: 480, delay, easing: 'ease-out', fill: 'backwards' });
}
function roll(el) {
  el.animate([
    { transform: 'rotate(-220deg) scale(.5)', opacity: 0.2 },
    { transform: 'rotate(16deg) scale(1.08)', opacity: 1, offset: 0.7 },
    { transform: 'none', opacity: 1 },
  ], { duration: 650, easing: 'ease-out' });
}
// A floating "+3 coins" (or score) over an element.
function bubble(el, html, cls) {
  if (!el) return;
  const r = el.getBoundingClientRect();
  const b = document.createElement('div');
  b.className = `bubble ${cls}`;
  b.innerHTML = html;
  b.style.left = `${r.left + r.width / 2}px`;
  b.style.top = `${r.top - 4}px`;
  document.body.appendChild(b);
  const done = () => b.remove();
  b.animate([
    { transform: 'translate(-50%,-30%) scale(.6)', opacity: 0 },
    { transform: 'translate(-50%,-100%) scale(1)', opacity: 1, offset: 0.15 },
    { transform: 'translate(-50%,-100%) scale(1)', opacity: 1, offset: 0.7 },
    { transform: 'translate(-50%,-190%) scale(1)', opacity: 0 },
  ], { duration: 1700, easing: 'ease-out', fill: 'forwards' }).finished.then(done, done);
}
// "Round 3 / Investing" across the board when a round or phase starts.
function banner(marks) {
  const ring = document.getElementById('ring');
  if (!ring) return;
  const r = ring.getBoundingClientRect();
  const el = document.createElement('div');
  el.className = 'banner';
  el.innerHTML = `${esc(marks[0])}${marks.length > 1 ? `<small>${esc(marks.slice(1).join(' · '))}</small>` : ''}`;
  el.style.left = `${r.left + r.width / 2}px`;
  el.style.top = `${r.top + r.height * 0.22}px`;
  document.body.appendChild(el);
  const done = () => el.remove();
  el.animate([
    { opacity: 0, transform: 'translate(-50%,-50%) scale(.8)' },
    { opacity: 1, transform: 'translate(-50%,-50%) scale(1)', offset: 0.15 },
    { opacity: 1, transform: 'translate(-50%,-50%) scale(1)', offset: 0.75 },
    { opacity: 0, transform: 'translate(-50%,-50%) scale(1.05)' },
  ], { duration: 1600, fill: 'forwards' }).finished.then(done, done);
}

// The stage while a move plays: who did what, plus the part of the board it
// is about (markets, the offer on the table, dice, the podium).
function spectateStage() {
  const { frame: f, i, total } = playback;
  const pc = pColor(f.actor);
  const lines = moveLines(f, view.log);
  const own = lines.filter((t) => isBy(t, f.actor)).map((t) => stripActor(t, f.actor));
  const others = lines.filter((t) => !isBy(t, f.actor));
  const caption = `<div class="caption"><span class="who-chip" style="--pc:${pc}">${esc(youOr(f.actor))}</span><div class="lines">${
    (own.length ? own : [f.action]).map((t) => `<div class="main">${esc(named(t))}</div>`).join('')}${others.map((t) => `<div class="aside">${esc(named(t))}</div>`).join('')}</div></div>`;
  const foot = `<div class="pb-foot"><span class="muted">Move ${i + 1} of ${total}</span><span class="speeds">${['slow', 'normal', 'fast'].map((k) =>
    `<button class="${speed === k ? 'on' : ''}" data-h="${on(() => setSpeed(k))}">${SPEED_LABEL[k]}</button>`).join('')}</span><button class="btn small" title="Jump to the end of the bots' moves" data-h="${on(skipPlayback)}">Skip <kbd>Space</kbd></button></div>`;
  const deal = tradeScene(f);
  if (deal) {
    const rest = others.map((t) => `<div class="aside">${esc(named(t))}</div>`).join('');
    return `<div class="stage trade" style="--pc:${pc}">${deal}${rest ? `<div class="asides">${rest}</div>` : ''}${foot}</div>`;
  }
  return `<div class="stage spectate" style="--pc:${pc}">${caption}${spectateScene(f)}${foot}</div>`;
}
function spectateScene(f) {
  const ks = evKinds(f);
  const ph = phaseName(view.phase);
  const none = (...kinds) => legalOf(...kinds); // nothing is legal while watching
  const find = (k) => f.events.find((e) => kind(e) === k);
  if (find('ProgramBought')) {
    const b = body(find('ProgramBought'));
    const ev = event(b.program);
    return `<div class="showcase"><span class="pno">${b.program}</span>${ev ? arenaIcon(ev) : ''}<b>${esc(b.name)}</b><span class="price">${icon('coins')}${b.cost}</span></div>`;
  }
  if (find('EventProduced')) {
    const b = body(find('EventProduced'));
    return `<div class="showcase"><span class="pno">${b.program}</span><b>${esc(b.name)}</b><span class="bigscore">${icon('spectators')}${b.spectators}</span>${b.new_best ? '<span class="stamp yes">New best</span>' : ''}</div>`;
  }
  if (ks.includes('AuctionWon') || (ph === 'Acquiring' && !ks.includes('PhaseStarted'))) return acquiringStage(none);
  if (ph === 'Producing') return diceScene();
  if (ph === 'Closing') return closingStage(none);
  return '';
}
// The offer a move made or answered, if it was a trading move.
function tradeScene(f) {
  const acc = f.events.find((e) => kind(e) === 'TradeAccepted');
  const answered = (o, state, stamp) => `<div class="thead">${tradeChip(o.to)} ${state} ${isYou(o.from) ? 'your' : `${tradeName(o.from)}'s`} offer${stamp}</div>${dealPanels(o, state)}`;
  if (acc) return answered(body(acc), 'accepted', '<span class="stamp yes">Traded</span>');
  if (f.events.some((e) => kind(e) === 'TradeRejected') && playback.prevOffer) {
    return answered(playback.prevOffer, 'rejected', '<span class="stamp no">No deal</span>');
  }
  const offer = phaseName(view.phase) === 'Trading' ? phaseBody(view.phase).offer : null;
  return offer ? `${offerHead(offer)}${dealPanels(offer)}` : '';
}
function diceScene() {
  const ph = phaseBody(view.phase);
  if (!ph.rolled) return '';
  // The move being played can end a turn, so the roll is the next player's: say so.
  const cur = view.current_player;
  const whose = playback && playback.frame.actor !== cur ? `<span class="who-chip" style="--pc:${pColor(cur)}">${esc(youOr(cur))}</span>` : '';
  return `<div class="dicepair">${whose}${ph.dice.map((face, i) => {
    const txt = roman(face);
    return `<span class="bigdie ${ph.used[i] ? 'used' : ''}"><span class="roman ${txt.length > 3 ? 'long' : ''}">${txt}</span></span>`;
  }).join('')}</div>`;
}
const acted = (i) => (playback && playback.frame.actor === i ? 'acted' : '');
function lastMoveLine(i) {
  const logged = view.log.findLast((e) => e.kind === 'event' && isBy(e.text, i));
  const t = named(lastMoves[i] || (logged ? stripActor(logged.text, i) : ''));
  const roll = view.log.findLast((e) => e.roll && e.roll.player === i && e.round === view.round);
  return `${roll ? `<div class="rolled" title="Rolled this round">Rolled ${roll.roll.dice.map((f) => `<span class="minidie">${roman(f)}</span>`).join('')}</div>` : ''}${
    t ? `<div class="lastmove ${acted(i) ? 'fresh' : ''}" title="${esc(t)}">${esc(t)}</div>` : ''}`;
}
// The last few things that happened this round, newest at the bottom.
function recentMoves() {
  const lines = view.log.filter((e) => e.kind === 'event' && e.round === view.round).slice(-3);
  return lines.length ? `<div class="recent">${lines.map((e) => `<div>${esc(named(e.text))}</div>`).join('')}</div>` : '';
}

// ---------- top level ----------
function render() {
  handlers = [];
  if (ringObserver) { ringObserver.disconnect(); ringObserver = null; }
  if (login || (!view && window.impresarioOnline && window.impresarioOnline.state === 'login')) {
    if (!login) login = { then: () => window.impresarioOnline.start(), error: '', busy: false };
    document.body.classList.remove('playing');
    $app.innerHTML = renderLogin();
    const form = document.getElementById('loginform');
    form.onsubmit = (e) => { e.preventDefault(); if (!login.busy) submitLogin(); };
    return;
  }
  if (!view) {
    document.body.classList.remove('playing');
    // Others joining redraws this screen: keep what's being typed.
    const typed = [...$app.querySelectorAll('input[id]:not([readonly])')].map((el) => [el.id, el.value, el === document.activeElement, el.selectionStart, el.selectionEnd]);
    $app.innerHTML = window.impresarioOnline ? renderJoin() : renderSetup();
    for (const [id, value, focused, from, to] of typed) {
      const el = document.getElementById(id);
      if (!el) continue;
      if (id !== 'seed') el.value = value;
      if (focused) { el.focus(); if (from !== null) el.setSelectionRange(from, to); }
    }
    return;
  }
  document.body.classList.add('playing');
  // Seat clicks only pick a trade partner while building a fresh offer.
  if (ui.trade && (phaseName(view.phase) !== 'Trading' || !view.human_to_act)) ui.trade = null;
  ensureTrade();
  // Other players' moves redraw the page: keep an open shop scrolled where it was.
  const scrolled = $app.querySelector('.modal .plist-body')?.scrollTop || 0;
  $app.innerHTML = `<div class="app ${view.replay ? 'replaying' : ''}">${topBar()}${view.replay ? replayBar() : ''}<div class="ring-area" id="ring"></div>${bench()}</div>
    ${showPrograms ? programsModal() : ''}${showMarkets ? marketsModal() : ''}${showLog ? logDrawer() : ''}`;
  const shop = $app.querySelector('.modal .plist-body');
  if (shop) shop.scrollTop = scrolled;
  const ring = document.getElementById('ring');
  const r0 = ring.getBoundingClientRect();
  // Start from the drawn size so the first observation doesn't redraw (and cut off animations).
  let last = `${Math.round(r0.width)}x${Math.round(r0.height)}`;
  ringObserver = new ResizeObserver(() => {
    const r = ring.getBoundingClientRect();
    const key = `${Math.round(r.width)}x${Math.round(r.height)}`;
    if (key !== last) { last = key; drawRing(); }
  });
  ringObserver.observe(ring);
  drawRing();
  drawChart();
  const log = document.getElementById('log');
  if (log) log.scrollTop = log.scrollHeight;
}

document.addEventListener('click', (e) => {
  // The game menu closes on any click but its own toggle and its settings.
  const menu = document.querySelector('details.gamemenu[open]');
  if (menu && !e.target.closest('details.gamemenu > summary, .gamemenu .pick')) menu.open = false;
  const choice = e.target.closest('[data-pick]');
  if (choice) { pick(choice); return; }
  const el = e.target.closest('[data-h], [data-stop]');
  if (!el || el.hasAttribute('data-stop')) return;
  const fn = handlers[Number(el.dataset.h)];
  if (fn) fn();
});

for (const [type, there] of [['mouseover', true], ['focusin', true], ['mouseout', false], ['focusout', false]]) {
  document.addEventListener(type, (e) => { const el = e.target.closest('.gmove'); if (el) previewGain(there ? el : null); });
}

document.addEventListener('input', (e) => {
  if (e.target.id === 'seed') { setup.seed = e.target.value; return; }
  if (e.target.id === 'pname') { if (e.target.value.trim()) saveName(e.target.value.trim()); }
});

document.addEventListener('change', (e) => {
  if (e.target.dataset.house) {
    const { house } = e.target.dataset;
    const o = window.impresarioOnline;
    if (o) o.setHouseRule(house, e.target.checked);
    else setup.houseRules = [...setup.houseRules.filter((id) => id !== house), ...(e.target.checked ? [house] : [])];
    return;
  }
  if (e.target.id === 'shuffle') {
    const o = window.impresarioOnline;
    if (o) o.setShuffle(e.target.checked); else setup.shuffle = e.target.checked;
    return;
  }
  if (e.target.id === 'pname') {
    // Already sitting in a waiting room: rename the seat.
    const o = window.impresarioOnline;
    const name = e.target.value.trim();
    if (o && o.state === 'lobby' && o.seat !== null && name) o.join(o.seat, name);
    return;
  }
  if (e.target.id === 'loadfile') { if (e.target.files[0]) loadSaveFile(e.target.files[0]); return; }
  const el = e.target.closest('select.seat-kind');
  if (!el) return;
  setup.seats[Number(el.dataset.seat)] = el.value;
  render();
});

// A <details> toggles without bubbling: listen on the way down.
document.addEventListener('toggle', (e) => { if (e.target.id === 'menu-more') setup.more = e.target.open; }, true);

document.addEventListener('keydown', (e) => {
  if (e.target.matches('.menu-tabs [role=tab]') && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
    const at = MENU_TABS.findIndex(([id]) => id === menuTab) + (e.key === 'ArrowRight' ? 1 : -1);
    pickMenuTab(MENU_TABS[(at + MENU_TABS.length) % MENU_TABS.length][0]);
    return;
  }
  if (e.key === 'Enter' && e.target.id === 'joincode') { joinByCode(); return; }
  if (!view || e.target.matches('input, select, textarea') || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === 'Escape' && showSupply) { toggleSupply(); return; }
  const k = e.key.toLowerCase();
  if (e.key === 'Escape' && (showPrograms || showMarkets)) {
    showPrograms = false;
    showMarkets = false;
    render();
    return;
  }
  if (playback && (e.key === ' ' || e.key === 'Escape' || e.key === 'Enter')) { e.preventDefault(); skipPlayback(); return; }
  if (view.replay && !showPrograms && !showMarkets && !showLog) {
    const r = view.replay;
    if (e.key === 'ArrowLeft') { e.preventDefault(); if (e.shiftKey) phaseJump(-1); else if (r.step > 0) gotoStep(r.step - 1); return; }
    if (e.key === 'ArrowRight') { e.preventDefault(); if (e.shiftKey) phaseJump(1); else if (r.step < r.total) gotoStep(r.step + 1); return; }
    if (e.key === 'Home') { gotoStep(0); return; }
    if (e.key === 'End') { gotoStep(r.total); return; }
    if (e.key === 'Escape') { exitReplay(); return; }
  }
  if (k === 's') { toggleSupply(); return; }
  if (k === 'r') { if (view.replay) exitReplay(); else if (view.history_len) enterReplay(); }
  else if (k === 'u') { if (canUndo()) undo(); }
  else if (k === 'p') togglePrograms();
  else if (k === 'm') toggleMarkets();
  else if (k === 'l') toggleLog();
  else if (e.key === 'Escape' && (showLog || ui.noble !== null || ui.medal)) {
    if (showLog) logSeen = view.log.length;
    showLog = false;
    ui.noble = null;
    ui.medal = false;
    render();
  }
});

(async function boot() {
  if (window.impresarioReady) await window.impresarioReady;
  checkFeedback();
  config = await api('/api/config');
  try {
    const kinds = (await api('/api/seats')).filter((k) => k in SEAT_LABEL);
    if (kinds.length) seatKinds = kinds;
  } catch { /* older server: offer every kind */ }
  setup.seats = setup.seats.map((k) => (seatKinds.includes(k) ? k : defaultBot()));
  if (window.impresarioOnline) { render(); window.impresarioOnline.start(); return; }
  const id = location.hash.slice(1);
  if (id) {
    try { view = await api(`/api/games/${id}`); logSeen = view.log.length; } catch { view = null; }
  }
  render();
})();
