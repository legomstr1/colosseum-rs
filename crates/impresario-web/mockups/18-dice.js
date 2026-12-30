// Mockup 18, on top of the game's own app.js: replaces only how dice are
// picked and what the faded nobles show.
'use strict';
{
const faceKey = (i) => JSON.stringify(phaseBody(view.phase).dice[i]);
const unused = () => { const t = phaseBody(view.phase); return (t.dice || []).map((_, i) => i).filter((i) => !t.used[i]); };

// Nothing is on until it's tapped, except the last die, which has to be used.
activeDie = () => {
  const left = unused();
  if (left.length < 2) return left.length ? left[0] : null;
  return ui.die;
};
function toggle(i) {
  const left = unused();
  if (left.length < 2) return;
  const now = activeDie();
  ui.die = now === null ? i : now === 'both' ? left.find((j) => j !== i) : now === i ? null : 'both';
  ui.noble = null;
  ui.medal = false;
  drawRing();
}

const realMoves = boardMoves;
boardMoves = () => {
  const die = activeDie();
  if (ui.medal || die === null || die === 'both') return realMoves();
  // Equal dice are listed as one: a tap on either means that one.
  const listed = legalOf('MoveNoble').map((l) => body(l.action).die).find((d) => faceKey(d) === faceKey(die));
  const real = activeDie;
  activeDie = () => listed;
  try { return realMoves(); } finally { activeDie = real; }
};

const realStage = producingStage;
producingStage = (take) => {
  const html = realStage(take);
  const left = unused();
  if (!left.length) return html;
  const t = phaseBody(view.phase);
  const now = activeDie();
  const dice = t.dice.map((face, i) => {
    const txt = roman(face);
    const isOn = !t.used[i] && (now === i || now === 'both');
    return `<button class="bigdie ${t.used[i] ? 'used' : ''} ${isOn ? 'on' : ''}" aria-pressed="${isOn}" ${t.used[i] ? 'disabled' : `data-h="${on(() => toggle(i))}"`}><span class="roman ${txt.length > 3 ? 'long' : ''}">${txt}</span></button>`;
  }).join('');
  const box = document.createElement('div');
  box.innerHTML = html;
  const pair = box.querySelector('.prod > .dicepair');
  pair.className = `dicepair toggles ${now === null ? 'none' : ''}`;
  pair.innerHTML = dice;
  return box.innerHTML;
};

// Adds the gain to each faded noble, and the score it would lead to on the programs.
function showGains() {
  if (!view.human_to_act || playback || phaseName(view.phase) !== 'Producing') return;
  const { targets } = boardMoves();
  const rest = new Set(rules().noble_positions.map(([sq]) => sq));
  const before = window.arenaWorth(view.nobles);
  const cards = [...document.querySelectorAll('.stage .pcard')];
  const score = (nobles, changed) => cards.forEach((card, i) => {
    const s = window.programScore(view.players[me()].programs[i].id, nobles, unused().length ? 0 : ui.medals || 0);
    if (!s) return;
    let el = card.querySelector('.pscore');
    if (!el) { el = document.createElement('span'); el.className = 'pscore'; card.append(el); }
    el.innerHTML = `${icon('spectators')}${s.total}`;
    el.classList.toggle('next', changed);
  });
  if (phaseBody(view.phase).rolled || ui.medal) score(view.nobles, false);
  for (const [sq, list] of Object.entries(targets)) {
    document.querySelectorAll(`.ring .sq[data-sq="${sq}"] .gmove`).forEach((el, k) => {
      const moved = view.nobles.map((nb, i) => (i === list[k].noble ? { ...nb, position: Number(sq) } : nb));
      const diff = window.arenaWorth(moved) - before;
      const medal = !ui.medal && rest.has(Number(sq)) && view.supply.medals > 0;
      if (diff || medal) {
        el.insertAdjacentHTML('beforeend', `<span class="gain ${diff < 0 ? 'down' : diff ? '' : 'medal'}">${diff ? `${diff > 0 ? '+' : '−'}${Math.abs(diff)}` : ''}${medal ? icon('medal') : ''}</span>`);
      }
      el.onmouseenter = el.onfocus = () => score(moved, diff !== 0);
      el.onmouseleave = el.onblur = () => score(view.nobles, false);
    });
  }
}
const realRing = drawRing;
drawRing = () => { realRing(); showGains(); };
if (view) render();
}
