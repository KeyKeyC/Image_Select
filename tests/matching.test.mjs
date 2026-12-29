import test from "node:test";
import assert from "node:assert/strict";
import {
  buildGridDisplayEntries, detectBurstGroups, getBestSharpnessIdInGroup,
  gridSelectionIds, parseExifTimestampMs, scoreBursts, visibleBursts,
} from "../src/utils/burst.ts";
import { colorShortcut } from "../src/utils/labels.ts";
import { comparisonFrame, currentMatches, matchGroups, matchScope } from "../src/utils/matches.ts";

test("a fixed reference stays on the left while only the visible candidate is selected", () => {
  const ids = ["reference", "first", "second", "third"];
  assert.deepEqual(comparisonFrame({ ids, cursor: 2 }), {
    panels: ["reference", "second"], selected: ["second"],
  });
  assert.deepEqual(comparisonFrame({ ids, cursor: null }), { panels: ids, selected: ids });
});

const item = (id, more = {}) => ({
  id, base_name: id, dir_path: "/photos", media_type: "image", camera: "A",
  date_taken: "2026:12:25 04:05:01", jpg_path: "/photos/" + id + ".jpg",
  file_size: 720, modified_ms: 45, source_key: "scan/" + id, color_label: "", ...more,
});

test("burst timing rejects malformed dates and preserves fractions near the two-second boundary", () => {
  assert.equal(parseExifTimestampMs("2024:02:29 12:03:01.40"), Date.UTC(2024,1,29,12,3,1,400));
  assert.equal(parseExifTimestampMs("2024-02-29T20:03:01.4+08:00"), parseExifTimestampMs("2024-02-29T12:03:01.40Z"));
  for (const bad of ["2024:02-29 12:00:00", "2025-02-29T00:00:00", "2024-10-15T00:00:00+02:69",
    "2024-12-30T18:02:00junk", "2024-12-30T18:02:004"]) {
    assert.equal(parseExifTimestampMs(bad), null);
  }
  const rows = ["01.050","03.050","05.051"].map(t => item(t,{date_taken:"2026:01:05 12:00:" + t}));
  assert.deepEqual(detectBurstGroups(rows).groups.map(g=>g.items.map(i=>i.id)), [["01.050","03.050"]]);
});

test("interleaved camera models produce independent bursts and unknown models cannot join them", () => {
  const rows = [
    item("01"), item("02", { camera: "B" }), item("03", { camera: null }),
    item("04", { camera: "A ", date_taken: "2026:12:25 04:05:03" }),
    item("05", { camera: "B" }), item("06", { dir_path: "/elsewhere" }),
    item("07", { media_type: "video" }), item("08", { date_taken: "2026:12:25 04:05:06" }),
  ];
  const { groups } = detectBurstGroups(rows);
  assert.deepEqual(groups.map(g => g.items.map(i => i.id)), [["01", "04"], ["02", "05"]]);
  const filtered = visibleBursts(groups, rows.filter(i => i.id !== "05"));
  assert.deepEqual(filtered.map(g => g.map(i => i.id)), [["01", "04"]]);
});

test("inverting a folded grid selects exactly the remaining IDs, including partial stacks", () => {
  const rows = [item("1"), item("2"), item("3", { date_taken: null })];
  const groups = detectBurstGroups(rows);
  for (const expanded of [true, false]) {
    const entries = buildGridDisplayEntries(rows, true, { [groups.groups[0].id]: expanded }, groups.byItemId, {});
    assert.deepEqual(gridSelectionIds(entries), ["1", "2", "3"]);
    assert.deepEqual(gridSelectionIds(entries, new Set(["1"])), ["2", "3"]);
    assert.deepEqual(gridSelectionIds(entries, new Set(["2", "3"])), ["1"]);
    assert.deepEqual(gridSelectionIds(entries, new Set(["1", "2", "3"])), []);
  }
  const only = buildGridDisplayEntries(rows, true, {}, groups.byItemId, {}, true);
  assert.deepEqual(gridSelectionIds(only, new Set(["2"])), ["1"]);
});

