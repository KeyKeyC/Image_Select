import type { MediaItem, SharpnessScore } from "../types";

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

/** Parses EXIF DateTimeOriginal ("YYYY-MM-DD HH:MM:SS" or "YYYY:MM:DD HH:MM:SS"). */
export function parseExifTimestampMs(dateTaken?: string | null): number | null {
  if (!dateTaken) return null;
  const trimmed = dateTaken.trim();
  const match = /^(\d{4})[-:](\d{2})[-:](\d{2})[ T](\d{2}):(\d{2}):(\d{2})/.exec(
    trimmed
  );
  if (!match) return null;
  const [, y, mo, d, h, mi, s] = match;
  const ms = Date.UTC(
    Number(y),
    Number(mo) - 1,
    Number(d),
    Number(h),
    Number(mi),
    Number(s)
  );
  return Number.isFinite(ms) ? ms : null;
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
      return a.item.dir_path.localeCompare(b.item.dir_path);
    }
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
    const sameCam =
      !prev.camera ||
      !entry.item.camera ||
      prev.camera.trim() === entry.item.camera.trim();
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
    if (s !== undefined && s > bestScore) {
      bestScore = s;
      bestId = m.id;
    }
  }
  return bestScore > 0 ? bestId : null;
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
    return filteredItems.map((item) => {
      const hit = byItemId.get(item.id);
      const bestId = hit
        ? getBestSharpnessIdInGroup(hit.group.items, sharpnessMap)
        : null;
      return {
        item,
        burstId: hit ? hit.group.id : null,
        burstTotal: hit ? hit.group.items.length : 1,
        burstIndex: hit ? hit.index : 0,
        burstCollapsed: false,
        burstMembers: hit ? hit.group.items : [item],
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
