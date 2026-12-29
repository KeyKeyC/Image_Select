import test from "node:test";
import assert from "node:assert/strict";
import {
  ExtractTaskController,
  LibraryInitGate,
  applyBatchCullUpdates,
  canStartWorkspaceAction,
  filterItemsWithFtsResult,
  hasExtractableOutput,
  isWorkspaceActionValid,
  matchItemInMemory,
  samePathScope,
  shouldCommitRecursive,
  shouldReleaseLoadBusy,
} from "../src/utils/appLogic.ts";
import { isValidAiItemResult, resolveBatch } from "../src/utils/reviewSession.ts";

const makeItem = (overrides = {}) => ({
  id: "A",
  root_dir: "/shoot",
  dir_path: "/shoot",
  base_name: "DSC0001.JPG",
  media_type: "image",
  jpg_path: "/shoot/DSC0001.JPG",
  raw_path: null,
  video_path: null,
  status: "pending",
  rating: 0,
  color_label: "",
  tags: [],
  description: "",
  camera: "Sony A7M4",
  lens: "35mm",
  date_taken: "2026:12:21 10:00:00",
  file_size: 1000,
  modified_ms: 100,
  ...overrides,
});

test("B4: LibraryInitGate blocks persistence until ready and ignores stale out-of-order responses", () => {
  const gate = new LibraryInitGate();
  assert.equal(gate.canPersist(), false);

  const first = gate.beginLoad();
  assert.equal(gate.status, "loading");
  assert.equal(gate.canPersist(), false);

  const second = gate.beginLoad();
  assert.equal(gate.rejectLoad(first, "stale error"), false);
  assert.equal(gate.status, "loading");
  assert.equal(gate.canPersist(), false);

  assert.equal(gate.rejectLoad(second, "corrupt backup created"), true);
  assert.equal(gate.status, "error");
  assert.match(gate.error, /corrupt backup/);
  assert.equal(gate.canPersist(), false);

  const retry = gate.beginLoad();
  assert.equal(gate.resolveLoad(second), false);
  assert.equal(gate.resolveLoad(retry), true);
  assert.equal(gate.status, "ready");
  assert.equal(gate.canPersist(), true);
});

test("B9: ExtractTaskController keeps cancel scoped to the exact task id", () => {
  const ctrl = new ExtractTaskController();
  const t1 = ctrl.begin();
  assert.equal(ctrl.isCancelled(t1), false);
  assert.equal(ctrl.cancel(), t1);
  assert.equal(ctrl.isCancelled(t1), true);
  ctrl.finish(t1);

  const t2 = ctrl.begin();
  assert.notEqual(t1, t2);
  assert.equal(ctrl.isCancelled(t2), false);
  ctrl.finish(t2);
});

test("B11: invalid AI replies are rejected and never auto-applied", () => {
  const item = makeItem({ rating: 5, status: "keep" });
  const invalidRows = [
    { id: "A", rating: 3, recommended_status: "keep", error: "model error" },
    { id: "A", rating: 0, recommended_status: "keep" },
    { id: "A", rating: 6, recommended_status: "keep" },
    { id: "A", rating: 3.5, recommended_status: "keep" },
    { id: "A", rating: "4", recommended_status: "keep" },
    { id: "A", rating: 4, recommended_status: "maybe" },
    { id: "A", rating: 4 },
    { id: "A" },
  ];
  for (const row of invalidRows) {
    assert.equal(isValidAiItemResult(row), false, JSON.stringify(row));
    const outcome = resolveBatch(
      { session: 1, cancelled: false },
      1,
      "auto_apply",
      { cancelled: false, results: [row], succeeded: 1, failed: 0 },
      [item],
      [item]
    );
    assert.deepEqual(outcome.apply, []);
  }
  const good = { id: "A", rating: 4, recommended_status: "keep", tags: ["人像"] };
  assert.equal(isValidAiItemResult(good), true);
});