test("more than 80 burst candidates are scored once in small batches, with failures left for retry", async () => {
  const items = Array.from({ length: 110 }, (_, i) => item(String(i)));
  const { groups } = detectBurstGroups(items);
  const visible = visibleBursts(groups, items.slice(0, 100));
  const seen = [];
  const scores = { 0: { score: 80 } };
  const complete = await scoreBursts(visible, scores, async batch => {
    assert.ok(batch.length <= 16);
    seen.push(...batch.map(i => i.id));
    return batch.filter(i => i.id !== "1").map(i => ({ id: i.id, score: Number(i.id) }));
  }, () => true, batch => batch.forEach(score => scores[score.id] = score));
  assert.deepEqual(complete, { scored: 98, total: 99 });
  assert.deepEqual(seen, items.slice(1, 100).map(i => i.id));
  assert.equal(getBestSharpnessIdInGroup(visible[0], scores), null);
  assert.equal(getBestSharpnessIdInGroup(visible[1], scores), "47");
  const retry = await scoreBursts(visible, scores, async batch => batch.map(i => ({ id: i.id, score: 100 })),
    () => true, batch => batch.forEach(score => scores[score.id] = score));
  assert.deepEqual(retry, { scored: 1, total: 1 });
  assert.equal(getBestSharpnessIdInGroup(visible[0], scores), "1");
});

test("cancellation or a workspace switch during scoring discards late replies", async () => {
  let current = true;
  const r = await scoreBursts([[item("1"), item("2")]], {}, async () => {
    current = false;
    return [{ id: "1", score: 11 }];
  }, () => current, () => assert.fail("stale batch"));
  assert.equal(r, null);
});

test("color keys toggle a uniform selection and set mixed labels consistently", () => {
  for (const [i, color] of ["red", "yellow", "green", "blue", "purple"].entries()) {
    const key = "F" + (i + 1);
    const marked = item("a", { color_label: color });
    assert.equal(colorShortcut(key, [marked, item("b")]), color);
    assert.equal(colorShortcut(key, [marked]), "");
    assert.equal(colorShortcut(key, []), null);
  }
  for (const key of ["f", "5", "F0", "F6", "F11"]) assert.equal(colorShortcut(key, [item("a")]), null);
});

test("scopes preserve complete pairs, exclude video for similarity, and use a visible reference", () => {
  const items = [item("v", { media_type: "video" }), item("a"), item("b", { raw_path: "/b.raw" }), item("c")];
  const ctx = { session: 1, items, selected: ["v", "b", "c"], activeId: "c" };
  assert.deepEqual(matchScope(ctx, true, false).candidates, [items[0], items[2], items[3]]);
  const selectedPhotos = matchScope(ctx, true, true);
  assert.equal(selectedPhotos.reference.id, "c");
  assert.deepEqual(selectedPhotos.candidates, items.slice(2));
  assert.equal(matchScope({ ...ctx, activeId: "v" }, true, true).reference.id, "b");
  assert.deepEqual(matchScope(ctx, false, false).candidates, items);
});

test("slider filtering is inclusive, does not mutate stored results, and hides lone references", () => {
  const report = { groups: [[{id:"ref",score:100}, {id:"a",score:96}, {id:"b",score:90}]] };
  assert.equal(matchGroups(report, true, 91)[0].length, 2);
  assert.equal(matchGroups(report, true, 90)[0].length, 3);
  assert.deepEqual(matchGroups(report, true, 100), []);
  assert.deepEqual(matchGroups(report, false, 100), report.groups);
  assert.deepEqual(matchGroups(null, true, 85), []);
});

test("old results cannot target a missing, replaced, filtered or reloaded item", () => {
  const items = [item("a"), item("b")];
  const context = { session: 11, items };
  const ids = ["a", "b"];
  assert.ok(currentMatches(context, 11, items, ids));
  assert.ok(!currentMatches(context, 12, items, ids));
  assert.ok(!currentMatches(context, 11, [items[1]], ids));
  for (const change of [{source_key:"new"}, {pair_key:"raw2"}, {file_size:1}, {modified_ms:46}, {raw_path:"new.raw"}, {jpg_path:"elsewhere.jpg"}]) {
    assert.ok(!currentMatches(context, 11, [items[0], item("b", change)], ids));
  }
  assert.ok(currentMatches(context, 11, [item("a", { status:"keep" }), items[1]], ids));
});
