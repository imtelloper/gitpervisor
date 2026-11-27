// Auto-layout for ERDs — erdway WEBAPP/src/utils/erdAutoLayout.mjs 포팅 (알고리즘 동일).
//
// Goal: arrange tables so the canvas is readable at a glance — related tables
// grouped together, no overlaps, generous breathing room. Callers pass an
// opaque `key` per table (the import uses the table name; the editor uses the
// table id) and relations reference those same keys.
//
// Strategy:
//   1. Estimate each table's rendered height from its column count.
//   2. Find connected components from the relations.
//   3. Lay each multi-table component out:
//      - 허브(최다 연결 테이블)의 연결 수가 HUB_MIN_DEGREE 이상이면 **팔방 배치** —
//        허브를 3×3 그리드 중앙에 두고 가지들을 주변 8칸에 분산한다.
//      - 그 미만이면 기존 좌→우 계층 배치(BFS 레이어 = 세로 열).
//   4. Treat every component (cluster or lone table) as a block and shelf-pack
//      the blocks into a tidy "brick wall", tallest first, choosing the wrap
//      width so the whole drawing lands near a 16:9 monitor aspect.

import type { ErdRelation, ErdTable } from '../erd-types';
import { estimateColumnsWidth, tableHeight, type WidthDisplay } from './tableWidth';

/** computeLayout 결과 — 그대로 erdTablesUpdate 의 patch(posX·posY)가 된다. */
export type ErdTablePosition = { tableId: string; posX: number; posY: number };

// --- Rendered-size model. 폭·높이 모두 tableWidth.ts 의 공유 모델을 쓴다 —
//     여기서 자체 상수를 들고 있으면 에디터의 실제 렌더 높이와 어긋나 자동 정렬이
//     테이블 높이를 과소평가하고 세로 간격이 무너진다.
const TABLE_W = 640;
const heightOf = tableHeight;

// --- Spacing -----------------------------------------------------------------
// Related tables need corridor room for their relation edges (GAP_X/GAP_Y);
// unrelated blocks carry no edges between them, so they pack tighter.
const GAP_X = 240; // between hierarchy layers inside a cluster (parent → child)
const GAP_Y = 120; // vertical gap when stacking tables in a column
const BLOCK_GAP = 180; // between unrelated blocks (clusters / lone tables)
const MARGIN = 180; // canvas inset for the whole drawing
const TARGET_RATIO = 16 / 9; // pack toward a monitor-like aspect (see below)

// 허브가 이 수 이상과 연결되면 한 열로 쌓지 않고 팔방으로 흩는다. 한 열 배치는
// 위성이 늘수록 선형으로 높아져(위성 18개 × 100컬럼 테이블 ≈ 2만 px) 화면 밖으로
// 벗어나고, 모든 관계선이 한 복도에 몰려 읽을 수 없게 된다.
const HUB_MIN_DEGREE = 4;

export type LayoutTableInput = {
  key: string;
  columnCount: number;
  /** Per-table rendered width (estimateTableWidth); omitted → the legacy fixed TABLE_W. */
  width?: number;
};

export type LayoutRelationInput = {
  /** `fromKey` is the FK / child side, `toKey` the referenced / parent side. */
  fromKey: string;
  toKey: string;
};

export type LayoutResult = {
  positions: Map<string, { x: number; y: number }>;
  width: number;
  height: number;
};

type Box = { key: string; w: number; h: number };
type Placement = { key: string; x: number; y: number };
type Block = { w: number; h: number; placements: Placement[] };

