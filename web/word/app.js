import { inspectDocx, compressDocx } from '../docx.js';
import { formatBytes, formatDuration, savingsPercent, outputName } from '../files.js';
import { createZip, downloadBlob } from '../download.js';
import { createQueueView, frameRenderer } from '../queue-view.js';

const $ = id => document.getElementById(id);
const items = [];
let selectedId = null;
let running = false;
let currentAbort;
let runToken = 0;
let ingestionToken = 0;
let ingesting = 0;
let packaging = false;
let toastTimer;
const selected = () => items.find(item => item.id === selectedId);
const phaseLabel = progress => ({ reading: '读取内嵌图片', compressing: '压缩图片', packing: '原位替换并打包', 'long-running': '大图处理中，可随时停止', done: '处理完成' })[progress?.phase] || '准备文档';

function toast(message) {
  clearTimeout(toastTimer);
  $('toast').textContent = message;
  $('toast').hidden = false;
  toastTimer = setTimeout(() => { $('toast').hidden = true; }, 5500);
}
function node(tag, className, text) {
  const value = document.createElement(tag);
  if (className) value.className = className;
  if (text !== undefined) value.textContent = text;
  return value;
}
function button(label, text, action) {
  const value = node('button', 'icon-button', text);
  value.type = 'button'; value.title = label; value.setAttribute('aria-label', label);
  value.addEventListener('click', action);
  return value;
}
function download(item) {
  if (item?.blob) downloadBlob(item.blob, outputName(item.file.name, 'docx'));
}
function createRow(item) {
  const row = node('div', 'file-row'); row.dataset.id = item.id;
  const thumb = node('span', 'file-thumb word-thumb', 'DOCX'); thumb.setAttribute('aria-hidden', 'true');
  const details = node('button', 'file-details'); details.type = 'button';
  details.addEventListener('click', () => { selectedId = item.id; render(); });
  const title = node('span', 'file-title', item.file.name);
  const subtitle = node('span', 'file-subtitle');
  const error = node('span', 'file-error');
  details.append(title, subtitle, error);
  const save = button(`下载 ${item.file.name}`, '↓', () => download(item));
  const remove = button(`移除 ${item.file.name}`, '×', () => {
    if (item.status === 'running') return;
    const index = items.indexOf(item);
    if (index < 0) return;
    item.removed = true; items.splice(index, 1);
    if (selectedId === item.id) selectedId = items[0]?.id ?? null;
    render();
  });
  const actions = node('div', 'file-actions'); actions.append(save, remove);
  row.append(thumb, details, actions);
  return { node: row, details, subtitle, error, save, remove };
}
function updateRow(row, item, active) {
  row.node.classList.toggle('selected', active);
  row.details.setAttribute('aria-pressed', String(active));
  const parts = [node('span', '', formatBytes(item.file.size))];
  if (item.blob) {
    const saving = savingsPercent(item.file.size, item.blob.size);
    parts.push(node('span', 'arrow', '→'), node('span', 'file-result-size', formatBytes(item.blob.size)), node('span', `file-outcome${saving ? '' : ' unchanged'}`, saving ? `−${saving.toFixed(1)}%` : '体积不变'));
  } else if (item.status === 'running') {
    parts.push(node('span', 'spinner'), node('span', '', `${phaseLabel(item.progress)} · ${item.progress?.processed ?? 0}/${item.imageCount}`));
  } else {
    const label = { inspecting: '检查文档', ready: `${item.imageCount ?? 0} 张 JPG / PNG`, cancelled: '已停止', error: '未完成' }[item.status];
    parts.push(node('span', item.status === 'error' ? 'file-outcome error' : '', label));
  }
  row.subtitle.replaceChildren(...parts);
  row.error.hidden = !item.error; row.error.textContent = item.error || '';
  row.save.disabled = !item.blob; row.remove.disabled = item.status === 'running';
}
const queue = createQueueView($('file-list'), {
  createRow, updateRow,
  snapshot: (item, active) => [active, item.status, item.blob, item.error, item.progress, item.imageCount],
});
const render = frameRenderer(() => {
  document.body.dataset.processing = String(running);
  $('file-count').textContent = String(items.length);
  $('empty-queue').hidden = items.length > 0;
  $('clear').disabled = !items.length && !ingesting;
  $('clear').textContent = running || ingesting ? '停止并清空' : '清空';
  $('strength').disabled = running; $('reset-strength').disabled = running;
  $('start').disabled = packaging || Boolean(ingesting) || !items.some(item => item.archive);
  $('start').textContent = running ? '停止处理' : items.some(item => item.blob) ? '重新压缩 ↗' : '开始压缩 ↗';
  $('download-all').disabled = running || packaging || !items.some(item => item.blob);
  $('download-all').textContent = packaging ? '打包中…' : '打包下载';
  const done = items.filter(item => item.blob);
  const saved = done.reduce((sum, item) => sum + item.file.size - item.blob.size, 0);
  const active = items.find(item => item.status === 'running');
  $('queue-summary').textContent = active ? `${phaseLabel(active.progress)} · ${active.file.name}`
    : running ? '正在准备文档…' : ingesting ? '正在检查文档…'
    : done.length ? `已完成 ${done.length} 份 · 共减少 ${formatBytes(saved)}${items.some(item => item.status === 'error') ? ' · 部分文档未完成' : ''}`
    : items.some(item => item.status === 'error') ? '部分文档无法处理，请查看具体原因。'
    : items.some(item => item.status === 'cancelled') ? '已停止，可继续处理或清空队列'
    : items.length ? `${items.length} 份文档，等待处理` : '准备好，就开始。';
  queue.sync(items, selectedId);
  renderDetail();
});
function renderDetail() {
  const item = selected();
  $('document-empty').hidden = Boolean(item); $('document-detail').hidden = !item;
  if (!item) return;
  $('document-name').textContent = item.file.name;
  $('source-size').textContent = formatBytes(item.file.size);
  $('image-count').textContent = item.archive ? `${item.imageCount} 张` : '—';
  $('result-size').textContent = item.blob ? formatBytes(item.blob.size) : '—';
  $('saving').textContent = item.blob ? `${savingsPercent(item.file.size, item.blob.size).toFixed(1)}%` : '—';
  const stats = item.stats ?? item.progress;
  const total = item.imageCount ?? 0;
  $('document-progress').max = Math.max(1, total);
  $('document-progress').value = stats?.processed ?? 0;
  $('progress-count').textContent = `${stats?.processed ?? 0} / ${total}`;
  $('progress-label').textContent = item.status === 'running' ? phaseLabel(item.progress)
    : ({ ready: '等待处理', inspecting: '检查文档', done: '处理完成', error: '处理未完成', cancelled: '已停止' })[item.status];
  $('current-image').textContent = item.status === 'running' ? item.progress?.currentName ?? '' : '';
  $('document-result').classList.toggle('error', item.status === 'error');
  $('document-result').textContent = item.error || (item.blob
    ? `已缩小 ${item.stats.compressed} 张图片，其他图片原样保留 · 强度 ${item.usedStrength} · ${formatDuration(item.milliseconds)}`
    : item.archive ? `发现 ${total} 张 JPG / PNG${item.otherMediaCount ? `；另有 ${item.otherMediaCount} 个媒体文件将原样保留` : ''}。${total ? '正文、样式和引用不改写。' : '没有可压缩图片，处理后返回原文件。'}` : '');
  $('document-warning').hidden = !item.stats?.skipped;
  $('document-warning').textContent = item.stats?.skipped ? `${item.stats.skipped} 张图片无法处理，已保留原样。` : '';
  $('document-warning').title = item.warnings?.join('\n') ?? '';
  $('download-document').disabled = !item.blob;
}
async function addFiles(files) {
  const token = ingestionToken;
  ingesting++; render();
  try {
    for (const file of files) {
      if (token !== ingestionToken) break;
      const item = { id: crypto.randomUUID(), file, status: 'inspecting', error: '' };
      items.push(item); selectedId ??= item.id; render();
      try {
        const info = await inspectDocx(file);
        if (token !== ingestionToken) break;
        if (item.removed) continue;
        Object.assign(item, info); item.status = 'ready';
      } catch (error) {
        if (token !== ingestionToken) break;
        if (item.removed) continue;
        item.status = 'error'; item.error = error.message;
      }
      render();
    }
  } finally {
    if (token === ingestionToken) { ingesting--; $('file-input').value = ''; render(); }
  }
}
async function start() {
  if (running) { currentAbort?.abort(); return; }
  const strength = Number($('strength').value);
  let pending = items.filter(item => item.archive && (item.status !== 'done' || item.usedStrength !== strength));
  if (!pending.length) pending = items.filter(item => item.archive);
  if (!pending.length) return;
  const token = ++runToken, controller = new AbortController();
  running = true; currentAbort = controller;
  for (const item of pending) { item.blob = null; item.stats = null; item.progress = null; item.warnings = []; item.error = ''; item.status = 'ready'; }
  render();
  try {
    // Only one document's expanded media is live at once. Its image pool remains
    // CPU/memory-aware and may process several small embedded images concurrently.
    for (const item of pending) {
      if (token !== runToken || controller.signal.aborted) break;
      if (item.removed) continue;
      item.status = 'running'; render();
      try {
        const result = await compressDocx(item.file, strength, {
          archive: item.archive, signal: controller.signal,
          onProgress: progress => { if (token === runToken && !item.removed) { item.progress = progress; render(); } },
        });
        if (token !== runToken || item.removed) break;
        Object.assign(item, result); item.usedStrength = strength; item.status = 'done';
      } catch (error) {
        if (token !== runToken || item.removed) break;
        item.status = controller.signal.aborted ? 'cancelled' : 'error';
        item.error = controller.signal.aborted ? '' : error.message;
      }
      render();
    }
  } finally {
    if (token === runToken) {
      if (controller.signal.aborted) for (const item of pending) if (item.status === 'ready' || item.status === 'running') item.status = 'cancelled';
      running = false; currentAbort = null; render();
    }
  }
}
$('file-input').addEventListener('change', event => { void addFiles(Array.from(event.target.files)); });
$('drop-zone').addEventListener('click', () => $('file-input').click());
window.addEventListener('dragover', event => { if (event.dataTransfer?.types.includes('Files')) { event.preventDefault(); $('drop-zone').classList.add('dragging'); } });
window.addEventListener('dragleave', event => { if (!event.relatedTarget) $('drop-zone').classList.remove('dragging'); });
window.addEventListener('drop', event => { event.preventDefault(); $('drop-zone').classList.remove('dragging'); if (event.dataTransfer?.files.length) void addFiles(Array.from(event.dataTransfer.files)); });
$('start').addEventListener('click', () => { void start(); });
$('clear').addEventListener('click', () => {
  ++runToken; ++ingestionToken; currentAbort?.abort(); currentAbort = null;
  for (const item of items) item.removed = true;
  items.length = 0; selectedId = null; running = false; ingesting = 0; render();
});
function syncStrength() { $('strength-value').value = $('strength').value; $('strength').style.setProperty('--fill', `${$('strength').value}%`); }
$('strength').addEventListener('input', syncStrength);
$('reset-strength').addEventListener('click', () => { $('strength').value = '50'; syncStrength(); });
$('download-document').addEventListener('click', () => download(selected()));
$('download-all').addEventListener('click', async () => {
  if (packaging) return;
  const entries = items.filter(item => item.blob).map(item => ({ name: outputName(item.file.name, 'docx'), blob: item.blob }));
  packaging = true; render();
  try { downloadBlob(await createZip(entries), 'picoli-documents.zip'); }
  catch (error) { toast(error.message); }
  finally { packaging = false; render(); }
});
window.addEventListener('pagehide', () => currentAbort?.abort());
render();
