import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { updateVersion } from "../scripts/version.mjs";

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "image-select-versions-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, "src-tauri"));
  const read = path => readFileSync(join(dir, path), "utf8");
  const write = (path, data) => writeFileSync(join(dir, path), data);
  const app = { name: "image-select", version: "0.1.9" };
  const json = data => JSON.stringify(data, null, 2) + "\n";
  write("package.json", json(app));
  write("package-lock.json", json({
    ...app, packages: { "": app, "node_modules/example": { version: app.version } },
  }));
  write("src-tauri/tauri.conf.json", json({ version: app.version }));
  const crate = 'name = "image-select"\r\nversion = "0.1.9"\r\n';
  write("src-tauri/Cargo.toml", "[package]\r\n" + crate);
  write("src-tauri/Cargo.lock", "[[package]]\r\n" + crate +
    '\r\n[[package]]\r\nname = "example"\r\nversion = "0.1.9"\r\n');
  write("README.md", "当前版本 **v0.1.9**\n");
  write("PROJECT_PROGRESS.md", "## 修复版本记录\r\n\r\n### v0.1.9\r\n\r\n旧记录\r\n");
  return { dir, read, write };
}

test("one patch per repair round, without changing dependencies or history", t => {
  const { dir, read } = fixture(t);
  const oldNotes = read("PROJECT_PROGRESS.md").split("### ")[1];
  assert.equal(updateVersion(dir, "修复换卡预览"), "0.1.10");
  assert.equal(updateVersion(dir), "0.1.10");
  assert.equal(updateVersion(dir), "0.1.10");
  const lock = JSON.parse(read("package-lock.json"));
  assert.equal(lock.version, "0.1.10");
  assert.equal(lock.packages[""].version, "0.1.10");
  assert.equal(lock.packages["node_modules/example"].version, "0.1.9");
  assert.match(read("src-tauri/Cargo.lock"), /name = "example"\r\nversion = "0\.1\.9"/);
  assert.match(read("PROJECT_PROGRESS.md"), /### v0\.1\.10 · \d{4}-\d\d-\d\d\r\n\r\n修复换卡预览/);
  assert.ok(read("PROJECT_PROGRESS.md").endsWith(oldNotes));
  assert.equal(updateVersion(dir, "修复导出"), "0.1.11");
  assert.equal(updateVersion(dir), "0.1.11");
});

test("a mismatched manifest or missing change summary cannot partially bump the project", t => {
  const { dir, read, write } = fixture(t);
  assert.throws(() => updateVersion(dir, "  "), /修复摘要/);
  write("src-tauri/tauri.conf.json", '{\n  "version": "0.1.8"\n}\n');
  assert.throws(() => updateVersion(dir), /tauri.conf.json/);
  assert.throws(() => updateVersion(dir, "修复预览"), /tauri.conf.json/);
  assert.equal(JSON.parse(read("package.json")).version, "0.1.9");
  assert.doesNotMatch(read("PROJECT_PROGRESS.md"), /修复预览/);
});
