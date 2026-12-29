import assert from "node:assert/strict";
import test from "node:test";
import { planExtraction } from "../src/utils/appLogic.ts";
import { MAX_INPUT, fileName, parseProofInput, proofItems, quotedNames, resolveProof } from "../src/utils/proofs.ts";

const photos = [
  { id: "1", source_key: "01", pair_key: "raw", media_type: "image", jpg_path: "D:\\A\\IMG_4.JPG", raw_path: "D:\\A\\IMG_4.ARW", status: "keep" },
  { id: "2", source_key: "02", media_type: "image", jpg_path: "D:\\B\\IMG_4.jpg", status: "reject" },
  { id: "3", source_key: "03", media_type: "image", raw_path: "/P/婚礼, 招待.CR3", status: "pending" },
  { id: "4", source_key: "04", media_type: "image", jpg_path: "/P/新郎 01.名字.png", status: "pending" },
  { id: "5", source_key: "05", media_type: "video", video_path: "/P/intro.mov", status: "keep" },
];
const ids = result => result.matched.map(m => m.item.id);
const match = (text, visible = photos) => resolveProof(parseProofInput(text), photos, visible);

test("selected extraction follows the verified picks only and never substitutes an active item", () => {
  const plan = (selection, option = "both", visible = photos, scope = "selected") =>
    planExtraction(photos, visible, selection, scope, option);
  const selected = ["3","1","4","2","5"];
  assert.deepEqual(plan(selected).targets.map(i => i.id), selected);
  assert.equal(plan(selected).rejected, 1);
  assert.equal(plan(selected, "raw_only").skipped, 2);
  assert.deepEqual(plan(selected, "raw_only").targets.map(i => i.id), ["3","1","5"]);
  assert.deepEqual(plan(["1","3"], "both", [photos[0]]).targets, []);
  assert.deepEqual(plan(["1","1"]).targets, []);
  assert.deepEqual(plan([]).targets, []);
  assert.deepEqual(plan([], "jpg_only", photos, "keep_all").targets.map(i=>i.id), ["1","5"]);
  assert.deepEqual(plan([], "both", photos.slice(0,2), "filtered_keep").targets, [photos[0]]);
  assert.deepEqual(plan([], "both", photos.slice(1,3), "filtered_all").targets, photos.slice(1,3));
});

test("proof scope keeps visual order, drops videos, and counts rejected images", () => {
  assert.deepEqual(proofItems(photos, ["5","2","1"], "selected"), { photos: photos.slice(0, 2), videos: 1, rejected: 1 });
  assert.deepEqual(proofItems(photos, [], "kept"), { photos: [photos[0]], videos: 1, rejected: 0 });
  assert.equal(proofItems(photos, [], "filtered").photos.length, 4);
  assert.equal(proofItems(photos, [], "selected").photos.length, 0);
});

test("quoted CSV, unicode, punctuation, spaces, dots, RAW-only client JPEGs and video filenames", () => {
  assert.equal(fileName(photos[2]), "婚礼, 招待.CR3");
  assert.deepEqual(ids(match('\uFEFF"婚礼, 招待.JPG"、新郎 01.名字；intro.mov')), ["3", "4", "5"]);
  assert.deepEqual(ids(match(quotedNames(photos.slice(2)))), ["3", "4", "5"]);
  assert.deepEqual(parseProofInput('"a""b.jpg"\t"two words"\r\n"c，d";f').values, ['a"b.jpg', "two words", "c，d", "f"]);
  assert.deepEqual(ids(match("新郎 01.名字.jpg")), []);
});

test("hidden name collisions never auto-select, explicit folder suffix and pairs disambiguate", () => {
  const result = match("IMG_4,IMG_4.JPG;A/IMG_4;img_4.arw;d:\\B\\IMG_4.jpg;not-here", [photos[0]]);
  assert.deepEqual(ids(result), ["1"]);
  assert.equal(result.duplicates, 1);
  assert.deepEqual(result.issues.map(x => x.reason), ["重名", "重名", "筛选外", "未找到"]);
  assert.deepEqual(ids(match("B/IMG_4.JPG, A/IMG_4, A/IMG_4.arw")), ["2", "1"]);
  assert.deepEqual(ids(match("not-B/img_4.jpg, other/IMG_4.arw")), []);
});