test("B12: applyBatchCullUpdates merges duplicate IDs in order with one undo entry and count", () => {
  const items = [
    makeItem({ id: "A", status: "pending", rating: 1, tags: ["旧标签"], description: "原说明" }),
    makeItem({ id: "B", status: "pending", rating: 0, tags: [] }),
  ];
  const res = applyBatchCullUpdates(items, [
    { id: "A", rating: 5, tags: ["#海边", "日落"] },
    { id: "A", add_tags: ["逆光", "海边"], remove_tags: ["日落"], description: "" },
    { id: "MISSING", rating: 3 },
    { id: "MISSING", status: "keep" },
  ]);
  assert.deepEqual(res.changedIds, ["A"]);
  assert.deepEqual(res.unknownIds, ["MISSING"]);
  assert.equal(res.entries.length, 1);

  const aFinal = res.nextItems.find((i) => i.id === "A");
  assert.equal(aFinal.rating, 5);
  assert.deepEqual(aFinal.tags, ["海边", "逆光"]);
  assert.equal(aFinal.description, "");

  const entry = res.entries[0];
  assert.equal(entry.prevRating, 1);
  assert.equal(entry.nextRating, 5);
  assert.deepEqual(entry.prevTags, ["旧标签"]);
  assert.deepEqual(entry.nextTags, ["海边", "逆光"]);
  assert.equal(entry.prevDescription, "原说明");
  assert.equal(entry.nextDescription, "");
});

test("B8: workspace modal guard blocks during scan, invalidates across switch, and defers recursive commit", () => {
  // Initial idle state on A (epoch 1, loadSession 1)
  const snapA = { workspaceEpoch: 1, loadSession: 1, loading: false, activeLoadSession: null };
  assert.equal(canStartWorkspaceAction(snapA), true);
  assert.equal(isWorkspaceActionValid(snapA, 1, 1), true);

  // While scanning B (loading=true, activeLoadSession=2), new modals & actions are blocked.
  const snapScanningB = { workspaceEpoch: 1, loadSession: 2, loading: true, activeLoadSession: 2 };
  assert.equal(canStartWorkspaceAction(snapScanningB), false);
  assert.equal(isWorkspaceActionValid(snapScanningB, 1, 1), false);

  // If flush resolves right after switching to B starts, trash/extract from A must abort.
  const snapAfterSwitchB = { workspaceEpoch: 2, loadSession: 2, loading: false, activeLoadSession: null };
  assert.equal(isWorkspaceActionValid(snapAfterSwitchB, 1, 1), false);
  // In-flight move from A must NOT trigger loadDirectories back to A when B is active.
  assert.equal(isWorkspaceActionValid(snapAfterSwitchB, 1, 1), false);

  // Only ok/empty commits recursive; error/cancelled/missing must leave A's recursive untouched.
  assert.equal(shouldCommitRecursive("ok"), true);
  assert.equal(shouldCommitRecursive("empty"), true);
  assert.equal(shouldCommitRecursive("error"), false);
  assert.equal(shouldCommitRecursive("cancelled"), false);
  assert.equal(shouldCommitRecursive("missing"), false);

  // Delayed B superseded by failing C (first flushPendingSaves throws):
  // B's finally is stale and must NOT release busy; C's outer finally MUST release busy.
  let currentLoadSession = 2; // B started
  let loading = true;
  let activeLoadSession = 2;
  // C supersedes B and fails before inner try/finally.
  currentLoadSession = 3;
  activeLoadSession = 3;
  // C's outer finally runs:
  if (shouldReleaseLoadBusy(3, currentLoadSession)) {
    loading = false;
    activeLoadSession = null;
  }
  assert.equal(loading, false);
  assert.equal(activeLoadSession, null);
  // Stale B's finally runs later: must not touch state belonging to a newer session (4).
  currentLoadSession = 4;
  loading = true;
  activeLoadSession = 4;
  if (shouldReleaseLoadBusy(2, currentLoadSession)) {
    loading = false;
    activeLoadSession = null;
  }
  assert.equal(loading, true);
  assert.equal(activeLoadSession, 4);
});

