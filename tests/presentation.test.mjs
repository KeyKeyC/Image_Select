import assert from "node:assert/strict";
import test from "node:test";
import { nextSlide, presentation } from "../src/utils/presentation.ts";

test("presentation starts after clearing selection, locks visible order and honors multiple picks", () => {
  const visible = ["3","2","1"];
  assert.equal(presentation([], [], null), null);
  assert.deepEqual(presentation(visible, [], null), {ids:visible,index:0,selectionOnly:false});
  assert.equal(presentation(visible, ["2"], "2").index, 1);
  assert.deepEqual(presentation(visible, ["1","3"], "1"), {ids:["3","1"],index:1,selectionOnly:true});
  assert.equal(presentation(visible, ["9","8"], "8"), null);
  assert.deepEqual(presentation(visible, ["3","8"], "8").ids, ["3"]);
});
test("slideshow never wraps unless requested and cannot advance past a changed or empty list", () => {
  assert.equal(nextSlide(1, 3, false), 2);
  assert.equal(nextSlide(2, 3, false), null);
  assert.equal(nextSlide(2, 3, true), 0);
  for (const [i, count] of [[-1,5],[0,0],[0,1],[2,2]]) assert.equal(nextSlide(i,count,true), null);
});