test("proof receipts use the private index, survive resorting, and refuse stale pairs and invalid numbers", () => {
  const input = parseProofInput("\uFEFFis-AbCDEF1234\r\n#0002, 1，0002 0000 55 3 4 1-3");
  assert.equal(input.code, "ABCDEF1234");
  const index = [{ key: "03", pair: null }, { key: "01", pair: "raw" }, { key: "05", pair: "extra" }, { key: "99", pair: null }];
  const result = resolveProof(input, [...photos].reverse(), photos, index);
  assert.deepEqual(ids(result), ["1", "3"]);
  assert.deepEqual(result.matched.map(m => m.position), [2, 1]);
  assert.equal(result.duplicates, 1);
  assert.deepEqual(result.issues.map(x => x.reason), ["编号无效", "编号无效", "文件已变更", "未找到", "编号无效"]);
  const hidden = resolveProof(input, photos, [photos[3]], index);
  assert.equal(hidden.matched.length, 0);
  const collision = resolveProof(parseProofInput("IS-ABCDEF1234 1"), [...photos, { ...photos[2], id: "6" }], photos, index);
  assert.deepEqual(collision.issues, [{ value: "1", reason: "重名" }]);
});

test("legacy album keys are accepted only in the old to new direction and collisions stay ambiguous", () => {
  const key = "a".repeat(16), pair = "b".repeat(16);
  const item = { ...photos[0], source_key: key + key, pair_key: pair + pair };
  const match = (library,stamp) => resolveProof(parseProofInput("IS-ABCDEF1234 1"), library, library, [stamp]);
  assert.deepEqual(ids(match([item],{key,pair})),["1"]);
  assert.deepEqual(ids(match([item],{key:key+key,pair:pair+pair})),["1"]);
  assert.deepEqual(ids(match([item],{key:key+key,pair:pair+key})),[]);
  assert.deepEqual(ids(match([{...item,source_key:key}],{key:key+key,pair})),[]);
  assert.equal(match([item,{...item,id:"other",source_key:key+pair}],{key,pair}).issues[0].reason,"重名");
});

test("invalid receipts, unclosed quotes, missing index and excessive pasted input fail explicitly", () => {
  assert.throws(() => parseProofInput("IS-ABCDEF1234"), /编号/);
  assert.throws(() => parseProofInput("IS-ABCDEF1234 1 IS-CAFE123456 2"), /一个册号/);
  assert.throws(() => parseProofInput('"IMG_4, 新郎'), /引号/);
  assert.throws(() => parseProofInput("x".repeat(MAX_INPUT+1)), /过长/);
  assert.throws(() => parseProofInput("x,".repeat(10001)), /10,000/);
  assert.throws(() => match("IS-ABCDEF1234:1,3"), /编号记录/);
  assert.throws(() => match("0001, 0003"), /需要册号/);
  assert.throws(() => match("0001 0003"), /需要册号/);
  assert.throws(() => match("IS-ABCDE1234X 1, 3"), /册号格式错误/);
  assert.deepEqual(ids(match("0001.jpg, 0003.cr3")), []);
});

test("an IS- filename stays a filename and Chinese separators work after a receipt code", () => {
  const names = ["IS-婚礼 01.JPG", "IS-ABCDEF1234 01.jpg", "IS-灯光 第一组.raw"];
  const items = names.map((jpg_path,i) => ({ id:String(i), jpg_path }));
  for (const text of [names.join("\n"), quotedNames(items)]) {
    const input = parseProofInput(text);
    assert.equal(input.code, null);
    assert.deepEqual(ids(resolveProof(input, items, items)), ["0","1","2"]);
  }
  assert.deepEqual(parseProofInput("IS-123456ABCD、0001、0002"), {code:"123456ABCD", values:["0001","0002"]});
  assert.throws(() => parseProofInput("IS-123456ABCZ、0001、0002"), /册号格式/);
});
