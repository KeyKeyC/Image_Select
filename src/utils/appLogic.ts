import type { ColorLabel, MediaItem, MediaStatus } from "../types";

export interface UndoHistoryEntry {
  id: string;
  prevStatus: MediaStatus;
  nextStatus: MediaStatus;
  prevTags: string[];
  nextTags: string[];
  prevRating?: number;
  nextRating?: number;
  prevColor?: ColorLabel;
  nextColor?: ColorLabel;
  prevDescription?: string;
  nextDescription?: string;
}

export type LibraryInitStatus = "loading" | "ready" | "error";

export type ExtractScope = "keep_all" | "filtered_keep" | "filtered_all" | "selected";
export type RawOption = "both" | "jpg_only" | "raw_only";

// A saved list of picks must not silently fall back to the first visible photo
// after a refresh. Count exactly the same units the native exporter receives.
export function planExtraction(
  all: MediaItem[], visible: MediaItem[], selection: string[],
  scope: ExtractScope, option: RawOption
) {
  const byId = new Map(visible.map(i => [i.id, i]));
  const selected = [...new Set(selection)].map(id => byId.get(id)).filter((i): i is MediaItem => Boolean(i));
  const stale = selected.length !== selection.length;
  const filteredKept = visible.filter(i => i.status === "keep");
  const range = scope === "keep_all" ? all.filter(i => i.status === "keep") :
    scope === "filtered_keep" ? filteredKept :
    scope === "selected" ? (stale ? [] : selected) : visible;
  const targets = range.filter(i => i.video_path || (option !== "raw_only" && i.jpg_path) ||
    (option !== "jpg_only" && i.raw_path));
  return {
    targets,
    selected: stale ? 0 : selected.length,
    filteredKept: filteredKept.length,
    skipped: range.length - targets.length,
    rejected: targets.filter(i => i.status === "reject").length,
  };
}

export class LibraryInitGate {
  status: LibraryInitStatus = "loading";
  error: string | null = null;
  private seq = 0;

  beginLoad(): number {
    this.seq += 1;
    this.status = "loading";
    this.error = null;
    return this.seq;
  }

  resolveLoad(seq: number): boolean {
    if (seq !== this.seq) return false;
    this.status = "ready";
    this.error = null;
    return true;
  }

  rejectLoad(seq: number, err: unknown): boolean {
    if (seq !== this.seq) return false;
    this.status = "error";
    this.error = String(err || "加载项目库失败");
    return true;
  }

  canPersist(): boolean {
    return this.status === "ready";
  }
}

export class ExtractTaskController {
  private seq = 0;
  activeTaskId: string | null = null;
  private cancelled = new Set<string>();

  begin(): string {
    this.seq += 1;
    const taskId = `extract-${this.seq}-${Date.now()}`;
    this.activeTaskId = taskId;
    return taskId;
  }

  cancel(): string | null {
    const tid = this.activeTaskId;
    if (tid) {
      this.cancelled.add(tid);
      if (this.cancelled.size > 64) {
        const oldest = this.cancelled.values().next().value;
        if (oldest !== undefined) this.cancelled.delete(oldest);
      }
    }
    return tid;
  }

  isCancelled(taskId: string): boolean {
    return this.cancelled.has(taskId);
  }

  finish(taskId: string): void {
    if (this.activeTaskId === taskId) {
      this.activeTaskId = null;
    }
  }
}

