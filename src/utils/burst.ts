import type { MediaItem, SharpnessScore } from "../types";
import { parseExifTimestampMs } from "./captureTime.ts";
export { parseExifTimestampMs };

export interface BurstGroup {
  id: string;
  items: MediaItem[];
}

export interface GridDisplayEntry {
  item: MediaItem;
  burstId: string | null;
  burstTotal: number;
  burstIndex: number;
  burstCollapsed: boolean;
  burstMembers: MediaItem[];
  bestSharpnessId: string | null;
}

const NAME_SORT = new Intl.Collator("zh-CN", { numeric: true, sensitivity: "base" });

/**
 * Groups consecutive rapid-shot photos (delta <= 2s, same folder & camera) into burst stacks.
 */
export function detectBurstGroups(
  items: MediaItem[],
  maxGapMs = 2000
): {
  groups: BurstGroup[];
  byBurstId: Map<string, BurstGroup>;
  byItemId: Map<string, { group: BurstGroup; index: number }>;
} {
  const datedImages = items
    .filter((i) => i.media_type === "image")
    .map((item) => ({ item, ts: parseExifTimestampMs(item.date_taken) }))
    .filter((entry): entry is { item: MediaItem; ts: number } => entry.ts !== null);

  datedImages.sort((a, b) => {
    if (a.item.dir_path !== b.item.dir_path) {
      return a.item.dir_path < b.item.dir_path ? -1 : 1;
    }
    // Interleaved cameras must not split each other's bursts. Unknown models
    // form their own stream so they cannot bridge two unrelated cameras.
    const cameraA = a.item.camera?.trim() ?? "";
    const cameraB = b.item.camera?.trim() ?? "";
    if (cameraA !== cameraB) return cameraA < cameraB ? -1 : 1;
    if (a.ts !== b.ts) return a.ts - b.ts;
    return NAME_SORT.compare(a.item.base_name, b.item.base_name);
  });

  const groups: BurstGroup[] = [];
  let current: { items: MediaItem[]; lastTs: number } | null = null;

  const flush = () => {
    if (current && current.items.length >= 2) {
      groups.push({
        id: `burst:${current.items[0].id}`,
        items: current.items,
      });
    }
    current = null;
  };

  for (const entry of datedImages) {
    if (!current) {
      current = { items: [entry.item], lastTs: entry.ts };
      continue;
    }
    const prev = current.items[current.items.length - 1];
    const sameFolder = prev.dir_path === entry.item.dir_path;
    const sameCam = (prev.camera?.trim() ?? "") === (entry.item.camera?.trim() ?? "");
    const withinWindow = entry.ts - current.lastTs <= maxGapMs;

    if (sameFolder && sameCam && withinWindow && current.items.length < 24) {
      current.items.push(entry.item);
      current.lastTs = entry.ts;
    } else {
      flush();
      current = { items: [entry.item], lastTs: entry.ts };
    }
  }
  flush();

  const byBurstId = new Map<string, BurstGroup>();
  const byItemId = new Map<string, { group: BurstGroup; index: number }>();
  for (const g of groups) {
    byBurstId.set(g.id, g);
    g.items.forEach((it, idx) => {
      byItemId.set(it.id, { group: g, index: idx });
    });
  }

  return { groups, byBurstId, byItemId };
}

export function getBestSharpnessIdInGroup(
  members: MediaItem[],
  sharpnessMap: Record<string, SharpnessScore>
): string | null {
  let bestId: string | null = null;
  let bestScore = -1;
  for (const m of members) {
    const s = sharpnessMap[m.id]?.score;
    if (s === undefined || !Number.isFinite(s)) return null;
    if (s > bestScore) {
      bestScore = s;
      bestId = m.id;
    }
  }
  return bestScore > 0 ? bestId : null;
}

export function visibleBursts(groups: BurstGroup[], filtered: MediaItem[]): MediaItem[][] {
  const ids = new Set(filtered.map(item => item.id));
  return groups.map(g => g.items.filter(item => ids.has(item.id))).filter(g => g.length > 1);
}

export function gridSelectionIds(entries: GridDisplayEntry[], exclude?: ReadonlySet<string>) {
  return entries.flatMap(e => e.burstCollapsed ? e.burstMembers.map(m => m.id) : [e.item.id])
    .filter(id => !exclude?.has(id));
}

