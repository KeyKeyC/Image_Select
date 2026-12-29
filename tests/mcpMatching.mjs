// Usage: node tests/mcpMatching.mjs path/to/image-select.exe
// Runs the real stdio server with an isolated library, bridge and temporary cache.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { crc32, deflateSync } from "node:zlib";

const exe = resolve(process.argv[2] || "src-tauri/target/debug/image-select.exe");
const version = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
const root = mkdtempSync(join(tmpdir(), "image-select-match-"));
const folder = join(root, "中文 样片");
mkdirSync(folder);
const sub = join(folder, "副本");
mkdirSync(sub);

function number(value) {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32BE(value);
  return bytes;
}

function chunk(type, data) {
  const bytes = Buffer.concat([Buffer.from(type), data]);
  return Buffer.concat([number(data.length), bytes, number(crc32(bytes))]);
}

function png(exposure, flip = false) {
  const lines = [];
  for (let y = 0; y < 100; y++) {
    lines.push(0);
    for (let x = 0; x < 160; x++) {
      const warm = (x < 80) !== flip;
      lines.push((warm ? 190 : 10) + exposure, 2*y + exposure, (warm ? 15 : 195) + exposure);
    }
  }
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", Buffer.concat([number(160), number(100), Buffer.from([8, 2, 0, 0, 0])])),
    chunk("IDAT", deflateSync(Buffer.from(lines))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

const samples = new Map();
for (const [name, data] of [
  ["a.png", png(0)], ["b.png", png(6)], ["c.png", png(0, true)],
  ["副本/同图.png", png(0)], ["对照.png", png(0)], ["对照.arw", Buffer.from("a raw")],
  ["摄影.png", png(0)], ["摄影.arw", Buffer.from("b raw")],
  ["片段1.mp4", Buffer.from("mock video")], ["片段2.mp4", Buffer.from("mock video")],
  ["损坏.jpg", Buffer.from("unsupported")],
]) {
  const path = join(folder, name);
  samples.set(path, data);
  writeFileSync(path, data);
}
const child = spawn(exe, ["--mcp"], {
  env: { ...process.env, IMAGE_SELECT_DATA_DIR: root, TEMP: root, TMP: root, TMPDIR: root },
  windowsHide: true, stdio: ["pipe", "pipe", "inherit"],
});
const done = once(child, "close");
const timeout = setTimeout(() => child.kill(), 90000);
const output = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]();
let id = 0;
async function rpc(method, params) {
  const request = { jsonrpc: "2.0", id: ++id, method, params };
  child.stdin.write(JSON.stringify(request) + "\n");
  const line = await output.next();
  assert.ok(!line.done, "MCP server disconnected");
  const reply = JSON.parse(line.value);
  assert.equal(reply.id, request.id);
  assert.ok(!reply.error, JSON.stringify(reply.error));
  return reply.result;
}
async function call(name, args, expectError = false) {
  const reply = await rpc("tools/call", { name, arguments: args });
  assert.equal(reply.isError, expectError, JSON.stringify(reply.content).slice(0, 500));
  if (!expectError) return JSON.parse(reply.content[0].text);
}
try {
  assert.equal((await rpc("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "qa", version } })).serverInfo.version, version);
  const { tools } = await rpc("tools/list", {});
  assert.equal(tools.filter(t => t.name === "find_media_matches").length, 1);
  const scope = { dir_path: folder, recursive: true };
  const scan = await call("scan_media", scope);
  assert.equal(scan.total_matched, 9);
  const ref = scan.items.find(item => item.base_name === "a").id;
  const exact = await call("find_media_matches", scope);
  assert.equal(exact.checked, 9);
  assert.equal(exact.skipped, 0);
  assert.equal(exact.groups.length, 2);
  assert.ok(exact.groups.some(g => g.length === 2 && g.some(h => h.id === ref) && g.some(h => h.id.endsWith("|同图"))));
  assert.ok(exact.groups.some(g => g.length === 2 && g.every(h => h.id.endsWith("|mp4"))));
  const flat = await call("find_media_matches", { dir_path: folder });
  assert.equal(flat.groups.length, 1);
  const similar = { ...scope, mode: "similar", reference_id: ref };
  const r = await call("find_media_matches", similar);
  assert.equal(r.checked, 6);
  assert.equal(r.skipped, 1);
  assert.equal(r.groups[0][0].id, ref);
  assert.equal(r.groups[0].length, 5);
  assert.ok(r.groups[0].at(-1).id.endsWith("|b"));
  assert.ok(r.groups[0].at(-1).score < 100);
  const strict = await call("find_media_matches", { ...similar, minimum: 100 });
  assert.equal(strict.groups[0].length, 4);
  for (const invalid of [
    {}, { ...scope, mode: "unexpected" }, { ...scope, mode: "similar" }, { ...scope, reference_id: ref },
    { ...similar, minimum: -1 }, { ...similar, minimum: 101 }, { ...similar, minimum: 70.5 },
    { ...similar, recursive: "true" }, { ...similar, reference_id: "missing" },
    { ...similar, reference_id: scan.items.find(i => i.media_type === "video").id },
  ]) await call("find_media_matches", invalid, true);
  assert.equal(readdirSync(folder).filter(name => name.endsWith(".xmp")).length, 0);
  assert.ok((await call("scan_media", scope)).items.every(item => item.status === "pending" && !item.color_label));
  const saved = await call("update_media_cull", {
    ...scope, sync_xmp: true, updates: [{ id: ref, status: "keep", rating: 4, color_label: "green" }],
  });
  assert.equal(saved.updated, 1);
  const xmp = readFileSync(join(folder, "a.xmp"));
  assert.deepEqual((await call("find_media_matches", scope)).groups, exact.groups);
  const after = (await call("scan_media", scope)).items.find(i => i.id === ref);
  assert.deepEqual([after.color_label, after.status, after.rating], ["green", "keep", 4]);
  assert.deepEqual(readFileSync(join(folder, "a.xmp")), xmp);
  for (const [path, data] of samples) assert.deepEqual(readFileSync(path), data);
  console.log(JSON.stringify({ version, tools: tools.length, requests: id, exactGroups: exact.groups.length, similarOtherPhotos: r.groups[0].length - 1, originalsUnchanged: samples.size }));
} finally {
  child.stdin.end();
  const [exit] = await done;
  clearTimeout(timeout);
  rmSync(root, { recursive: true, force: true });
  assert.equal(exit, 0);
}