/** 원본 erdway computeLayout — key 기반 코어 (positive quadrant, origin top-left). */
export function computeLayoutKeyed(
  tables: LayoutTableInput[],
  relations: LayoutRelationInput[],
): LayoutResult {
  const box = new Map<string, Box>(
    tables.map((t) => [t.key, { key: t.key, w: t.width ?? TABLE_W, h: heightOf(t.columnCount) }]),
  );

  // Undirected adjacency — relationship direction is shown by the edge markers,
  // not by layout position, so the layout only cares about connectivity.
  const adj = new Map<string, Set<string>>([...box.keys()].map((k) => [k, new Set<string>()]));
  for (const r of relations) {
    if (!box.has(r.fromKey) || !box.has(r.toKey) || r.fromKey === r.toKey) continue;
    adj.get(r.fromKey)!.add(r.toKey);
    adj.get(r.toKey)!.add(r.fromKey);
  }

  // Connected components.
  const seen = new Set<string>();
  const components: string[][] = [];
  for (const start of box.keys()) {
    if (seen.has(start)) continue;
    const stack = [start];
    const comp: string[] = [];
    seen.add(start);
    while (stack.length) {
      const n = stack.pop()!;
      comp.push(n);
      for (const m of adj.get(n)!) {
        if (!seen.has(m)) {
          seen.add(m);
          stack.push(m);
        }
      }
    }
    components.push(comp);
  }

  // Each component becomes a positioned block (local coords, origin 0,0).
  const blocks = components.map((keys) =>
    keys.length === 1 ? singletonBlock(keys[0], box) : clusterBlock(keys, box, adj),
  );

  // Shelf-pack the blocks: tallest first so big clusters anchor the top rows
  // and shorter tables fill in beside them — a compact, tidy brick wall.
  blocks.sort((a, b) => b.h - a.h);

  // Pick the shelf wrap width that lands the packed drawing near a 16:9
  // monitor aspect, so the whole diagram reads in one screenful instead of
  // scrolling tall. Shelf packing roughly conserves area, so start from
  // √(area · ratio) and refine with a couple of fixpoint passes against the
  // ACTUAL packed size (gaps and shelf slack make the estimate drift).
  const widest = Math.max(...blocks.map((b) => b.w));
  let area = 0;
  for (const b of blocks) area += (b.w + BLOCK_GAP) * (b.h + BLOCK_GAP);
  let wrapW = Math.max(widest, Math.sqrt(area * TARGET_RATIO));
  let packed = shelfPack(blocks, wrapW);
  for (let i = 0; i < 3; i += 1) {
    const ratio = packed.width / packed.height;
    if (Math.abs(ratio - TARGET_RATIO) < TARGET_RATIO * 0.12) break;
    wrapW = Math.max(widest, Math.sqrt(packed.width * packed.height * TARGET_RATIO));
    packed = shelfPack(blocks, wrapW);
  }
  return packed;
}

/** Left→right, top→bottom shelf packing with wrapping at `wrapW`. */
function shelfPack(blocks: Block[], wrapW: number): LayoutResult {
  let cursorX = MARGIN;
  let cursorY = MARGIN;
  let shelfH = 0;
  let maxX = MARGIN;
  const positions = new Map<string, { x: number; y: number }>();
  for (const blk of blocks) {
    if (cursorX > MARGIN && cursorX + blk.w > MARGIN + wrapW) {
      cursorY += shelfH + BLOCK_GAP; // new shelf
      cursorX = MARGIN;
      shelfH = 0;
    }
    for (const p of blk.placements) {
      positions.set(p.key, { x: Math.round(cursorX + p.x), y: Math.round(cursorY + p.y) });
    }
    cursorX += blk.w + BLOCK_GAP;
    shelfH = Math.max(shelfH, blk.h);
    maxX = Math.max(maxX, cursorX - BLOCK_GAP);
  }
  return { positions, width: maxX + MARGIN, height: cursorY + shelfH + MARGIN };
}

/** A lone table is a 1×1 block. */
function singletonBlock(key: string, box: Map<string, Box>): Block {
  const b = box.get(key)!;
  return { w: b.w, h: b.h, placements: [{ key, x: 0, y: 0 }] };
}

/**
 * 연결 성분 하나를 배치한다. 허브(최다 연결 테이블)의 차수에 따라 전략이 갈린다.
 *   - 차수 ≥ HUB_MIN_DEGREE → 팔방 배치(radialBlock)
 *   - 그 미만               → 좌→우 계층 배치(layeredBlock)
 */
