import test from 'node:test';
import assert from 'node:assert/strict';
import { createPreviewDialog } from '../preview-dialog.js';

class Element {
  constructor() {
    this.children = []; this.listeners = new Map(); this.attributes = new Map();
    this.disabled = false; this.hidden = false; this.open = false;
    this.classes = new Set();
    this.classList = { add: name => this.classes.add(name), remove: name => this.classes.delete(name) };
  }
  append(child) {
    if (child.parent) child.parent.children.splice(child.parent.children.indexOf(child), 1);
    this.children.push(child); child.parent = this;
  }
  addEventListener(type, callback) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(callback);
  }
  emit(type, event = {}) { for (const fn of this.listeners.get(type) ?? []) fn({ target: this, ...event }); }
  setAttribute(name, value) { this.attributes.set(name, value); }
  focus(options) { this.focusOptions = options; this.focused = true; }
  showModal() { this.open = true; }
  close() { this.open = false; }
  getBoundingClientRect() { return { left: 20, top: 20, right: 980, bottom: 780 }; }
}

function harness() {
  const nodes = Object.fromEntries(['dialog', 'content', 'home', 'body', 'trigger', 'closeButton', 'root', 'fallbackFocus'].map(key => [key, new Element()]));
  nodes.home.append(nodes.content);
  let opens = 0;
  const controller = createPreviewDialog({ ...nodes, onOpen: () => { opens++; } });
  return { ...nodes, controller, opens: () => opens };
}

test('moves the same comparison into the modal and restores it without cloning', () => {
  const h = harness();
  const image = new Element(); h.content.append(image);
  h.trigger.emit('click');
  assert.equal(h.dialog.open, true);
  assert.deepEqual(h.home.children, []);
  assert.deepEqual(h.body.children, [h.content]);
  assert.equal(h.content.children[0], image);
  assert.equal(h.root.classes.has('preview-modal-open'), true);
  assert.equal(h.trigger.attributes.get('aria-expanded'), 'true');
  assert.equal(h.closeButton.focused, true);
  h.controller.open();
  assert.equal(h.opens(), 1);
  h.closeButton.emit('click');
  assert.equal(h.dialog.open, false);
  assert.deepEqual(h.home.children, [h.content]);
  assert.deepEqual(h.body.children, []);
  assert.equal(h.content.children[0], image);
  assert.equal(h.root.classes.has('preview-modal-open'), false);
  assert.equal(h.trigger.attributes.get('aria-expanded'), 'false');
  assert.deepEqual(h.trigger.focusOptions, { preventScroll: true });
});

test('native Escape closure restores content; stale close events cannot dismiss a reopened dialog', () => {
  const h = harness();
  h.controller.open();
  h.dialog.open = false; h.dialog.emit('close');
  assert.equal(h.content.parent, h.home);
  h.controller.open();
  h.dialog.emit('close');
  assert.equal(h.content.parent, h.body);
  assert.equal(h.root.classes.has('preview-modal-open'), true);
  h.controller.close();
  h.dialog.emit('close');
  assert.deepEqual(h.home.children, [h.content]);
});

test('only a gesture starting and ending on the backdrop closes the dialog', () => {
  const h = harness(); h.controller.open();
  h.dialog.emit('pointerdown', { target: h.content, clientX: 100, clientY: 100 });
  h.dialog.emit('click', { clientX: 5, clientY: 5 });
  assert.equal(h.dialog.open, true);
  h.dialog.emit('pointerdown', { clientX: 30, clientY: 30 });
  h.dialog.emit('click', { clientX: 30, clientY: 30 });
  assert.equal(h.dialog.open, true);
  h.dialog.emit('pointerdown', { clientX: 5, clientY: 5 });
  h.dialog.emit('pointercancel');
  h.dialog.emit('click', { clientX: 5, clientY: 5 });
  assert.equal(h.dialog.open, true);
  h.dialog.emit('pointerdown', { clientX: 5, clientY: 5 });
  h.dialog.emit('click', { clientX: 5, clientY: 5 });
  assert.equal(h.dialog.open, false);
});

test('unavailable previews cannot open and a removed preview restores focus safely', () => {
  const h = harness();
  h.trigger.disabled = true; h.controller.open();
  assert.equal(h.dialog.open, false);
  h.trigger.disabled = false; h.content.hidden = true; h.controller.open();
  assert.equal(h.dialog.open, false);
  h.content.hidden = false; h.controller.open();
  h.trigger.disabled = true; h.controller.close();
  assert.equal(h.fallbackFocus.focused, true);
  assert.equal(h.content.parent, h.home);
});

test('failure to open restores the original DOM and leaves scrolling unlocked', () => {
  const h = harness();
  h.dialog.showModal = () => { throw new Error('Cannot show modal'); };
  assert.throws(() => h.controller.open(), /Cannot show modal/);
  assert.equal(h.content.parent, h.home);
  assert.equal(h.root.classes.has('preview-modal-open'), false);
  assert.equal(h.trigger.attributes.get('aria-expanded'), 'false');
});
