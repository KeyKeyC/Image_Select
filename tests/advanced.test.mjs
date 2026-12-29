import test from "node:test";
import assert from "node:assert/strict";
import {
  baseResults, compileFilter, describeFilter, EXAMPLES, initialRule, MAX_PRESETS,
  MAX_RULES, parsePresets, resolveViewSelection, validFilter,
} from "../src/utils/smartFilters.ts";
import { captureDay, parseExifDateMs, parseExifTimestampMs } from "../src/utils/captureTime.ts";
import { groupGridEntries, sortMediaItems } from "../src/utils/viewPrefs.ts";
import { duelCurrent, duelSession, duelStep, FIT, limitFraming, zoomAt } from "../src/utils/duel.ts";

const photo = (id, props = {}) => ({
  id, base_name: id, jpg_path: "D:\\图库\\" + id + ".jpg", raw_path: null, video_path: null,
  media_type: "image", file_size: 1.5 * 1024 ** 2, modified_ms: 42, dir_path: "D:\\图库",
  status: "pending", tags: [], description: "", rating: 0, color_label: "", ...props,
});
const a = photo("A", { raw_path: "D:\\图库\\A.ARW", rating: 4, color_label: "blue",
  status: "keep", tags: ["城市", "Red sky"], description: "北方", camera: " Alpha ",
  focal_length: "50mm", date_taken: "2024:02:29 23:59:59.4-08" });
const b = photo("B", { raw_path: "B.cr2", jpg_path: null, tags: [" "] });
const c = photo("C");
const v = photo("V", { jpg_path: null, video_path: "V.MP4", media_type: "video" });
const rows = [a,b,c,v];
const ids = items => items.map(i => i.id);
const matching = (...spec) => ids(rows.filter(compileFilter({mode: "all",
  rules: spec.map(([field, value, op="is"]) => ({ field, op, value }))})));

test("saved searches combine all, any or none without mutating source or sharing drafts", () => {
  const stored = parsePresets(JSON.stringify(EXAMPLES));
  assert.deepEqual(stored,EXAMPLES);
  assert.deepEqual(stored.map(rule => ids(rows.filter(compileFilter(rule)))), [["A"],["B"],[],["B","C","V"]]);
  assert.deepEqual(ids(rows.filter(compileFilter({ ...stored[3], mode: "none" }))), ["A"]);
  assert.ok(describeFilter(stored[0]).includes("4 星"));
  stored[0].rules[0].value = "reject";
  assert.equal(EXAMPLES[0].rules[0].value, "keep");
  assert.deepEqual(parsePresets(null), []);
});

test("smart filters inspect both sides of pairs, metadata, extensions and binary MiB", () => {
  assert.deepEqual(matching(["name","a.arw"],["lens","50mm"],["tag","RED sky"],["description","北","contains"],
    ["camera","alpha"],["color","blue"],["rating","4","gte"],["folder","图库","contains"],["kind","pair"]), ["A"]);
  assert.deepEqual(matching(["name","mp4","contains"]), ["V"]);
  assert.deepEqual(matching(["name","图库","contains"]), []);
  assert.deepEqual(matching(["color","unlabeled"],["tag","","empty"],["rating","0"],["kind","image"]), ["B","C"]);
  assert.deepEqual(matching(["kind","noRaw"]), ["C"]);
  assert.deepEqual(matching(["kind","raw"]), ["A","B"]);
  assert.deepEqual(matching(["size","1.5","lte"],["size","1.50","gte"]), ids(rows));
  assert.deepEqual(matching(["size","1.51","gte"]), []);
});

test("invalid persisted rules and names never widen a search or overwrite the original", () => {
  const p = EXAMPLES[0];
  for (const bad of ["", "{", "null", "{}", "[null]", JSON.stringify([p,p]), JSON.stringify([{...p,name:" "}]),
    JSON.stringify(Array.from({length:MAX_PRESETS+1}, (_,n) => ({...p,name:String(n)})))]) {
    assert.throws(() => parsePresets(bad));
  }
  for (const [field,value,op] of [["size","-2","gte"],["size","9e2","lte"],["size","NaN","gte"],
    ["date","2023-02-29","is"],["date","","gte"],["rating","6","is"],["tag","   ","contains"],
    ["kind","__proto__","is"],["camera",42,"is"],["constructor","A","is"],["status","keep","empty"],
    ["name","a".repeat(181),"is"],["tag","abc","unknown"]]) {
    assert.throws(() => compileFilter({mode:"all",rules:[{field,op,value}]}));
  }
  assert.ok(validFilter({mode:"all",rules:[initialRule("rating")]}));
  assert.ok(!validFilter({mode:"__proto__",rules:[initialRule("rating")]}));
  assert.ok(!validFilter({mode:"none",rules:[]}));
  assert.ok(!validFilter({mode:"any",rules:Array(MAX_RULES+1).fill(initialRule("kind"))}));
});

