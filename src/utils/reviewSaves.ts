import type { IngestResult } from "../types";

export function canOpenAfterIngest(result: IngestResult) {
  return !result.cancelled && !result.errors.length && !!result.primary_dest_dir &&
    result.copied_files + result.skipped_files > 0;
}

// A queue entry owns its original folder and data, even after the view changes.
export class ReviewSaves<T extends { root_dir: string; id: string }> {
  private pending = new Map<string, { change: T; syncXmp: boolean }>();
  private active: Promise<void> | null = null;

  get size() { return this.pending.size; }

  discard(ids: Set<string>) {
    for (const [key, { change }] of this.pending) {
      if (ids.has(change.id)) this.pending.delete(key);
    }
  }

  enqueue(changes: T[], syncXmp: boolean) {
    for (const change of changes) {
      this.pending.set(JSON.stringify([change.root_dir, change.id]), { change, syncXmp });
    }
  }

  async flush(write: (changes: T[], syncXmp: boolean) => Promise<void>, dbOnly = false) {
    // A manual database-only retry applies only to the edits visible at that instant.
    const skipSidecars = dbOnly ? new Set(this.pending.values()) : undefined;
    while (this.pending.size || this.active) {
      if (this.active) {
        await this.active;
        continue;
      }
      const entries = [...this.pending];
      const shouldSync = (entry: typeof entries[number][1]) =>
        entry.syncXmp && !skipSidecars?.has(entry);
      const syncXmp = shouldSync(entries[0][1]);
      const batch = entries.filter(([, entry]) => shouldSync(entry) === syncXmp);
      const task = write(batch.map(([, entry]) => entry.change), syncXmp);
      this.active = task;
      try {
        await task;
        for (const [key, entry] of batch) {
          // A newer edit may have arrived while the database was busy.
          if (this.pending.get(key) === entry) this.pending.delete(key);
        }
      } finally {
        this.active = null;
      }
    }
  }
}

// Library updates replace the whole document. Only one snapshot may be in flight.
export class LibrarySaves<T extends object> {
  private pending: T | null = null;
  private active: Promise<void> | null = null;

  enqueue(store: T) {
    this.pending = store;
  }

  async flush(write: (snapshot: T) => Promise<void>) {
    while (this.pending || this.active) {
      if (this.active) {
        await this.active;
        continue;
      }
      const snapshot = this.pending!;
      this.active = write(snapshot);
      try {
        await this.active;
        if (this.pending === snapshot) this.pending = null;
      } finally {
        this.active = null;
      }
    }
  }
}
