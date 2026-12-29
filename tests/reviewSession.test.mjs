import test from "node:test";
import assert from "node:assert/strict";
import { RawPreviews, resolveBatch } from "../src/utils/reviewSession.ts";

const photo = {
  id: "A", raw_path: "A.arw", status: "pending", rating: 0,
  description: "", tags: [], file_size: 1200, modified_ms: 100,
};
const aiRow = { id: "A", rating: 5, recommended_status: "keep", tags: ["人像"] };
const batch = { cancelled: false, results: [aiRow], succeeded: 1, failed: 0 };
const active = { session: 4, cancelled: false };

test("cancel before or after the last AI reply retains suggestions only", () => {
  for (const [task, response] of [
    [active, { ...batch, cancelled: true }],
    [{ ...active, cancelled: true }, batch],
  ]) {
    const outcome = resolveBatch(task, 4, "auto_apply", response, [photo], [photo]);
    assert.equal(outcome.cancelled, true);
    assert.deepEqual(outcome.apply, []);
    assert.deepEqual(outcome.suggestions, [aiRow]);
  }
});

test("AI never updates a different scan or an item replaced on disk", () => {
  assert.equal(resolveBatch(active, 5, "auto_apply", batch, [photo], [photo]), null);
  for (const now of [
    [], [{ ...photo, modified_ms: 101 }], [{ ...photo, raw_path: "new.arw" }],
    [{ ...photo, source_key: "replacement-with-same-mtime" }],
    [{ ...photo, pair_key: "replaced-paired-raw" }],
  ]) {
    const outcome = resolveBatch(active, 4, "auto_apply", batch, [photo], now);
    assert.deepEqual(outcome.apply, []);
    assert.deepEqual(outcome.suggestions, []);
  }
});

test("auto-apply respects manual changes and only applies successful results", () => {
  const run = (now, mode = "auto_apply") => resolveBatch(active, 4, mode, batch, [photo], [now]);
  assert.deepEqual(run(photo).apply, [aiRow]);
  assert.deepEqual(run(photo, "suggest_only").apply, []);
  for (const edit of [{ rating: 1 }, { tags: ["自选"] }, { status: "reject" }, { description: "客户选择" }]) {
    const outcome = run({ ...photo, ...edit });
    assert.deepEqual(outcome.apply, []);
    assert.deepEqual(outcome.suggestions, [aiRow]);
  }
  const failed = { ...batch, results: [{ id: "A", error: "offline" }] };
  assert.deepEqual(resolveBatch(active, 4, "auto_apply", failed, [photo], [photo]).apply, []);
});

test("reopening the same folder requests a new RAW preview", async () => {
  const cache = new RawPreviews();
  const path = photo.raw_path;
  let calls = 0;
  let notifications = 0;
  const stop = cache.subscribe(() => notifications++);
  const load = async () => "preview-" + ++calls;
  await Promise.all([cache.load(path, load), cache.load(path, load)]);
  assert.equal(cache.snapshot().get(path).path, "preview-1");
  cache.clear();
  assert.equal(cache.has(path), false);
  await cache.load(path, load);
  assert.equal(cache.snapshot().get(path).path, "preview-2");
  stop();
  cache.clear();
  assert.equal(notifications, 3);
});

test("a late preview cannot replace the new image or release its loading slot", async () => {
  const cache = new RawPreviews();
  let finishOld, finishNew;
  const old = cache.load("A", () => new Promise(r => { finishOld = r; }));
  cache.clear();
  const current = cache.load("A", () => new Promise(r => { finishNew = r; }));
  finishOld("old");
  await old;
  assert.equal(cache.snapshot().has("A"), false);
  assert.equal(cache.has("A"), true);
  finishNew("current");
  await current;
  assert.equal(cache.snapshot().get("A").path, "current");
});

test("retrying one failed RAW does not discard the rest of a comparison", async () => {
  const cache = new RawPreviews();
  let finish;
  const second = cache.load("B", () => new Promise(r => { finish = r; }));
  await cache.load("A", async () => { throw Error("failed"); });
  assert.match(cache.snapshot().get("A").error, /failed/);
  await cache.load("A", async () => "a.jpg", true);
  finish("b.jpg");
  await second;
  assert.equal(cache.snapshot().get("A").path, "a.jpg");
  assert.equal(cache.snapshot().get("B").path, "b.jpg");
});
