import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { resolve } from "node:path";

// Match the application only. Dependency versions and old changelog entries
// are deliberately excluded, even if they have the same numeric value.
const fields = {
  "package.json": [/^  "version": "([^"]+)"/m],
  "package-lock.json": [
    /^  "version": "([^"]+)"/m,
    /^    "": \{\r?\n      "name": "image-select",\r?\n      "version": "([^"]+)"/m,
  ],
  "src-tauri/tauri.conf.json": [/^  "version": "([^"]+)"/m],
  "src-tauri/Cargo.toml": [/^\[package\]\r?\nname = "image-select"\r?\nversion = "([^"]+)"/m],
  "src-tauri/Cargo.lock": [/^\[\[package\]\]\r?\nname = "image-select"\r?\nversion = "([^"]+)"/m],
  "README.md": [/^当前版本 \*\*v([\d.]+)\*\*/m],
};
const history = "PROJECT_PROGRESS.md";
const heading = /^## 修复版本记录\r?\n\r?\n### v([\d.]+)/m;

export function updateVersion(root, note) {
  const paths = [...Object.keys(fields), history];
  const files = Object.fromEntries(paths.map(path => [path, readFileSync(resolve(root, path), "utf8")]));
  const current = JSON.parse(files["package.json"]).version;
  const parts = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(current);
  if (!parts) throw new Error("请使用 主版本.次版本.补丁号 格式");
  const next = parts[1] + "." + parts[2] + "." + (BigInt(parts[3]) + 1n);
  const updated = { ...files };

  // Validate the entire set before modifying the first file.
  for (const [path, patterns] of Object.entries({ ...fields, [history]: [heading] })) {
    if (path.endsWith(".json")) JSON.parse(files[path]);
    for (const pattern of patterns) {
      const value = pattern.exec(files[path])?.[1];
      if (value !== current) {
        throw new Error(path + " 应为 v" + current + "，实际为 " + (value ?? "缺少版本字段"));
      }
      if (path !== history) {
        updated[path] = updated[path].replace(pattern, match => match.replace(current, next));
      }
    }
  }
  if (note === undefined) return current;
  if (!note.trim() || /[\n\r]/.test(note)) throw new Error("请提供一行实际修复摘要");
  const today = new Date();
  const date = new Date(today.getTime() - today.getTimezoneOffset() * 60_000).toISOString().slice(0, 10);
  const eol = files[history].includes("\r\n") ? "\r\n" : "\n";
  const entry = ["### v" + next + " · " + date, "", note.trim(), "", ""].join(eol);
  const start = files[history].search(heading);
  const at = files[history].indexOf("### v", start);
  updated[history] = files[history].slice(0, at) + entry + files[history].slice(at);

  const written = [];
  try {
    for (const path of paths) {
      writeFileSync(resolve(root, path), updated[path]);
      written.push(path);
    }
  } catch (error) {
    for (const path of written.reverse()) writeFileSync(resolve(root, path), files[path]);
    throw error;
  }
  return next;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  try {
    const [, , action, ...args] = process.argv;
    if (action !== "patch" && action !== "check") throw new Error("请指定 patch 或 check");
    const root = fileURLToPath(new URL("../", import.meta.url));
    const version = updateVersion(root, action === "patch" ? args.join(" ") : undefined);
    console.log("Image Select v" + version + (action === "patch" ? " 已更新" : " 版本一致"));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