function cleanTag(raw: string): string {
  return raw.trim().replace(/^#+/, "").trim();
}

export interface BatchCullApplyResult {
  nextItems: MediaItem[];
  entries: UndoHistoryEntry[];
  changedIds: string[];
  unknownIds: string[];
}

export function applyBatchCullUpdates(
  curItems: MediaItem[],
  rawUpdates: unknown[]
): BatchCullApplyResult {
  const indexById = new Map<string, number>();
  curItems.forEach((item, idx) => {
    indexById.set(item.id, idx);
  });

  const working = new Map<string, MediaItem>();
  const originals = new Map<string, MediaItem>();
  const changedOrder: string[] = [];
  const changedSet = new Set<string>();
  const unknownOrder: string[] = [];
  const unknownSet = new Set<string>();

  for (const row of rawUpdates) {
    if (!row || typeof row !== "object") continue;
    const upd = row as Record<string, unknown>;
    if (typeof upd.id !== "string") continue;
    const id = upd.id.trim();
    if (!id) continue;

    const itemIdx = indexById.get(id);
    if (itemIdx === undefined) {
      if (!unknownSet.has(id)) {
        unknownSet.add(id);
        unknownOrder.push(id);
      }
      continue;
    }

    let item = working.get(id);
    if (!item) {
      const orig = curItems[itemIdx];
      originals.set(id, orig);
      item = { ...orig, tags: [...orig.tags] };
      working.set(id, item);
    }

    if (
      upd.status === "keep" ||
      upd.status === "reject" ||
      upd.status === "pending"
    ) {
      item.status = upd.status as MediaStatus;
    }
    if (typeof upd.rating === "number" && Number.isInteger(upd.rating)) {
      item.rating = Math.max(0, Math.min(5, upd.rating));
    }
    if (
      upd.color_label === "" ||
      upd.color_label === "red" ||
      upd.color_label === "yellow" ||
      upd.color_label === "green" ||
      upd.color_label === "blue" ||
      upd.color_label === "purple"
    ) {
      item.color_label = upd.color_label as ColorLabel;
    }
    if (typeof upd.description === "string") {
      item.description = upd.description;
    }
    if (Array.isArray(upd.tags)) {
      const nextTags: string[] = [];
      for (const rawT of upd.tags) {
        if (typeof rawT !== "string") continue;
        const clean = cleanTag(rawT);
        if (clean && !nextTags.includes(clean)) nextTags.push(clean);
      }
      item.tags = nextTags;
    }
    if (Array.isArray(upd.add_tags)) {
      for (const rawT of upd.add_tags) {
        if (typeof rawT !== "string") continue;
        const clean = cleanTag(rawT);
        if (clean && !item.tags.includes(clean)) item.tags.push(clean);
      }
    }
    if (Array.isArray(upd.remove_tags)) {
      const remSet = new Set(
        upd.remove_tags
          .filter((t): t is string => typeof t === "string")
          .map(cleanTag)
      );
      item.tags = item.tags.filter((t) => !remSet.has(t));
    }

    if (!changedSet.has(id)) {
      changedSet.add(id);
      changedOrder.push(id);
    }
  }

  if (changedOrder.length === 0) {
    return {
      nextItems: curItems,
      entries: [],
      changedIds: [],
      unknownIds: unknownOrder,
    };
  }

  const nextItems = curItems.map((item) => working.get(item.id) ?? item);
  const entries: UndoHistoryEntry[] = changedOrder.map((id) => {
    const orig = originals.get(id)!;
    const finalItem = working.get(id)!;
    return {
      id,
      prevStatus: orig.status,
      nextStatus: finalItem.status,
      prevTags: orig.tags,
      nextTags: finalItem.tags,
      prevRating: orig.rating ?? 0,
      nextRating: finalItem.rating ?? 0,
      prevColor: orig.color_label ?? "",
      nextColor: finalItem.color_label ?? "",
      prevDescription: orig.description,
      nextDescription: finalItem.description,
    };
  });

  return {
    nextItems,
    entries,
    changedIds: changedOrder,
    unknownIds: unknownOrder,
  };
}

export function matchItemInMemory(item: MediaItem, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const base = item.base_name.toLowerCase();
  const desc = item.description.toLowerCase();
  const tagsLow = item.tags.map((t) => t.toLowerCase());
  const fullHay = `${base} ${tagsLow.join(" ")} ${desc}`;
  if (fullHay.includes(q)) return true;

  const tokens = q.split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return true;
  const cam = (item.camera ?? "").toLowerCase();
  const lens = (item.lens ?? "").toLowerCase();
  const date = (item.date_taken ?? "").toLowerCase();
  return tokens.every(
    (tok) =>
      base.includes(tok) ||
      desc.includes(tok) ||
      tagsLow.some((t) => t.includes(tok)) ||
      cam.includes(tok) ||
      lens.includes(tok) ||
      date.includes(tok)
  );
}

export function samePathScope(
  aPaths: string[],
  aProjId: string | null,
  bPaths: string[],
  bProjId: string | null,
  normalize: (p: string) => string
): boolean {
  if (aProjId !== bProjId) return false;
  if (aPaths.length !== bPaths.length) return false;
  const aSet = new Set(aPaths.map(normalize));
  return bPaths.every((p) => aSet.has(normalize(p)));
}

export function hasExtractableOutput(res: {
  extracted_images: number;
  extracted_raws: number;
  extracted_videos: number;
  cancelled?: boolean;
  errors: string[];
}): boolean {
  const count = res.extracted_images + res.extracted_raws + res.extracted_videos;
  return count > 0 || (!res.cancelled && res.errors.length === 0);
}

export interface WorkspaceSessionSnapshot {
  workspaceEpoch: number;
  loadSession: number;
  loading: boolean;
  activeLoadSession: number | null;
}

export function canStartWorkspaceAction(snap: WorkspaceSessionSnapshot): boolean {
  return !snap.loading && snap.activeLoadSession === null;
}

export function isWorkspaceActionValid(
  snap: WorkspaceSessionSnapshot,
  startEpoch: number,
  startLoadSession: number
): boolean {
  return (
    canStartWorkspaceAction(snap) &&
    snap.workspaceEpoch === startEpoch &&
    snap.loadSession === startLoadSession
  );
}

export function shouldCommitRecursive(loadStatus: string): boolean {
  return loadStatus === "ok" || loadStatus === "empty";
}

export function shouldReleaseLoadBusy(
  sessionId: number,
  currentLoadSession: number
): boolean {
  return sessionId === currentLoadSession;
}

export function filterItemsWithFtsResult(
  items: MediaItem[],
  query: string,
  ftsIds: Set<string> | null,
  ftsDirty: boolean,
  pendingSavesCount: number,
  hasSaveError: boolean
): MediaItem[] {
  const q = query.trim();
  if (!q) return items;
  if (ftsIds && !ftsDirty && pendingSavesCount === 0 && !hasSaveError) {
    // Union in-memory match so newly arrived EXIF patches (camera/lens/date_taken)
    // appear immediately without waiting for or re-running SQLite search per batch.
    return items.filter((item) => ftsIds.has(item.id) || matchItemInMemory(item, q));
  }
  return items.filter((item) => matchItemInMemory(item, q));
}
