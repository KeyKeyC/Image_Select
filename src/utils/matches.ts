import type { MediaItem } from "../types";

export function mediaTarget({ id, jpg_path, raw_path, video_path, file_size, modified_ms, source_key, pair_key }: MediaItem) {
  return { id, jpg_path, raw_path, video_path, file_size, modified_ms,
    source_key: source_key ?? "", pair_key: pair_key ?? null };
}

export interface MatchContext {
  session: number;
  items: MediaItem[];
  selected: string[];
  activeId: string | null;
}

export interface MatchSession {
  context: MatchContext;
  visible: boolean;
  comparison?: { ids: string[]; cursor: number | null };
}

// A fixed-reference comparison only selects the candidate. Batch commands
// must never apply to the reference or unshown candidates implicitly.
export function comparisonFrame({ ids, cursor }: NonNullable<MatchSession["comparison"]>) {
  if (cursor === null) return { panels: ids, selected: ids };
  return { panels: [ids[0], ids[cursor]], selected: [ids[cursor]] };
}

export interface MatchReport {
  checked: number;
  skipped: number;
  errors: string[];
  groups: { id: string; score?: number }[][];
}

export function matchScope(context: MatchContext, selectedOnly: boolean, similar: boolean) {
  const selection = new Set(context.selected);
  const candidates = context.items.filter(i =>
    (!similar || i.media_type === "image") && (!selectedOnly || selection.has(i.id)));
  const reference = candidates.find(i => i.id === context.activeId) ?? candidates[0];
  return { candidates, reference };
}

export function matchGroups(report: MatchReport | null, similar: boolean, minimum: number) {
  if (!report) return [];
  if (!similar) return report.groups;
  return report.groups.map(group => group.filter(hit => (hit.score ?? 0) >= minimum))
    .filter(group => group.length >= 2);
}

export function currentMatches(
  context: MatchContext, session: number, available: MediaItem[], ids: string[]
) {
  if (session !== context.session || !ids.length) return false;
  const before = new Map(context.items.map(item => [item.id, item]));
  const now = new Map(available.map(item => [item.id, item]));
  return ids.every(id => {
    const a = before.get(id);
    const b = now.get(id);
    return a && b && a.source_key === b.source_key && a.pair_key === b.pair_key && a.file_size === b.file_size &&
      a.modified_ms === b.modified_ms && a.jpg_path === b.jpg_path &&
      a.raw_path === b.raw_path && a.video_path === b.video_path;
  });
}