function clusterBlock(keys: string[], box: Map<string, Box>, adj: Map<string, Set<string>>): Block {
  const set = new Set(keys);
  const nbrs = (k: string): string[] => [...adj.get(k)!].filter((x) => set.has(x));
  const root = [...keys].sort((a, b) => nbrs(b).length - nbrs(a).length || (a < b ? -1 : 1))[0];
  return nbrs(root).length >= HUB_MIN_DEGREE
    ? radialBlock(root, keys, box, adj)
    : layeredBlock(root, keys, box, adj);
}

/**
 * 팔방 배치. 허브를 3×3 그리드 한가운데 두고, 허브에서 뻗은 각 가지(1차 위성 +
 * 그 하위 트리)를 주변 8칸에 나눠 담는다.
 *
 * 3×3 그리드라 칸끼리 겹칠 수 없고, 좌/우·모서리 칸은 세로 스택, 상/하 칸은 가로
 * 행이라 허브를 중심으로 사방으로 퍼진다. 상/하 칸은 허브와 X 범위가 겹치므로
 * 라우터가 테이블 상/하 핸들을 쓰고, 모서리·좌우 칸은 X가 떨어져 있어 컬럼 좌/우
 * 핸들을 쓴다 — 두 경로가 서로 다른 복도를 차지해 선이 엉키지 않는다.
 */
