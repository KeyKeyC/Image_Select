import type { MediaItem } from "../types";
import { currentMatches, type MatchContext } from "./matches.ts";

export interface DuelSession extends MatchContext {
  readOnly: boolean;
  videos: number;
}
export type Side = "A" | "B";
export type Decision = "select" | "keep" | "rejectOthers";
export type DuelMode = "split" | "wipe" | "overlay" | "difference";
export const DUEL_MODES: Record<DuelMode, string> = {
  split: "并排", wipe: "滑动", overlay: "叠加", difference: "差异",
};

export function duelSession(
  ordered: MediaItem[], selection: ReadonlySet<string> | null, session: number, readOnly: boolean
): DuelSession {
  const seen = new Set<string>();
  const items: MediaItem[] = [];
  let videos = 0;
  for (const item of ordered) {
    if (seen.has(item.id) || (selection && !selection.has(item.id))) continue;
    seen.add(item.id);
    if (item.media_type === "image") items.push(item);
    else videos++;
  }
  if (items.length < 2) throw new Error("请先选择至少 2 张照片，视频不参与逐轮优选");
  if (items.length > 10_000) throw new Error("单次最多优选 10000 张照片，请缩小选区");
  return { items, selected: items.map(i => i.id), session, activeId: items[0].id, videos, readOnly };
}

// Only store a side per decision. An unpaired last photo advances exactly once.
export function duelStep(candidates: MediaItem[], choices: Side[]) {
  if (candidates.length < 2 || choices.length >= candidates.length) throw new Error("优选进度无效");
  let rows = candidates, at = 0, round = 1;
  while (rows.length > 1) {
    const count = Math.floor(rows.length / 2);
    const next: MediaItem[] = [];
    for (let pair = 0; pair < count; pair++) {
      const a = rows[2 * pair], b = rows[2 * pair + 1];
      if (at === choices.length) {
        return { round, pair: pair + 1, count, a, b, bye: rows.length % 2 === 1, winner: null };
      }
      next.push(choices[at++] === "A" ? a : b);
    }
    if (rows.length % 2) next.push(rows[rows.length - 1]);
    rows = next;
    round++;
  }
  return { round: round - 1, pair: 1, count: 1, a: rows[0], b: null, bye: false, winner: rows[0] };
}

export function duelCurrent(context: DuelSession, session: number, available: MediaItem[]) {
  if (!currentMatches(context, session, available, context.selected)) return false;
  const now = new Map(available.map(i => [i.id, i]));
  return context.items.every(item => {
    const next = now.get(item.id);
    return next && next.status === item.status && next.rotation === item.rotation &&
      next.flip_h === item.flip_h && next.flip_v === item.flip_v;
  });
}

export interface Framing { scale: number; x: number; y: number; dx: number; dy: number }
export const FIT: Framing = { scale: 1, x: 0, y: 0, dx: 0, dy: 0 };

export function limitFraming(f: Framing) {
  const max = (f.scale - 1) / 2;
  const clamp = (v: number, edge: number) => edge === 0 ? 0 : Math.max(-edge, Math.min(v, edge));
  return { ...f, x: clamp(f.x, max), y: clamp(f.y, max),
    dx: clamp(f.dx, 0.48), dy: clamp(f.dy, 0.48) };
}

// Pan is relative to the viewport, B's manual alignment to the unscaled photo.
export function zoomAt(f: Framing, factor: number, px = 0, py = 0): Framing {
  const scale = Math.max(1, Math.min(12, f.scale * factor));
  return limitFraming({ ...f, scale,
    x: px - (px - f.x) * scale / f.scale, y: py - (py - f.y) * scale / f.scale });
}
