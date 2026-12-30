// Stands in for the server in 18-real-game.html: plays one producing turn from
// the recorded position with the engine's rules, then deals the turn again.
'use strict';
{
const { config, seats, view: start } = window.POSITION;
const R = config.rules;
const N = R.board.size;
const ROLLS = [[[1, 2, 3], 4]]; // the first roll; random after that
const copy = (x) => JSON.parse(JSON.stringify(x));
let now = copy(start);
let past = [];
const turn = () => now.phase.Producing;
const mine = () => now.players[0];
const inArena = (sq) => (sq - mine().arena.start + N) % N < mine().arena.len;
const noblesWorth = (nobles) => nobles.reduce((t, nb) => t + (inArena(nb.position) ? R.noble_spectators[nb.kind] : 0), 0);

// What a program would score with the nobles as given; null if it can't be produced.
window.programScore = (id, nobles, medals = 0) => {
  const ev = config.events.find((e) => e.id === id);
  if (mine().arena.len < R.arena.squares_required_by_event_size[ev.size]) return null;
  const have = { ...mine().assets };
  let missing = ev.requirements.filter((a) => !(have[a]-- > 0)).length;
  missing = Math.max(0, missing - (mine().assets.Joker || 0));
  const base = [ev.base_score, ...ev.penalty_scores][missing];
  return base === undefined ? null : { missing, base, medals: medals * R.scoring.medal_bonus, nobles: noblesWorth(nobles), total: base + medals * R.scoring.medal_bonus + noblesWorth(nobles) };
};
window.arenaWorth = noblesWorth;

function legal() {
  const t = turn();
  const out = [];
  const add = (action, text) => out.push({ action, text });
  const each = (f) => now.nobles.forEach((nb, i) => { if (!t.moved.includes(i)) f(nb, i); });
  const vals = (f) => (Array.isArray(f) ? f : [f]);
  if (t.rolled && t.used.some((u) => !u)) {
    const seen = [];
    t.dice.forEach((face, die) => {
      const key = JSON.stringify(face);
      if (t.used[die] || seen.includes(key)) return; // equal dice are listed once, as the engine does
      seen.push(key);
      each((nb, noble) => vals(face).forEach((distance) => add({ MoveNoble: { noble, die, distance } }, `Move ${nb.kind} by ${distance}`)));
    });
    if (t.dice.length === 2 && !t.moved.length) {
      const sums = [...new Set(vals(t.dice[0]).flatMap((a) => vals(t.dice[1]).map((b) => a + b)))];
      each((nb, noble) => sums.forEach((distance) => add({ MoveNobleCombined: { noble, distance } }, `Move ${nb.kind} by ${distance} (both dice)`)));
    }
  } else {
    if (!t.rolled) add('RollDice', 'Roll the dice');
    if (mine().medals) {
      now.nobles.forEach((nb, noble) => [-3, -2, -1, 1, 2, 3].forEach((delta) => add({ MedalMoveNoble: { noble, delta } }, `Spend a medal to move ${nb.kind} by ${delta}`)));
    }
    if (t.rolled) {
      mine().programs.forEach((p) => {
        for (let medals = 0; medals <= mine().medals; medals++) {
          const s = window.programScore(p.id, now.nobles, medals);
          if (s) add({ ProduceEvent: { program: p.id, medals } }, `Produce #${p.id}${medals ? ` with ${medals} medals` : ''}: ${s.total} spectators`);
        }
      });
      add('SkipEvent', 'Produce no event');
    }
  }
  if (mine().medals) add('ExchangeMedalForCoins', `Exchange a medal for ${R.medals.coin_value} coins`);
  return out;
}
const shown = () => ({ ...copy(now), legal: legal(), history_len: past.length });

function apply(action) {
  const name = typeof action === 'string' ? action : Object.keys(action)[0];
  const a = typeof action === 'string' ? {} : action[name];
  const t = turn();
  const events = [];
  const say = (event, text, extra = {}) => { events.push(event); now.log.push({ n: now.log.length, round: now.round, kind: 'event', text, ...extra }); };
  const move = (noble, by, earns) => {
    const nb = now.nobles[noble];
    const from = nb.position;
    nb.position = ((from + by) % N + N) % N;
    const medal = earns && now.supply.medals > 0 && R.noble_positions.some(([sq]) => sq === nb.position);
    if (medal) { now.supply.medals -= 1; mine().medals += 1; }
    say({ NobleMoved: { player: 0, kind: nb.kind, from, to: nb.position, medal_earned: medal } }, `P1 moved the ${nb.kind} from ${from} to ${nb.position}${medal ? ' and earned a medal' : ''}`);
  };
  let over = false;
  if (name === 'RollDice') {
    t.dice = ROLLS.shift() || Array.from({ length: mine().loge ? R.dice.loge_count : R.dice.base_count }, () => R.dice.faces[Math.floor(Math.random() * R.dice.faces.length)]);
    t.used = t.dice.map(() => false);
    t.rolled = true;
    const text = t.dice.map((f) => (Array.isArray(f) ? `${f[0]}-${f[f.length - 1]}` : f)).join(' and ');
    say({ DiceRolled: { player: 0, dice: t.dice } }, `P1 rolled ${text}`, { roll: { player: 0, dice: t.dice } });
  } else if (name === 'MoveNoble') { t.used[a.die] = true; t.moved.push(a.noble); move(a.noble, a.distance, true); }
  else if (name === 'MoveNobleCombined') { t.used = t.used.map(() => true); t.moved.push(a.noble); move(a.noble, a.distance, true); }
  else if (name === 'MedalMoveNoble') { mine().medals -= 1; now.supply.medals += 1; move(a.noble, a.delta, false); }
  else if (name === 'ExchangeMedalForCoins') {
    mine().medals -= 1; now.supply.medals += 1; mine().coins += R.medals.coin_value;
    say({ MedalExchangedForCoins: { player: 0, coins: R.medals.coin_value } }, `P1 exchanged a medal for ${R.medals.coin_value} coins`);
  } else if (name === 'ProduceEvent') {
    const s = window.programScore(a.program, now.nobles, a.medals);
    const ev = config.events.find((e) => e.id === a.program);
    mine().medals -= a.medals; mine().coins += s.total; mine().best_score = Math.max(mine().best_score, s.total);
    mine().programs.find((p) => p.id === a.program).produced = true;
    say({ EventProduced: { player: 0, program: a.program, name: ev.name, spectators: s.total, breakdown: {}, new_best: true } }, `P1 produced #${a.program} ${ev.name}: ${s.total} spectators`);
    over = true;
  } else { say({ EventSkipped: { player: 0 } }, 'P1 produced no event'); over = true; }
  return { events, over };
}

window.impresarioLocal = (method, path, data) => {
  const ok = (json) => ({ status: 200, json });
  if (path === '/api/config') return ok(copy(config));
  if (path === '/api/seats') return ok(seats);
  if (method === 'GET' && path === `/api/games/${start.id}`) return ok(shown());
  if (path.endsWith('/undo') && past.length) { now = past.pop(); return ok(shown()); }
  if (path.endsWith('/actions')) {
    const text = (legal().find((l) => JSON.stringify(l.action) === JSON.stringify(data.action)) || {}).text;
    if (!text) return { status: 400, json: { error: 'not a legal action right now' } };
    past.push(copy(now));
    const from = now.log.length;
    const { events, over } = apply(data.action);
    const state = { ...copy(now), log: [], legal: [] };
    const to = now.log.length;
    const log = copy(now.log);
    if (over) { now = copy(start); past = []; }
    const next = shown();
    // The frame reads its lines from the log it was recorded with.
    if (over) next.log = log;
    return ok({ ...next, trail: [{ actor: 0, action: text, events, log_from: from, log_to: to, state }] });
  }
  return { status: 400, json: { error: "That part isn't in this mockup." } };
};
history.replaceState(null, '', `#${start.id}`);
}
