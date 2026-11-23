import type { LiveNode } from "../shared/types";

export const COL = 320;
export const ROW = 240;

/**
 * Places every node that hasn't been dragged: children sit below their parent, spread by the width
 * of their own subtrees, so tangents never overlap their siblings' tangents.
 */
export function layout(nodes: LiveNode[]): Map<string, { x: number; y: number }> {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const kids = new Map<string, LiveNode[]>();
  const roots: LiveNode[] = [];
  for (const n of nodes) {
    if (n.parentId && byId.has(n.parentId)) {
      const list = kids.get(n.parentId) ?? [];
      list.push(n);
      kids.set(n.parentId, list);
    } else roots.push(n);
  }
  const width = new Map<string, number>();
  const measure = (n: LiveNode): number => {
    const w = Math.max(1, (kids.get(n.id) ?? []).reduce((s, k) => s + measure(k), 0));
    width.set(n.id, w);
    return w;
  };
  roots.forEach(measure);

  const pos = new Map<string, { x: number; y: number }>();
  const place = (n: LiveNode, auto: { x: number; y: number }) => {
    const p = n.position ?? auto;
    pos.set(n.id, p);
    const children = (kids.get(n.id) ?? []).sort((a, b) => a.createdAt - b.createdAt);
    const total = width.get(n.id)!;
    let x = p.x - ((total - 1) * COL) / 2;
    for (const k of children) {
      const w = width.get(k.id)!;
      place(k, { x: x + ((w - 1) * COL) / 2, y: p.y + ROW });
      x += w * COL;
    }
  };
  let x = 0;
  for (const r of roots.sort((a, b) => a.createdAt - b.createdAt)) {
    const w = width.get(r.id)!;
    place(r, { x: x + ((w - 1) * COL) / 2, y: 0 });
    x += w * COL + COL / 2;
  }
  return pos;
}
