// Exercise the real browser worker in a Node thread; do not ship this adapter.
import { parentPort } from 'node:worker_threads';

globalThis.self = { postMessage: (data, transfer) => parentPort.postMessage(data, transfer) };
globalThis.fetch = () => { throw new Error('A compression worker must use the supplied module, not fetch WASM'); };
await import('../compress-worker.js');
parentPort.on('message', data => { void self.onmessage({ data }); });
