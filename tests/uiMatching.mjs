// Optional Playwright regression against the production bundle. Tauri IPC
// fixtures are confined to this headless context. No desktop bridge is used.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
const { chromium } = await import(process.env.PLAYWRIGHT_PATH
  ? pathToFileURL(process.env.PLAYWRIGHT_PATH) : "playwright");
const browser = await chromium.launch({ headless: true });
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6500);
const errors = [];
page.on("pageerror", error => { errors.push(String(error)); console.error(error); });
page.on("console", m => { if (m.type() === "error") console.error(m.text()); });
await page.route("**/*", async route => {
  const url = new URL(route.request().url());
  if (url.origin !== "http://localhost:1420") return route.abort();
  if (url.pathname === "/sample.svg") {
    const tone = url.searchParams.get("tone") === "1" ? "#7051a0" : "#03858e";
    return route.fulfill({ contentType: "image/svg+xml", body:
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 135"><rect width="200" height="135" fill="' + tone +
      '"/><circle cx="145" cy="39" r="18" fill="#fbd293"/><path d="M0 120L60 57L99 90L145 73L200 130V136H0" fill="#132d41"/></svg>' });
  }
  if (url.pathname === "/" || /^\/assets\/[\w.-]+$/.test(url.pathname)) {
    return route.fulfill({ path: resolve("dist", url.pathname.slice(1) || "index.html") });
  }
  return route.fulfill({ status: 204, body: "" });
});
await page.addInitScript(() => {
  const rows = Array.from({ length: 12 }, (_, n) => ({
    id: "id-" + n, source_key: "source-" + n, base_name: "样片 " + String(n).padStart(2, "0"),
    jpg_path: "/photos/" + n + ".jpg", raw_path: null, video_path: null, media_type: "image",
    root_dir: "/photos", dir_path: n < 6 ? "/photos" : "/photos/副本",
    file_size: 2500012, modified_ms: 1777111000000 + n, rating: 0, color_label: "", status: "pending",
    camera: "Sample Camera", date_taken: "2026:12:15 08:20:" + (10 + n), tags: [], description: "",
  }));
  window.qa = { saved: [], searches: [], cancelled: [], slow: false, rows };
  let sequence = 0;
  const handlers = new Map();
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    transformCallback(cb) { handlers.set(++sequence, cb); return sequence; },
    unregisterCallback(id) { handlers.delete(id); },
    convertFileSrc(path) {
      return (window.qa.broken && path.endsWith("/1.jpg") ? "/invalid.svg" : "/sample.svg") + "?tone=" + Number(path.includes("1.")) + "&";
    },
    async invoke(cmd, args, options) {
      switch (cmd) {
        case "plugin:event|listen": return args.handler;
        case "load_library": return { history: [], projects: [], tutorial_completed: true };
        case "pick_folder": return "/photos";
        case "check_paths_exist": return { "/photos": true };
        case "scan_folders": return rows.map(r => ({ ...r }));
        case "get_cache_stats": return { total_bytes: 0, file_count: 0 };
        case "get_thumbnail": return args.path;
        case "start_proof":
          if (window.qa.active) throw new Error("duplicate export");
          window.qa.active = args;
          window.qa.pages = [];
          return;
        case "proof_preview": {
          if (window.qa.slow) await new Promise(resolve => setTimeout(resolve, 450));
          const canvas = document.createElement("canvas");
          canvas.width = 210;
          canvas.height = 120;
          return (await new Promise(resolve => canvas.toBlob(resolve, "image/jpeg"))).arrayBuffer();
        }
        case "append_proof": {
          const headers = options.headers;
          if (window.qa.active.options.code !== headers["x-proof-code"] ||
            Number(headers["x-proof-part"]) !== window.qa.pages.length) throw new Error("out-of-order page");
          const image = await createImageBitmap(new Blob([args], {type: "image/jpeg"}));
          window.qa.pages.push([image.width, image.height]);
          image.close();
          return;
        }
        case "finish_proof":
          window.qa.delivered = args.commit;
          window.qa.active = null;
          return { files: 1, path: "/test/proofs.jpg", bytes: 123456 };
        case "proof_receipt":
          if (args.code !== "123456789A") throw new Error("未找到册号");
          return [{ key: "source-0", pair: null }, { key: "source-2", pair: null }];
        case "verify_proof_selection":
          if (window.qa.stale) throw new Error("素材已变更，请重新扫描目录");
          window.qa.selected = args.targets.map(t => t.id);
          return;
        case "get_media_details": return { exif: {}, histogram: null };
        case "list_subdirectories_batch": return {};
        case "search_fts": return args.query === "fixture-index" ? ["id-3"] : [];
        case "save_item_changes":
          if (window.qa.saveFailed) throw new Error("D:/private-session/photo.xmp");
          window.qa.saved.push(args.changes);
          return;
        case "analyze_sharpness_batch": return args.items.map((item, i) => ({
          id: item.id, score: i + 1, hotspot_x: 0.5, hotspot_y: 0.5,
        }));
        case "cancel_media_matches": window.qa.cancelled.push(args.taskId); return;
        case "find_media_matches": {
          const { items, referenceId, taskId, onProgress } = args;
          window.qa.searches.push({ referenceId, taskId, count: items.length });
          const candidate = items.filter(i => i.id !== referenceId);
          onProgress.onmessage({ current: 1, total: items.length });
          if (window.qa.slow) await new Promise(resolve => setTimeout(resolve, 550));
          const groups = referenceId
            ? [[{ id: referenceId, score: 100 }, ...candidate.map((i, n) => ({ id: i.id, score: 99 - n }))]]
            : [items.slice(0, 2), items.slice(2, 5)].filter(g => g.length > 1).map(g => g.map(i => ({ id: i.id })));
          return { groups, checked: items.length, skipped: 0, errors: [] };
        }
      }
    },
  };
});
const button = (name) => page.getByRole("button", { name, exact: true });
const tab = name => page.getByRole("tab", { name, exact: true });
const dialog = page.getByRole("dialog");
const text = content => page.getByText(content, { exact: true });
const key = k => page.keyboard.press(k);
async function screen(name) {
  if (process.env.MATCH_SCREEN_DIR) {
    await page.screenshot({ path: resolve(process.env.MATCH_SCREEN_DIR, name + ".png"), animations: "disabled" });
  }
}
async function runAdvanced() {
  const field = name => dialog.getByLabel(name,{exact:true});
  const preset = "选片 A";
  const reset = async () => {
    await page.reload();
    await button("打开文件夹").first().click();
    await button("组合筛选").waitFor();
    await button("查重与相似图").waitFor();
  };
  const ready = () => page.waitForFunction(() => {
    const images = [...document.querySelectorAll(".duel-layer img")];
    return images.length > 0 && images.every(i=>i.complete && i.naturalWidth>0) &&
      !document.querySelector(".duel-stage .animate-spin");
  });
  await reset();
  await page.setViewportSize({width:1024,height:680});
  await key("Control+f");
  await button("添加条件").click();
  await field("条件 2 字段").selectOption("name");
  assert.ok(await button("应用筛选").isDisabled());
  await field("条件 2 值").fill("样片 0");
  await dialog.getByText(/匹配 10 \/ 12/).waitFor();
  await field("方案名称").fill(preset);
  await button("保存方案").click();
  await screen("advanced-filter");
  await button("保存方案").click();
  await button("确认覆盖").click();
  await button("应用筛选").click();
  await button("编辑组合筛选").waitFor();
  await button("全选").click();
  await text("已选 10 项").waitFor();
  await reset();
  await button("组合筛选").click();
  await field("载入方案").selectOption(preset);
  assert.equal(await field("条件 2 值").inputValue(),"样片 0");
  await button("移除方案").click();
  await button("确认移除").click();
  await field("条件 2 值").fill("nothing");
  await button("应用筛选").click();
  await text("当前筛选或搜索条件下没有匹配的素材").waitFor();
  await button("清除组合筛选").click();
  await button("组合筛选").click();
  await field("条件 1 字段").selectOption("name");
  await field("条件 1 值").fill("0.jpg");
  await button("添加条件").click();
  await field("条件 2 字段").selectOption("name");
  await field("条件 2 值").fill("1.jpg");
  await field("条件 1 关系").selectOption("is");
  await field("条件 2 关系").selectOption("is");
  await field("匹配方式").selectOption("any");
  await button("应用筛选").click();
  await button("全选").click();
  await text("已选 2 项").waitFor();
  await page.evaluate(() => { window.qa.broken = true; });
  await key("v");
  await button("重新加载").waitFor();
  assert.ok(await button("选 B").isDisabled());
  await key("ArrowRight");
  assert.equal(await button("标记优选为保留").count(),0);
  await page.evaluate(() => { window.qa.broken = false; });
  await button("重新加载").click();
  await ready();
  const canvas = dialog.locator(".duel-stage");
  await screen("advanced-wipe");
  const rect = await canvas.boundingBox();
  const x = rect.x + rect.width / 2, y = rect.y + rect.height / 2;
  await page.mouse.move(x,y);
  await page.mouse.down();
  await page.mouse.move(x-rect.width/4,y);
  await page.mouse.up();
  assert.equal(await field("分界位置").inputValue(),"25");
  await field("分界位置").focus();
  await key("ArrowLeft");
  assert.equal(await field("分界位置").inputValue(),"24");
  await button("放大预览").click();
  await text("130%").waitFor();
  await key("3");
  await field("B 不透明度").fill("70");
  await key("4");
  await dialog.locator('[data-mode="difference"]').waitFor();
  await screen("advanced-difference");
  await key("0");
  await key("1");
  await screen("advanced-split");
  await dialog.focus();
  await key("x");
  await key("ArrowLeft");
  await button("仅选中优选").waitFor();
  await key("Control+z");
  await ready();
  await key("ArrowRight");
  await button("保留优选，其余标去除…").click();
  await screen("advanced-confirm");
  await key("Escape");
  await button("仅选中优选").waitFor();
  await page.evaluate(() => { window.qa.stale = true; });
  await button("标记优选为保留").click();
  await dialog.getByText(/素材已变更/).waitFor();
  assert.equal(await page.evaluate(() => window.qa.saved.length),0);
  await page.evaluate(() => { window.qa.stale = false; });
  await button("保留优选，其余标去除…").click();
  await button("确认标记").click();
  await dialog.waitFor({state:"detached"});
  await page.waitForFunction(() => window.qa.saved.length === 1);
  assert.deepEqual(await page.evaluate(() => window.qa.saved[0].map(i=>[i.id,i.status])),[["id-0","reject"],["id-1","keep"]]);
  await key("Control+z");
  await page.waitForFunction(() => window.qa.saved.length === 2);
  assert.deepEqual(await page.evaluate(() => window.qa.saved[1].map(i=>i.status)),["pending","pending"]);
  await button("清除组合筛选").click();
  await key("F2");
  const search = page.getByLabel("搜索文件名或标签");
  await search.fill("fixture-index");
  await text("样片 03").first().waitFor();
  await page.waitForFunction(() => window.qa.saved.length === 3);
  await search.fill("out-of-scope");
  await text("当前筛选或搜索条件下没有匹配的素材").waitFor();
  await search.fill("");
  await page.evaluate(() => { localStorage.setItem("image_select_smart_filters_v1","[null]"); });
  await button("组合筛选").click();
  await dialog.getByText(/已暂停写入/).waitFor();
  await button("应用筛选").click();
  assert.equal(await page.evaluate(()=>localStorage.getItem("image_select_smart_filters_v1")),"[null]");
  console.log("Smart filters, local presets, no matches, fixed reference, decode retry, zoom, slider, overlay, difference, undo, stale preflight and batch commit passed");
}
try {
  await page.goto("http://localhost:1420/");
  const open = button("打开文件夹").first();
  await open.click();
  await button("查重与相似图").waitFor();
  await button("查重与相似图").click();
  await button("开始查找").click();
  await text("重复素材 2 项").waitFor();
  for (let i = 0; i < 16; i++) {
    await key(i < 13 ? "Tab" : "Shift+Tab");
    assert.ok(await dialog.evaluate(d => d.contains(document.activeElement)));
  }
  await dialog.focus();
  await key("F3");
  await key("x");
  await button("下一组").click();
  await text("重复素材 3 项").waitFor();
  await screen("exact");
  assert.equal(await page.evaluate(() => window.qa.saved.length), 0);
  await button("并排对比 (3)").click();
  await button("返回查找结果 (D)").waitFor();
  assert.equal(await page.locator("[data-compare-panel]").count(), 3);
  await key("d");
  await text("重复素材 3 项").waitFor();
  await button("选中整组 (3)").click();
  await key("F3");
  await page.waitForFunction(() => window.qa.saved.length === 1);
  assert.deepEqual(await page.evaluate(() => window.qa.saved[0].map(i => i.color_label)), ["green", "green", "green"]);
  await key("Control+z");
  await page.waitForFunction(() => window.qa.saved.length === 2);
  assert.ok(await page.evaluate(() => window.qa.saved.at(-1).every(i => i.color_label === "")));
  await key("d");
  await page.getByLabel("查找范围").selectOption("selected");
  await tab("以图找相似").click();
  await button("开始查找").click();
  await text("相似照片 2 张").waitFor();
  assert.equal(await page.evaluate(() => window.qa.searches.at(-1).count), 3);
  await page.getByLabel("查找范围").selectOption("filtered");
  await button("开始查找").click();
  await text("相似照片 10 张").waitFor();
  await page.setViewportSize({ width: 1024, height: 680 });
  await screen("similar-small");
  assert.ok(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth));
  await button("下一页").click();
  await button("上一页").click();
  await page.getByLabel("最低相似度").focus();
  await key("End");
  await text("未找到符合阈值的照片，可调低相似度。").waitFor();
  assert.equal(await page.evaluate(() => window.qa.searches.length), 3);
  await key("Escape");
  await dialog.waitFor({ state: "hidden" });
  await page.evaluate(() => { window.qa.slow = true; });
  await key("d");
  await button("开始查找").click();
  await button("取消查找").click();
  await text("已取消，本次结果已丢弃。").waitFor();
  await page.evaluate(() => { window.qa.slow = false; });
  await tab("以图找相似").click();
  await button("开始查找").click();
  await text("相似照片 10 张").waitFor();
  await page.waitForTimeout(620);
  assert.equal(await text("相似照片 10 张").count(), 1);
  assert.ok(await page.evaluate(() => window.qa.cancelled[0] === window.qa.searches[3].taskId));
  await key("Escape");
  await button("锐度推荐").click();
  await button("已评最佳锐度").waitFor();
  await screen("grid-small");
  for (const width of [1024, 1120, 1240, 1280, 1366, 1440, 1536, 1920]) {
    await page.setViewportSize({ width, height: 680 });
    await page.waitForFunction(w => window.innerWidth === w, width);
    const layout = await page.evaluate(() => {
      const controls = document.querySelector(".review-controls");
      const bar = document.querySelector(".selection-bar");
      const bounds = controls.getBoundingClientRect();
      const children = [...controls.children].map(child => child.getBoundingClientRect()).filter(r => r.width);
      return {
        overlap: children.some(r => r.left < bounds.left - 1 || r.right > bounds.right + 1),
        clipped: bar.scrollWidth > bar.clientWidth + 1,
      };
    });
    assert.deepEqual(layout, { overlap: false, clipped: false }, "layout at " + width);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  await button("切换浅色/深色外观").click();
  await key("d");
  await tab("以图找相似").click();
  await button("开始查找").click();
  await text("相似照片 10 张").waitFor();
  await screen("similar-light");
  await button("逐张对照").click();
  await button("下一张候选").waitFor();
  const panels = () => page.locator("[data-compare-panel]").evaluateAll(items => items.map(el => el.ariaLabel));
  assert.deepEqual(await panels(), ["参考图 样片 02", "候选图 样片 00"]);
  await screen("pairs");
  await button("双图对比").click();
  await text("双图对比").last().waitFor();
  await key("4");
  await dialog.locator('[data-mode="difference"]').waitFor();
  assert.equal(await button("选 A").count(), 0);
  await key("ArrowRight");
  await key("p");
  await key("Escape");
  await dialog.waitFor({state:"detached"});
  assert.deepEqual(await panels(), ["参考图 样片 02", "候选图 样片 00"]);
  await page.getByTitle("同步放大", { exact: true }).click();
  await text("140%").waitFor();
  await key("ArrowRight");
  await page.getByLabel("候选图 样片 01", { exact: true }).waitFor();
  assert.deepEqual(await panels(), ["参考图 样片 02", "候选图 样片 01"]);
  assert.equal(await text("140%").count(), 1);
  await key("Control+a");
  await key("p");
  await page.waitForFunction(() => window.qa.saved.length === 3);
  assert.deepEqual(await page.evaluate(() => window.qa.saved.at(-1).map(i => [i.id, i.status])), [["id-1", "keep"]]);
  await page.locator("[data-compare-panel]").first().click();
  await page.waitForTimeout(240);
  await key("Enter");
  await button("上一张候选").click();
  await page.getByLabel("候选图 样片 00", { exact: true }).waitFor();
  await key("Control+z");
  await page.waitForFunction(() => window.qa.saved.length === 4);
  assert.deepEqual(await page.evaluate(() => window.qa.saved.at(-1).map(i => [i.id, i.status])), [["id-1", "pending"]]);
  await page.setViewportSize({ width: 1024, height: 680 });
  await screen("pairs-small");
  await key("Escape");
  await text("相似照片 10 张").waitFor();
  await button("并排对比 (4)").click();
  await page.locator("[data-compare-panel]").first().click();
  await page.waitForTimeout(260);
  await text("保留所选，其余去除 (Enter)").waitFor();
  await key("d");
  await dialog.getByRole("button", { name: /样片 00/ }).click();
  await button("并排对比 (3)").click();
  await button("返回查找结果 (D)").waitFor();
  await key("Enter");
  await page.waitForTimeout(350);
  assert.equal(await page.evaluate(() => window.qa.saved.length), 4);
  assert.equal(await text("保留所选，其余去除 (Enter)").count(), 0);
  await key("g");
  await button("全选").click();
  await button("反选").click();
  await text("选择任意图片或视频查看详情与打标").waitFor();
  await key("x");
  await key("F1");
  await page.waitForTimeout(360);
  assert.equal(await page.evaluate(() => window.qa.saved.length), 4);
  await key("ArrowRight");
  await page.getByText("样片 00", { exact: true }).first().waitFor();
  await key("F2");
  await page.waitForFunction(() => window.qa.saved.length === 5);
  assert.deepEqual(await page.evaluate(() => window.qa.saved.at(-1).map(i => [i.id, i.color_label])), [["id-0", "yellow"]]);
  await key("b");
  await tab("离线选片册").waitFor();
  await dialog.focus();
  await key("F4");
  await key("p");
  await key("d");
  await page.getByLabel("文字水印").fill("Studio · 样片");
  await page.getByLabel("标题", {exact:true}).fill("初冬 · 城市人像");
  await page.getByLabel("限选张数").fill("19");
  assert.equal(await button("导出 HTML 选片册").isDisabled(), true);
  await page.getByLabel("限选张数").fill("5");
  await page.getByLabel("保存位置", {exact:true}).fill("/test");
  await screen("proof-small");
  await page.evaluate(() => { window.qa.slow = true; });
  await button("导出 HTML 选片册").click();
  await button("取消导出").click();
  await text("已取消，本次未导出文件。").waitFor();
  assert.equal(await page.evaluate(() => window.qa.delivered), false);
  await page.evaluate(() => { window.qa.slow = false; });
  await tab("编号联系表").click();
  await page.getByLabel("每页排版").selectOption("3");
  await page.getByLabel("显示文件名").check();
  await page.getByLabel("深色背景").uncheck();
  await screen("sheet-small");
  await button("导出 JPEG 联系表").click();
  await button("再导一份").waitFor();
  assert.equal(await page.evaluate(() => window.qa.delivered), true);
  assert.deepEqual(await page.evaluate(() => window.qa.pages), [[2160, 2668]]);
  await tab("导入回单").click();
  await page.locator("#proof-picks").fill("IS-0000000000 1");
  await button("核对清单").click();
  await text("未找到册号").waitFor();
  await page.getByLabel("回单文件").setInputFiles({
    name: "proof.txt", mimeType: "text/plain", buffer: Buffer.from("IS-123456789A\n1, 2, 2, 3"),
  });
  await button("核对清单").click();
  await text("匹配 2 项 · 重复 1 项 · 跳过 1 项").waitFor();
  await screen("receipt-small");
  await page.evaluate(() => { window.qa.stale = true; });
  await button("选中匹配项 (2)").click();
  await text("素材已变更，请重新扫描目录").waitFor();
  await page.evaluate(() => { window.qa.stale = false; });
  await button("选中匹配项 (2)").click();
  await dialog.waitFor({state:"detached"});
  assert.deepEqual(await page.evaluate(() => window.qa.selected), ["id-0","id-2"]);
  assert.equal(await page.evaluate(() => window.qa.saved.length), 5);
  await page.setViewportSize({ width: 1440, height: 900 });
  await button("切换浅色/深色外观").click();
  await button("选片册与回单").click();
  assert.equal(await page.getByLabel("导出范围").inputValue(), "selected");
  await screen("proof-wide");
  await key("Escape");
  await dialog.waitFor({state:"detached"});
  await key("Tab");
  await text("客户选片 · 仅选中").waitFor();
  await text("1 / 2").waitFor();
  await button("切换播放间隔").click();
  await button("切换播放间隔").click();
  assert.equal(await button("切换播放间隔").innerText(), "2 秒");
  await button("循环播放").click();
  await key("Space");
  await button("暂停幻灯片").waitFor();
  await text("2 / 2").waitFor();
  await screen("presentation");
  await text("1 / 2").waitFor();
  await button("循环播放").click();
  await text("2 / 2").waitFor();
  await button("播放幻灯片").waitFor();
  await button("播放幻灯片").click();
  await text("1 / 2").waitFor();
  await page.evaluate(() => { window.qa.saveFailed = true; });
  await key("p");
  await button("播放幻灯片").waitFor();
  await text("修改尚未完整保存，请退出演示后重试。").waitFor();
  assert.equal(await page.getByText(/private-session/).count(),0);
  await dialog.getByRole("button", {name:"下一张", exact:true}).click();
  await text("2 / 2").waitFor();
  await key("ArrowLeft");
  await text("1 / 2").waitFor();
  await key("Escape");
  await dialog.waitFor({state:"detached"});
  await page.getByText(/private-session/).waitFor();
  await page.evaluate(() => { window.qa.saveFailed = false; });
  await button("重试").click();
  await page.waitForFunction(() => window.qa.saved.length === 6);
  assert.deepEqual(await page.evaluate(() => window.qa.saved.at(-1).map(i=>[i.id,i.status])), [["id-0","keep"]]);
  await button("提取选中 (2)").waitFor();
  await button("全选").click();
  await button("反选").click();
  await key("Tab");
  await text("1 / 12").waitFor();
  await key("Space");
  await button("暂停幻灯片").waitFor();
  await button("查看细节").click();
  await button("播放幻灯片").waitFor();
  await key("Tab");
  await dialog.waitFor({state:"detached"});
  await runAdvanced();
  assert.deepEqual(errors, []);
  console.log("UI passed: both searches, scope, pagination, modal isolation, compare/return, group selection, color/undo, threshold, cancel/retry, burst analysis, albums, JPEG, TXT, stale selections, slideshow, private save failure and retry");
} catch (err) {
  console.error((await page.locator("body").innerText()).slice(-1400));
  await screen("error");
  throw err;
} finally {
  await browser.close();
}
