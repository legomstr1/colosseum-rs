// Serves the page's /api/... requests from WebAssembly instead of a server.
// app.js checks for window.impresarioLocal before falling back to fetch.
// Games live in this tab's memory; each is also saved to localStorage after
// every change so a reload (or an old #id link) picks it up again.
import init, { Local } from './pkg/impresario_wasm.js';

const KEY = (id) => `impresario.local.${id}`;

function store(id, saved) {
  try { localStorage.setItem(KEY(id), JSON.stringify(saved)); } catch { /* storage off or full */ }
}

function stored(id) {
  try { return JSON.parse(localStorage.getItem(KEY(id))); } catch { return null; }
}

// Background workers that play games out for the replay's win chances. Each
// answers one request at a time.
function oddsPool(saved) {
  const lanes = Math.max(1, Math.min(4, (navigator.hardwareConcurrency || 2) - 1));
  // Every seat a person: the worker must not play on from the saved moves.
  const game = { ...saved, seats: saved.seats.map(() => 'human'), id: 'odds' };
  const workers = Array.from({ length: lanes }, () => {
    const worker = new Worker(new URL('./odds-worker.js', import.meta.url), { type: 'module' });
    const ask = (method, path, body) => new Promise((resolve, reject) => {
      worker.onmessage = (e) => (e.data.status === 200 ? resolve(e.data.json) : reject(new Error(e.data.json.error)));
      worker.onerror = () => reject(new Error('The odds worker failed'));
      worker.postMessage({ method, path, body });
    });
    // One request after another, so an answer can't be taken for another's.
    let last = ask('POST', '/api/games/load', game);
    const run = (step, from, games) => {
      last = last.then(() => ask('GET', `/api/games/odds/odds?step=${step}&from=${from}&games=${games}`));
      return last;
    };
    return { worker, run };
  });
  return {
    lanes,
    run: (lane, step, from, games) => workers[lane].run(step, from, games),
    close: () => workers.forEach((w) => w.worker.terminate()),
  };
}

export async function start() {
  await init();
  const local = new Local();
  const call = (method, path, body) => {
    const r = local.request(method, path, body === undefined ? '' : JSON.stringify(body));
    return { status: r.status, json: JSON.parse(r.body) };
  };
  // Served by the Worker (crates/impresario-worker), which can host online
  // games. On another static server the button just reports an error.
  window.impresarioCanHost = true;
  window.impresarioOdds = oddsPool;
  const code = new URLSearchParams(location.search).get('g');
  if (code) {
    const { startOnline } = await import('./online.js');
    window.impresarioLocal = startOnline(code.trim().toUpperCase(), call);
    return;
  }
  window.impresarioLocal = (method, path, body) => {
    let r = call(method, path, body);
    // A game from before a reload: rebuild it from localStorage, same id.
    const m = path.match(/^\/api\/games\/([0-9a-f]+)/);
    if (r.status === 404 && m) {
      const saved = stored(m[1]);
      if (saved && call('POST', '/api/games/load', { ...saved, id: m[1] }).status === 200) r = call(method, path, body);
    }
    if (r.status === 200 && method === 'POST' && r.json && typeof r.json.id === 'string') {
      const s = call('GET', `/api/games/${r.json.id}/save`);
      if (s.status === 200) store(r.json.id, s.json);
    }
    return r;
  };
}
