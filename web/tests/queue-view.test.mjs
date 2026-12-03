import test from 'node:test';
import assert from 'node:assert/strict';
import { createQueueView, frameRenderer } from '../queue-view.js';

// Minimal DOM semantics for ordering/identity checks; real browser coverage also
// exercises the actual app, lazy thumbnails and stable focus/event listeners.
class Node {
  constructor(id, parent = null) { this.id = id; this.parent = parent; this.children = []; }
  get firstElementChild() { return this.children[0] ?? null; }
  get nextElementSibling() {
    return this.parent?.children[this.parent.children.indexOf(this) + 1] ?? null;
  }
  insertBefore(node, anchor) {
    node.remove();
    const index = anchor ? this.children.indexOf(anchor) : this.children.length;
    assert.ok(index >= 0);
    this.children.splice(index, 0, node);
    node.parent = this;
  }
  remove() {
    if (!this.parent) return;
    this.parent.children.splice(this.parent.children.indexOf(this), 1);
    this.parent = null;
  }
}

function harness() {
  const container = new Node('container');
  const created = [];
  const updated = [];
  const view = createQueueView(container, {
    snapshot: (item, selected) => [item.status, selected],
    createRow(item) {
      const row = { node: new Node(item.id) };
      created.push(row);
      return row;
    },
    updateRow(row, item, selected) { updated.push([item.id, selected]); },
  });
  return { container, created, updated, view };
}

test('100-row queue preserves DOM identity and updates only the changed row', () => {
  const h = harness();
  const items = Array.from({ length: 100 }, (_, i) => ({ id: String(i), status: 'ready' }));
  h.view.sync(items, '0');
  const originals = h.container.children.slice();
  assert.equal(h.created.length, 100);
  h.updated.length = 0;
  h.view.sync(items, '0');
  assert.equal(h.updated.length, 0);
  items[50].status = 'done';
  h.view.sync(items, '0');
  assert.deepEqual(h.updated, [['50', false]]);
  assert.equal(h.created.length, 100);
  assert.deepEqual(h.container.children, originals);
});

test('selection touches only the two affected rows; removal/reordering preserves others', () => {
  const h = harness();
  const items = ['a', 'b', 'c'].map(id => ({ id, status: 'ready' }));
  h.view.sync(items, 'a');
  const originals = h.container.children.slice();
  h.updated.length = 0;
  h.view.sync(items, 'c');
  assert.deepEqual(h.updated, [['a', false], ['c', true]]);
  h.view.sync([items[2], items[1]], 'c');
  assert.deepEqual(h.container.children, [originals[2], originals[1]]);
  assert.equal(originals[0].parent, null);
  h.view.sync([], null);
  assert.equal(h.container.children.length, 0);
});

test('worker update bursts coalesce into one render per animation frame', () => {
  const frames = [];
  let renders = 0;
  const render = frameRenderer(() => { renders += 1; }, callback => frames.push(callback));
  for (let i = 0; i < 100; i++) render();
  assert.equal(frames.length, 1);
  assert.equal(renders, 0);
  frames.shift()();
  assert.equal(renders, 1);
  render();
  frames.shift()();
  assert.equal(renders, 2);
});