function radialBlock(
  root: string,
  keys: string[],
  box: Map<string, Box>,
  adj: Map<string, Set<string>>,
): Block {
  const set = new Set(keys);
  const nbrs = (k: string): string[] => [...adj.get(k)!].filter((x) => set.has(x));

  // 허브에서 BFS — 각 노드가 어느 1차 위성의 가지에 속하는지 정한다.
  const branchOf = new Map<string, string>();
  const visited = new Set<string>([root]);
  const queue: string[] = [];
  for (const s of nbrs(root).sort()) {
    branchOf.set(s, s);
    visited.add(s);
    queue.push(s);
  }
  while (queue.length) {
    const cur = queue.shift()!;
    for (const nb of nbrs(cur)) {
      if (visited.has(nb)) continue;
      visited.add(nb);
      branchOf.set(nb, branchOf.get(cur)!);
      queue.push(nb);
    }
  }
  for (const k of keys) if (k !== root && !branchOf.has(k)) branchOf.set(k, k); // 안전망

  // 가지별 하위 블록. 가지가 여러 테이블이면 기존 계층 배치를 재사용한다.
  const byBranch = new Map<string, string[]>();
  for (const [k, b] of branchOf) {
    const arr = byBranch.get(b);
    if (arr) arr.push(k);
    else byBranch.set(b, [k]);
  }
  const branches = [...byBranch.entries()]
    .map(([sat, ks]) =>
      ks.length === 1 ? singletonBlock(sat, box) : layeredBlock(sat, ks, box, adj),
    )
    // 큰 가지부터 배치해야 그리디 분배가 고르게 떨어진다(LPT).
    .sort((a, b) => cost(b) - cost(a));

  // 8칸에 그리디 분배. 칸별 부하 같은 대리 지표가 아니라 **실제 목표**(완성될 3×3
  // 그리드를 16:9 로 정규화한 바운딩 박스)를 직접 최소화한다. 대리 지표를 쓰면
  // 큰 테이블이 세 그리드 행에 하나씩 흩어져 높이가 3배가 되는데, 그리드 행 높이는
  // max 이고 행끼리는 더해지므로 큰 것들은 같은 행(가로 배열)에 몰아야 낮아진다.
  const dirs = ['n', 's', 'w', 'e', 'nw', 'ne', 'sw', 'se'] as const;
  type Dir = (typeof dirs)[number];
  const isRow = (d: Dir) => d === 'n' || d === 's';
  const bucket = new Map<Dir, Block[]>(dirs.map((d) => [d, []]));

  type Dims = { w: number; h: number; n: number };
  const dim = new Map<Dir, Dims>(dirs.map((d) => [d, { w: 0, h: 0, n: 0 }]));
  const hubBox = box.get(root)!;
  const withBlock = (d: Dir, cur: Dims, b: Block): Dims =>
    isRow(d)
      ? { w: cur.w + (cur.n ? GAP_X : 0) + b.w, h: Math.max(cur.h, b.h), n: cur.n + 1 }
      : { h: cur.h + (cur.n ? GAP_Y : 0) + b.h, w: Math.max(cur.w, b.w), n: cur.n + 1 };
  const span = (sizes: number[], gap: number) =>
    Math.max(0, sizes.reduce((a, s) => a + (s > 0 ? s + gap : 0), 0) - gap);
  const gridCost = (od: Dir, odims: Dims): number => {
    const g = (d: Dir) => (d === od ? odims : dim.get(d)!);
    const w = span(
      [
        Math.max(g('nw').w, g('w').w, g('sw').w),
        Math.max(hubBox.w, g('n').w, g('s').w),
        Math.max(g('ne').w, g('e').w, g('se').w),
      ],
      GAP_X,
    );
    const h = span(
      [
        Math.max(g('nw').h, g('n').h, g('ne').h),
        Math.max(g('w').h, hubBox.h, g('e').h),
        Math.max(g('sw').h, g('s').h, g('se').h),
      ],
      GAP_Y,
    );
    return Math.max(w / TARGET_RATIO, h);
  };

  // 방향별 개수 상한 — 순수하게 넓이만 최소화하면 전부 한쪽(위·좌우)에 몰려
  // "허브를 둘러싼다"는 성질이 깨진다. 균등 분산을 제약으로 걸고, 그 안에서
  // 목표를 최소화한다. 상한을 넘긴 방향은 후보에서 빠진다.
  const cap = Math.ceil(branches.length / dirs.length);
  for (const blk of branches) {
    let best: Dir | null = null;
    let bestCost = Infinity;
    for (const d of dirs) {
      if (bucket.get(d)!.length >= cap) continue;
      const c = gridCost(d, withBlock(d, dim.get(d)!, blk));
      if (c < bestCost) {
        bestCost = c;
        best = d;
      }
    }
    const d = best ?? dirs[0]; // 이론상 도달 불가 (cap × 8 ≥ 가지 수)
    bucket.get(d)!.push(blk);
    dim.set(d, withBlock(d, dim.get(d)!, blk));
  }

  // 한 칸이 무한정 길어지지 않도록 예산을 준다. 컬럼 100개짜리 테이블(≈3,000px)이
  // 여럿 한 스택에 몰리면 칸 하나가 화면 수십 배 높이가 되므로, 예산을 넘으면
  // 옆으로 접어(세로 스택 → 여러 서브 열) 남는 가로 축으로 흘려보낸다.
  // 예산은 전체 넓이에서 역산한 16:9 목표 높이.
  let area = (box.get(root)!.w + GAP_X) * (box.get(root)!.h + GAP_Y);
  for (const b of branches) area += (b.w + GAP_X) * (b.h + GAP_Y);
  const hBudget = Math.sqrt(area / TARGET_RATIO);
  const wBudget = hBudget * TARGET_RATIO;

  const cellOf = (d: Dir): Block =>
    isRow(d) ? stackRow(bucket.get(d)!, wBudget) : stackCol(bucket.get(d)!, hBudget);
  const cells: Record<Dir | 'hub', Block> = {
    nw: cellOf('nw'), n: cellOf('n'), ne: cellOf('ne'),
    w: cellOf('w'), hub: singletonBlock(root, box), e: cellOf('e'),
    sw: cellOf('sw'), s: cellOf('s'), se: cellOf('se'),
  };

  // 3×3 그리드 조립. 빈 칸(폭/높이 0)은 간격도 먹지 않는다.
  const grid: (Dir | 'hub')[][] = [
    ['nw', 'n', 'ne'],
    ['w', 'hub', 'e'],
    ['sw', 's', 'se'],
  ];
  const colW = [0, 1, 2].map((c) => Math.max(...grid.map((row) => cells[row[c]].w)));
  const rowH = [0, 1, 2].map((r) => Math.max(...grid[r].map((d) => cells[d].h)));
  const offsets = (sizes: number[], gap: number): number[] => {
    const out: number[] = [];
    let cur = 0;
    for (const s of sizes) {
      out.push(cur);
      if (s > 0) cur += s + gap;
    }
    return out;
  };
  const xs = offsets(colW, GAP_X);
  const ys = offsets(rowH, GAP_Y);

  const placements: Placement[] = [];
  grid.forEach((row, r) =>
    row.forEach((d, c) => {
      const cell = cells[d];
      if (!cell.placements.length) return;
      // 칸 안에서 가운데 정렬 — 허브가 그리드 중앙에 오고 위성이 그 둘레에 고르게 선다.
      const dx = xs[c] + (colW[c] - cell.w) / 2;
      const dy = ys[r] + (rowH[r] - cell.h) / 2;
      for (const p of cell.placements) placements.push({ key: p.key, x: p.x + dx, y: p.y + dy });
    }),
  );

  const totalW = xs[2] + colW[2];
  const totalH = ys[2] + rowH[2];
  return { w: totalW, h: totalH, placements };
}

