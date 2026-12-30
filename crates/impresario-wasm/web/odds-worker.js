// Plays games out in the background for the replay's win chances, so the page
// stays smooth. local.js starts a few of these.
import init, { Local } from './pkg/impresario_wasm.js';

let local = null;
const ready = init().then(() => { local = new Local(); });

onmessage = async ({ data: { method, path, body } }) => {
  await ready;
  const r = local.request(method, path, body === undefined ? '' : JSON.stringify(body));
  postMessage({ status: r.status, json: JSON.parse(r.body) });
};
