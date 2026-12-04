/** Keep row DOM and listeners stable. The caller chooses the small state snapshot
 * that affects a row; unchanged rows incur no DOM writes, even after other tasks
 * finish. Supports removals/reordering without rebuilding the entire list.
 */
export function createQueueView(container, { snapshot, createRow, updateRow }) {
  const rows = new Map();
  return {
    sync(items, selectedId) {
      const ids = new Set();
      let anchor = container.firstElementChild;
      for (const item of items) {
        ids.add(item.id);
        let entry = rows.get(item.id);
        if (!entry) {
          entry = { row: createRow(item), state: null };
          rows.set(item.id, entry);
        }
        const state = snapshot(item, item.id === selectedId);
        if (!entry.state || state.some((value, i) => value !== entry.state[i])) {
          updateRow(entry.row, item, item.id === selectedId);
          entry.state = state;
        }
        if (entry.row.node !== anchor) container.insertBefore(entry.row.node, anchor);
        anchor = entry.row.node.nextElementSibling;
      }
      for (const [id, entry] of rows) {
        if (!ids.has(id)) {
          entry.row.node.remove();
          rows.delete(id);
        }
      }
    },
  };
}

/** At most one paint/update callback per animation frame, including bursty workers. */
export function frameRenderer(render, requestFrame = requestAnimationFrame) {
  let scheduled = false;
  return () => {
    if (scheduled) return;
    scheduled = true;
    requestFrame(() => {
      scheduled = false;
      render();
    });
  };
}