/** 블록의 정규화 크기 — 세로/가로 어느 축으로 자라든 같은 잣대로 비교하기 위함. */
const cost = (b: Block): number => Math.max(b.h, b.w / TARGET_RATIO);

/**
 * 블록들을 세로로 쌓는다. 누적 높이가 budget 을 넘으면 새 서브 열로 접어 오른쪽에
 * 붙인다(각 서브 열 안에서는 가로 가운데 정렬). budget 생략 시 한 열로만 쌓는다.
 */
function stackCol(blocks: Block[], budget = Infinity): Block {
  if (!blocks.length) return { w: 0, h: 0, placements: [] };
  const cols: Block[][] = [[]];
  let colH = 0;
  for (const b of blocks) {
    const last = cols[cols.length - 1];
    if (last.length && colH + GAP_Y + b.h > budget) {
      cols.push([b]);
      colH = b.h;
    } else {
      last.push(b);
      colH += (last.length > 1 ? GAP_Y : 0) + b.h;
    }
  }
  const placements: Placement[] = [];
  let x = 0;
  let maxH = 0;
  for (const col of cols) {
    const w = Math.max(...col.map((b) => b.w));
    let y = 0;
    for (const b of col) {
      const dx = x + (w - b.w) / 2;
      for (const p of b.placements) placements.push({ key: p.key, x: p.x + dx, y: p.y + y });
      y += b.h + GAP_Y;
    }
    maxH = Math.max(maxH, y - GAP_Y);
    x += w + GAP_X;
  }
  return { w: x - GAP_X, h: maxH, placements };
}

/** stackCol 의 전치 — 가로로 늘어놓고, budget 을 넘으면 아래 행으로 접는다. */
function stackRow(blocks: Block[], budget = Infinity): Block {
  if (!blocks.length) return { w: 0, h: 0, placements: [] };
  const rows: Block[][] = [[]];
  let rowW = 0;
  for (const b of blocks) {
    const last = rows[rows.length - 1];
    if (last.length && rowW + GAP_X + b.w > budget) {
      rows.push([b]);
      rowW = b.w;
    } else {
      last.push(b);
      rowW += (last.length > 1 ? GAP_X : 0) + b.w;
    }
  }
  const placements: Placement[] = [];
  let y = 0;
  let maxW = 0;
  for (const row of rows) {
    const h = Math.max(...row.map((b) => b.h));
    let x = 0;
    for (const b of row) {
      const dy = y + (h - b.h) / 2;
      for (const p of b.placements) placements.push({ key: p.key, x: p.x + x, y: p.y + dy });
      x += b.w + GAP_X;
    }
    maxW = Math.max(maxW, x - GAP_X);
    y += h + GAP_Y;
  }
  return { w: maxW, h: y - GAP_Y, placements };
}

/**
 * Lay a connected component out as a left→right hierarchy rooted at `root`.
 * Each BFS layer is a single vertical column to the RIGHT of the previous one,
 * so every relation edge fans out to ONE side and the corridor between adjacent
 * layers is always empty — no edge is hidden behind a table.
 */
