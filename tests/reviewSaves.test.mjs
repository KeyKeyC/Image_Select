import test from "node:test";
import assert from "node:assert/strict";
import { LibrarySaves, ReviewSaves, canOpenAfterIngest } from "../src/utils/reviewSaves.ts";

const first = { id: "1", root_dir: "card", rating: 1 };

test("failed saves survive retries and folder switches", async () => {
  const queue = new ReviewSaves();
  queue.enqueue([first], true);
  await assert.rejects(queue.flush(async () => { throw Error("busy"); }));
  assert.equal(queue.size, 1);
  const second = { ...first, root_dir: "other", rating: 5 };
  queue.enqueue([second], false);
  const writes = [];
  await queue.flush(async (rows, sync) => writes.push([rows, sync]));
  assert.deepEqual(writes, [[[first], true], [[second], false]]);
  assert.equal(queue.size, 0);
});

test("simultaneous flushes preserve newer edits while a write is pending", async () => {
  const queue = new ReviewSaves();
  queue.enqueue([first], false);
  const writes = [];
  let release;
  const wait = new Promise(resolve => { release = resolve; });
  const save = async rows => { writes.push(rows[0].rating); await wait; };
  const initial = queue.flush(save);
  queue.enqueue([{ ...first, rating: 4 }], false);
  const pending = queue.flush(save);
  release();
  await Promise.all([initial, pending]);
  assert.deepEqual(writes, [1, 4]);
  assert.equal(queue.size, 0);
});

test("XMP failure can be retried as a database-only save", async () => {
  const queue = new ReviewSaves();
  queue.enqueue([first], true);
  const save = async (_, sync) => { if (sync) throw Error("invalid XMP"); };
  await assert.rejects(queue.flush(save));
  await queue.flush(save, true);
  assert.equal(queue.size, 0);
});

test("partial, cancelled and empty ingests leave results visible", () => {
  const result = { cancelled: false, errors: [], primary_dest_dir: "dest", copied_files: 1, skipped_files: 0 };
  assert.equal(canOpenAfterIngest(result), true);
  assert.equal(canOpenAfterIngest({ ...result, errors: ["backup failed"] }), false);
  assert.equal(canOpenAfterIngest({ ...result, cancelled: true }), false);
  assert.equal(canOpenAfterIngest({ ...result, copied_files: 0 }), false);
});

test("a slow library write cannot replace a newer version", async () => {
  const queue = new LibrarySaves();
  let release;
  const wait = new Promise(resolve => { release = resolve; });
  const writes = [];
  const save = async store => {
    if (store.version === 1) await wait;
    writes.push(store.version);
  };
  queue.enqueue({ version: 1 });
  const first = queue.flush(save);
  queue.enqueue({ version: 2 });
  const second = queue.flush(save);
  release();
  await Promise.all([first, second]);
  assert.deepEqual(writes, [1, 2]);
  queue.enqueue({ version: 3 });
  await assert.rejects(queue.flush(async () => { throw Error("busy"); }));
  await queue.flush(save);
  assert.deepEqual(writes, [1, 2, 3]);
});
