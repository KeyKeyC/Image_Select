import type { AiApplyMode, AiBatchResult, AiReviewItemResult, MediaItem } from "../types";

export interface AiTask {
  session: number;
  cancelled: boolean;
}

export function isValidAiItemResult(result: AiReviewItemResult): boolean {
  if (!result || result.error) return false;
  if (
    typeof result.rating !== "number" ||
    !Number.isInteger(result.rating) ||
    result.rating < 1 ||
    result.rating > 5
  ) {
    return false;
  }
  return (
    result.recommended_status === "keep" ||
    result.recommended_status === "pending" ||
    result.recommended_status === "reject"
  );
}

// Work may finish after cancel, folder reload, or an edit in the inspector.
export function resolveBatch(
  task: AiTask,
  session: number,
  mode: AiApplyMode,
  response: AiBatchResult,
  submitted: MediaItem[],
  current: MediaItem[]
) {
  if (task.session !== session) return null;
  const cancelled = task.cancelled || response.cancelled;
  const before = new Map(submitted.map(item => [item.id, item]));
  const now = new Map(current.filter(item => before.has(item.id)).map(item => [item.id, item]));
  const suggestions: AiReviewItemResult[] = [];
  const apply: AiReviewItemResult[] = [];
  for (const result of response.results) {
    const original = before.get(result.id);
    const item = now.get(result.id);
    if (!original || !item ||
        original.jpg_path !== item.jpg_path || original.raw_path !== item.raw_path ||
        original.video_path !== item.video_path || original.modified_ms !== item.modified_ms ||
        original.file_size !== item.file_size || original.source_key !== item.source_key ||
        original.pair_key !== item.pair_key) continue;
    suggestions.push(result);
    if (mode === "auto_apply" && !cancelled && isValidAiItemResult(result) &&
        original.status === item.status && original.rating === item.rating &&
        original.description === item.description && original.tags.length === item.tags.length &&
        original.tags.every((tag, index) => tag === item.tags[index])) {
      apply.push(result);
    }
  }
  return { cancelled, suggestions, apply };
}

export interface RawPreview {
  path?: string;
  error?: string;
}

// Per-scan in-memory cache. Pending requests carry a unique identity so a stale
// completion can neither publish an old preview nor delete the new request.
export class RawPreviews {
  private entries = new Map<string, RawPreview>();
  private pending = new Map<string, symbol>();
  private listeners = new Set<() => void>();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  snapshot = (): ReadonlyMap<string, RawPreview> => this.entries;

  private publish(entries: Map<string, RawPreview>) {
    this.entries = entries;
    for (const notify of this.listeners) notify();
  }

  clear() {
    this.pending.clear();
    this.publish(new Map());
  }

  has(path: string) {
    return this.pending.has(path) || this.entries.has(path);
  }

  async load(path: string, request: (path: string) => Promise<string>, retry = false) {
    if (this.pending.has(path) || (!retry && this.entries.has(path))) return;
    if (retry) {
      const next = new Map(this.entries);
      next.delete(path);
      this.publish(next);
    }
    const ticket = Symbol();
    this.pending.set(path, ticket);
    let result: RawPreview;
    try {
      result = { path: await request(path) };
    } catch (err) {
      result = { error: String(err || "RAW 预览提取失败") };
    }
    if (this.pending.get(path) !== ticket) return;
    this.pending.delete(path);
    const next = new Map(this.entries);
    if (next.size >= 256) {
      const oldest = next.keys().next().value;
      if (oldest !== undefined) next.delete(oldest);
    }
    next.set(path, result);
    this.publish(next);
  }
}