test("B13: matchItemInMemory supports multi-term cross-field matching and matches FTS before/after identically", () => {
  const itemA = makeItem({
    id: "A",
    base_name: "IMG_1024.JPG",
    tags: ["海边", "人像"],
    description: "黄金时刻",
    camera: "Sony A7M4",
  });
  const itemB = makeItem({
    id: "B",
    base_name: "IMG_2048.JPG",
    tags: ["去海边"],
    description: "日落",
    camera: "Canon R5",
  });
  assert.equal(matchItemInMemory(itemA, "IMG_1024 海边"), true);
  assert.equal(matchItemInMemory(itemA, "Sony 黄金时刻"), true);
  assert.equal(matchItemInMemory({ ...itemA, tags: ["人像"] }, "海边"), false);

  // Before FTS resolves (ftsIds=null) vs after FTS returns unified results for "Sony 黄金时刻" & "海边"
  const list = [itemA, itemB];
  const beforeSony = filterItemsWithFtsResult(list, "Sony 黄金时刻", null, false, 0, false).map((i) => i.id);
  const afterSony = filterItemsWithFtsResult(list, "Sony 黄金时刻", new Set(["A"]), false, 0, false).map((i) => i.id);
  assert.deepEqual(beforeSony, ["A"]);
  assert.deepEqual(afterSony, beforeSony);

  const beforeSea = filterItemsWithFtsResult(list, "海边", null, false, 0, false).map((i) => i.id);
  const afterSea = filterItemsWithFtsResult(list, "海边", new Set(["A", "B"]), false, 0, false).map((i) => i.id);
  assert.deepEqual(beforeSea, ["A", "B"]);
  assert.deepEqual(afterSea, beforeSea);

  // While dirty/saving, stale ftsIds are ignored so removed tags disappear immediately.
  const removed = [{ ...itemA, tags: ["人像"] }, itemB];
  const afterRemove = filterItemsWithFtsResult(removed, "海边", new Set(["A", "B"]), true, 1, false).map((i) => i.id);
  assert.deepEqual(afterRemove, ["B"]);

  // Async EXIF patch arrives while ftsIds is stale: new Sony camera must appear immediately.
  const itemCBeforeExif = makeItem({ id: "C", base_name: "IMG_3000.JPG", tags: [], description: "", camera: null });
  const itemCAfterExif = { ...itemCBeforeExif, camera: "Sony A7RV" };
  const afterExifPatch = filterItemsWithFtsResult([itemA, itemB, itemCAfterExif], "Sony", new Set(["A"]), false, 0, false).map((i) => i.id);
  assert.deepEqual(afterExifPatch, ["A", "C"]);
});

test("B14: samePathScope preserves extractDir on refresh and hides open button on failed/cancelled empty output", () => {
  const norm = (p) => p.replaceAll("\\", "/").toLowerCase().replace(/\/+$/, "");
  assert.equal(
    samePathScope(["C:\\Shoot"], null, ["c:/shoot/"], null, norm),
    true
  );
  assert.equal(
    samePathScope(["C:\\Shoot"], null, ["C:\\Other"], null, norm),
    false
  );
  assert.equal(
    samePathScope(["C:\\Shoot"], "p1", ["C:\\Shoot"], "p2", norm),
    false
  );
  assert.equal(
    hasExtractableOutput({ extracted_images: 0, extracted_raws: 0, extracted_videos: 0, cancelled: false, errors: ["boom"] }),
    false
  );
  assert.equal(
    hasExtractableOutput({ extracted_images: 0, extracted_raws: 0, extracted_videos: 0, cancelled: true, errors: [] }),
    false
  );
  assert.equal(
    hasExtractableOutput({ extracted_images: 1, extracted_raws: 0, extracted_videos: 0, cancelled: true, errors: [] }),
    true
  );
});