function layeredBlock(
  root: string,
  keys: string[],
  box: Map<string, Box>,
  adj: Map<string, Set<string>>,
): Block {
  const set = new Set(keys);
  const nbrs = (k: string): string[] => [...adj.get(k)!].filter((x) => set.has(x));

  // BFS layers: each layer one column further right.
  const colOf = new Map<string, number>([[root, 0]]);
  const queue = [root];
  while (queue.length) {
    const cur = queue.shift()!;
    const c = colOf.get(cur)!;
    for (const nb of nbrs(cur)) {
      if (colOf.has(nb)) continue;
      colOf.set(nb, c + 1);
      queue.push(nb);
    }
  }
  for (const k of keys) if (!colOf.has(k)) colOf.set(k, 1); // safety (disconnected)

  // Group into columns, left→right. Within a column, stack shortest-first.
  // A column is as wide as its widest table (tables vary in width now).
  const byCol = new Map<number, string[]>();
  for (const [k, c] of colOf) {
    const arr = byCol.get(c);
    if (arr) arr.push(k);
    else byCol.set(c, [k]);
  }
  const colIndexes = [...byCol.keys()].sort((a, b) => a - b);
  const columns = colIndexes.map((c) => {
    const ks = byCol.get(c)!.sort((a, b) => box.get(a)!.h - box.get(b)!.h || (a < b ? -1 : 1));
    const stackH = ks.reduce((a, k) => a + box.get(k)!.h, 0) + Math.max(0, ks.length - 1) * GAP_Y;
    const colW = Math.max(...ks.map((k) => box.get(k)!.w));
    return { ks, stackH, colW };
  });
  const blockH = Math.max(...columns.map((d) => d.stackH));

  // Centre each column vertically. The relation router uses horizontal (clean,
  // column-level) handles when two tables' centres are roughly level, and the
  // table's top/bottom only when one sits far above/below the other. Centring
  // the children on the cluster mid-line keeps them near a tall parent's centre,
  // so edges stay horizontal instead of being forced up over the top.
  const placements: Placement[] = [];
  let colX = 0;
  for (const d of columns) {
    let y = (blockH - d.stackH) / 2;
    for (const k of d.ks) {
      // Centre narrower tables within their column.
      placements.push({ key: k, x: colX + (d.colW - box.get(k)!.w) / 2, y });
      y += box.get(k)!.h + GAP_Y;
    }
    colX += d.colW + GAP_X;
  }

  return { w: colX - GAP_X, h: blockH, placements };
}

/**
 * ErdTable / ErdRelation 어댑터.
 *
 * 원본 erdway의 두 소비자(에디터 자동 정렬 버튼, DDL 임포트)와 동일하게
 * 결과를 원점 중심으로 이동시킨다 — computeLayoutKeyed는 positive quadrant에
 * 그리는데, 캔버스는 원점 중심(±canvas/2)이므로 (-width/2, -height/2)만큼
 * 이동해야 전체 그림이 팬 가능한 영역 안에 들어간다.
 *
 * `display`를 넘기면 테이블별 폭을 estimateColumnsWidth로 추정해 사용하고
 * (원본 에디터 버튼과 동일), 생략하면 고정 폭 640(TABLE_W)을 쓴다.
 */
export function computeLayout(
  tables: ErdTable[],
  relations: ErdRelation[],
  display?: WidthDisplay,
): ErdTablePosition[] {
  if (tables.length === 0) return [];
  const packed = computeLayoutKeyed(
    tables.map((t) => ({
      key: t.id,
      columnCount: t.columns.length,
      width: display ? estimateColumnsWidth(t.columns, display, true) : undefined,
    })),
    relations.map((r) => ({ fromKey: r.fromTableId, toKey: r.toTableId })),
  );
  const offsetX = packed.width / 2;
  const offsetY = packed.height / 2;
  return tables.map((t) => {
    const p = packed.positions.get(t.id);
    if (!p) return { tableId: t.id, posX: t.posX, posY: t.posY };
    return { tableId: t.id, posX: p.x - offsetX, posY: p.y - offsetY };
  });
}