test("capture day follows camera calendar, timeline retains fractions, invalid dates stay missing", () => {
  assert.equal(captureDay(a.date_taken), "2024-02-29");
  assert.equal(groupGridEntries([{item:a}], "date")[0].label,"2024-02-29");
  assert.equal(parseExifDateMs(a.date_taken),Date.UTC(2024,2,1,7,59,59,400));
  assert.equal(parseExifTimestampMs(a.date_taken),parseExifDateMs(a.date_taken));
  assert.equal(parseExifTimestampMs("2024-02-29"),null);
  assert.ok(parseExifDateMs("2024-02-29"));
  assert.deepEqual(matching(["date","2024-02-29","lte"],["date","2024-02-28","gte"]),["A"]);
  assert.deepEqual(matching(["date","","empty"]),["B","C","V"]);
  for(const bad of ["2024:02-01", "2024-11-31", "2024:02:29 12:00:00.123+12:88", "2024-10-10T24:00:00"]) {
    assert.equal(captureDay(bad),"");
    assert.equal(parseExifDateMs(bad),null);
  }
  const early = photo("Z", {date_taken:"2024-03-01T07:59:59,399Z"});
  assert.deepEqual(ids(sortMediaItems([a,early],"time","asc")),["Z","A"]);
});

test("sidebar, FTS and live bridge only address matching visible IDs", () => {
  const filter = {typeFilter:"image",statusFilter:"keep",ratingFilter:4,colorFilter:"blue",
    tagFilter:"城市",cameraFilter:"Alpha",lensFilter:"50mm",dateFilter:"2024-02-29"};
  const result = baseResults(rows,filter,"other",new Set(["A","V"]),false,0,false);
  assert.deepEqual(result,[a]);
  assert.deepEqual(baseResults(rows,filter,"other",new Set(["A"]),true,1,false),[]);
  assert.deepEqual(resolveViewSelection(result,"C",["C"],undefined,undefined),{active:"A",ids:["A"]});
  assert.deepEqual(resolveViewSelection(result,null,[],["A"," A "],"A"),{active:"A",ids:["A"]});
  assert.throws(() => resolveViewSelection(result,"A",["A"],["A","C"],"A"));
  assert.throws(() => resolveViewSelection(result,"A",["A"],[],"missing"));
  assert.throws(() => resolveViewSelection(result,null,[],[null],null));
});

test("duel scope is explicit, ordered and unique, excludes videos and rejects stale edits", () => {
  assert.throws(() => duelSession(rows,new Set(["A","V"]),4,false));
  const d = duelSession([b,c,b,a,v],new Set(["V","A","B"]),4,false);
  assert.equal(d.videos,1);
  assert.deepEqual(d.selected,["B","A"]);
  assert.ok(duelCurrent(d,4,rows));
  assert.ok(!duelCurrent(d,5,rows));
  assert.ok(!duelCurrent(d,4,[b,c,v]));
  for (const change of [{status:"reject"},{rotation:90},{flip_h:true},{source_key:"new"},{raw_path:null}]) {
    assert.ok(!duelCurrent(d,4,[{...a,...change},b]));
  }
  assert.ok(duelCurrent(d,4,[{...a,rating:2},b]));
  assert.throws(() => duelSession(Array.from({length:10001},(_,i)=>photo(String(i))),null,1,false));
});

test("odd and even brackets need exactly n-1 choices, support replay and let every photo win", () => {
  for(let n=2;n<=31;n++) {
    const pictures=Array.from({length:n},(_,i)=>photo(String(i)));
    for (const target of pictures) {
      const history=[];
      while(history.length < n-1) {
        const step=duelStep(pictures,history);
        assert.equal(step.winner,null);
        assert.notEqual(step.a,step.b);
        history.push(step.b===target?"B":"A");
      }
      assert.equal(duelStep(pictures,history).winner,target);
      const undo=duelStep(pictures,history.slice(0,-1));
      assert.equal(undo.round,Math.ceil(Math.log2(n)));
      assert.ok([undo.a,undo.b].includes(target));
    }
  }
  assert.throws(() => duelStep([a,b],["A","B"]));
  assert.equal(duelStep([a,b,c],["B"]).b,c);
});

test("synchronized zoom anchors the cursor, preserves B registration and clamps limits", () => {
  const f=zoomAt({...FIT,dx:0.1},2,.25,-.25);
  assert.deepEqual(f,{...FIT,scale:2,x:-.25,y:.25,dx:.1});
  assert.deepEqual(zoomAt(f,.2),{...FIT,dx:.1});
  assert.equal(zoomAt(FIT,99).scale,12);
  assert.equal(limitFraming({...FIT,x:1,y:-1,dx:10}).dx,.48);
});