export async function scoreBursts(
  groups: MediaItem[][],
  existing: Record<string, SharpnessScore>,
  request: (batch: MediaItem[]) => Promise<SharpnessScore[]>,
  isCurrent: () => boolean,
  onBatch: (scores: SharpnessScore[], done: number, total: number) => void
) {
  const pending = groups.flat().filter(i => !existing[i.id]);
  let scored = 0;
  for (let at = 0; at < pending.length; at += 16) {
    if (!isCurrent()) return null;
    const batch = pending.slice(at, at + 16);
    const scores = await request(batch);
    if (!isCurrent()) return null;
    scored += scores.length;
    onBatch(scores, at + batch.length, pending.length);
  }
  return { scored, total: pending.length };
}

export function pickBurstCover(
  members: MediaItem[],
  bestSharpId: string | null
): MediaItem {
  const kept = members.find((m) => m.status === "keep");
  if (kept) return kept;
  const highestRated = [...members].sort(
    (a, b) => (b.rating ?? 0) - (a.rating ?? 0)
  );
  if ((highestRated[0]?.rating ?? 0) > 0) return highestRated[0];
  if (bestSharpId) {
    const sharp = members.find((m) => m.id === bestSharpId);
    if (sharp) return sharp;
  }
  return members[0];
}

export function buildGridDisplayEntries(
  filteredItems: MediaItem[],
  burstStackingOn: boolean,
  expandedBursts: Record<string, boolean>,
  byItemId: Map<string, { group: BurstGroup; index: number }>,
  sharpnessMap: Record<string, SharpnessScore>,
  onlyShowBursts = false,
): GridDisplayEntry[] {
  if (!burstStackingOn || byItemId.size === 0) {
    if (burstStackingOn && onlyShowBursts) {
      return [];
    }
    const filteredSet = new Set(filteredItems.map((i) => i.id));
    return filteredItems.map((item) => {
      const hit = byItemId.get(item.id);
      const visibleMembers = hit
        ? hit.group.items.filter((m) => filteredSet.has(m.id))
        : [];
      if (!hit || visibleMembers.length < 2) {
        return {
          item,
          burstId: null,
          burstTotal: 1,
          burstIndex: 0,
          burstCollapsed: false,
          burstMembers: [item],
          bestSharpnessId: null,
        };
      }
      const bestId = getBestSharpnessIdInGroup(visibleMembers, sharpnessMap);
      const mIdx = visibleMembers.findIndex((m) => m.id === item.id);
      return {
        item,
        burstId: hit.group.id,
        burstTotal: visibleMembers.length,
        burstIndex: mIdx >= 0 ? mIdx : 0,
        burstCollapsed: false,
        burstMembers: visibleMembers,
        bestSharpnessId: bestId,
      };
    });
  }

  const emittedCollapsed = new Set<string>();
  const filteredSet = new Set(filteredItems.map((i) => i.id));
  const out: GridDisplayEntry[] = [];

  for (const item of filteredItems) {
    const hit = byItemId.get(item.id);
    if (!hit) {
      if (onlyShowBursts) continue;
      out.push({
        item,
        burstId: null,
        burstTotal: 1,
        burstIndex: 0,
        burstCollapsed: false,
        burstMembers: [item],
        bestSharpnessId: null,
      });
      continue;
    }
    const visibleMembers = hit.group.items.filter((m) => filteredSet.has(m.id));
    if (visibleMembers.length < 2) {
      if (onlyShowBursts) continue;
      out.push({
        item,
        burstId: null,
        burstTotal: 1,
        burstIndex: 0,
        burstCollapsed: false,
        burstMembers: [item],
        bestSharpnessId: null,
      });
      continue;
    }

    const bestId = getBestSharpnessIdInGroup(visibleMembers, sharpnessMap);
    const isExpanded = Boolean(expandedBursts[hit.group.id]);
    if (!isExpanded) {
      if (emittedCollapsed.has(hit.group.id)) continue;
      emittedCollapsed.add(hit.group.id);
      const cover = pickBurstCover(visibleMembers, bestId);
      out.push({
        item: cover,
        burstId: hit.group.id,
        burstTotal: visibleMembers.length,
        burstIndex: 0,
        burstCollapsed: true,
        burstMembers: visibleMembers,
        bestSharpnessId: bestId,
      });
    } else {
      const mIdx = visibleMembers.findIndex((m) => m.id === item.id);
      out.push({
        item,
        burstId: hit.group.id,
        burstTotal: visibleMembers.length,
        burstIndex: mIdx >= 0 ? mIdx : 0,
        burstCollapsed: false,
        burstMembers: visibleMembers,
        bestSharpnessId: bestId,
      });
    }
  }
  return out;
}
