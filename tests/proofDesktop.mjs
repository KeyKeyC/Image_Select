// Windows-only integration. Supply a dedicated hidden Tauri QA build as qa-test.exe.
// The app, bridge, thumbnails, history and WebView2 debug port use a fresh private root.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { createInterface } from "node:readline";
import { setTimeout as wait } from "node:timers/promises";
import { crc32, deflateSync } from "node:zlib";
const { chromium } = await import(process.env.PLAYWRIGHT_PATH
  ? pathToFileURL(process.env.PLAYWRIGHT_PATH) : "playwright");
const exe = resolve(process.argv[2] || "");
assert.equal(basename(exe), "qa-test.exe", "Pass the dedicated hidden WebView2 build.");
const work = dirname(exe);
const root = mkdtempSync(join(work, "proof-"));
const profile = join(root, "browser"), folder = join(root, "客户选片样片"), dest = join(root, "交付 区");
for (const dir of [profile, folder, dest]) mkdirSync(dir);
function number(value) {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32BE(value);
  return bytes;
}

function chunk(type, data) {
  const bytes = Buffer.concat([Buffer.from(type), data]);
  return Buffer.concat([number(data.length), bytes, number(crc32(bytes))]);
}

function png(exposure, flip = false, w = 160, h = 100) {
  const lines = Buffer.alloc((w * 3 + 1) * h);
  let pos = 0;
  for (let y = 0; y < h; y++) {
    pos++;
    for (let x = 0; x < w; x++) {
      const warm = (x < w / 2) !== flip;
      lines[pos++] = (warm ? 190 : 10) + exposure;
      lines[pos++] = Math.floor(200 * y / h) + exposure;
      lines[pos++] = (warm ? 15 : 195) + exposure;
    }
  }
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", Buffer.concat([number(w), number(h), Buffer.from([8, 2, 0, 0, 0])])),
    chunk("IDAT", deflateSync(lines)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}


const photo = i => join(folder, "Private-" + String(i).padStart(2, "0") + ".png");
const sheetBoundary = process.argv.includes("--sheet-capacity");
const count = sheetBoundary ? 1001 : process.argv.includes("--capacity") ? 300 : 13;
const sheetCount = sheetBoundary ? Math.ceil(1000 / 30) : Math.ceil(count / 12);
const files = Array.from({ length: count }, (_,i) => png((i % 13) * 3, i%2 === 1));
files[10] = png(30, false, 1600, 600);
files[11] = png(33, true, 720, 1440);
files.forEach((file, i) => writeFileSync(photo(i), file));
const paired = join(folder, "Private-05.ARW");
const rawBytes = Buffer.alloc(620_000, 4);
writeFileSync(paired, rawBytes);
writeFileSync(join(root, "library.json"), JSON.stringify({
  tutorial_completed: true, projects: [], history: [
    { path: folder, note: "", total: files.length, reviewed: 0, kept: 0, last_opened_ms: Date.now() }
  ]
}));

const errors = [];
const proc = spawn(exe, [], { windowsHide: true, stdio: ["ignore","inherit","inherit"], env: {
  ...process.env, TEMP: root, TMP: root, IMAGE_SELECT_DATA_DIR: root, WEBVIEW2_USER_DATA_FOLDER: profile,
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0 --remote-debugging-address=127.0.0.1 --disable-background-timer-throttling --disable-renderer-backgrounding",
}});
let app, page, browser;
const timeout = setTimeout(() => { if (proc.exitCode === null) proc.kill(); }, count >= 300 ? 300000 : 120000);
const watch = p => {
  p.setDefaultTimeout(10000);
  p.on("pageerror", e => errors.push(String(e)));
  p.on("console", m => { if (m.type() === "error") errors.push(m.text()); });
};
const shot = async (p, name) => p.screenshot({path: join(work, name + ".png"), animations: "disabled"});
async function connect() {
  let port;
  for (let n = 0; n < 150 && proc.exitCode === null; n++) {
    for (const path of [join(profile,"EBWebView","DevToolsActivePort"), join(profile,"DevToolsActivePort")]) {
      if (existsSync(path)) port = Number(readFileSync(path, "utf8").split(/\r?\n/)[0]);
    }
    if (port) break;
    await wait(120);
  }
  assert.ok(port, "Missing private port in " + profile);
  app = await chromium.connectOverCDP("http://127.0.0.1:" + port, {timeout: 8000});
  for (let n = 0; n < 60 && !page; n++) {
    page = app.contexts().flatMap(c => c.pages()).find(p => /^https?:\/\/tauri\.localhost/.test(p.url()));
    if (!page) await wait(150);
  }
  assert.ok(page, "Missing test WebView");
  watch(page);
}
async function openOffline(html, code) {
  browser = await chromium.launch({headless:true});
  const client = await browser.newPage({viewport:{width:1120, height:800}, offline:true});
  watch(client);
  const remote = [];
  client.on("request", req => { if (/^https?:/.test(req.url())) remote.push(req.url()); });
  await client.goto(pathToFileURL(html).href);
  assert.equal(await client.locator("article").count(), files.length);
  assert.equal(await client.locator("footer .code").textContent(), "IS-" + code);
  assert.equal(await client.locator("h1").textContent(), "婚礼 & 人像 <预览>");
  const dimensions = await client.locator("article .photo img").evaluateAll(images => Promise.all(images.map(async img => {
    img.loading = "eager";
    await img.decode();
    return [img.naturalWidth, img.naturalHeight];
  })));
  assert.deepEqual(dimensions.filter(([w,h]) => w < h).sort(), [[480,1280],[640,1280]]);
  assert.equal(dimensions.filter(([w,h]) => w === 160 && h === 100).length, count - 2);
  await client.locator(".pick").first().click();
  await client.locator(".photo").nth(1).click();
  await client.keyboard.press("ArrowRight");
  assert.equal(await client.locator("#number").innerText(), "0003");
  await client.keyboard.press("Space");
  await client.keyboard.press("ArrowRight");
  await client.locator("#toggle").click();
  await client.getByText("最多选 2 张，请先取消一张。").waitFor();
  await client.keyboard.press("Escape");
  await client.reload();
  await client.getByText("已选 2 / 限 2 张").waitFor();
  await shot(client, "album");
  await client.setViewportSize({width:375,height:746});
  await client.locator("#filter").click();
  assert.equal(await client.locator("article:visible").count(), 2);
  await shot(client,"album-mobile");
  assert.equal(await client.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  await client.locator("#send").click();
  const receipt = await client.locator("#result").inputValue();
  assert.equal(receipt, "IS-" + code + "\n0001, 0003");
  const downloadPromise = client.waitForEvent("download");
  await client.locator("#save").click();
  const download = await downloadPromise;
  assert.equal(readFileSync(await download.path(), "utf8"), receipt);
  await client.locator("#done").click();
  await client.locator(".photo").first().click();
  await client.locator("#toggle").click();
  assert.equal(await client.locator("#number").innerText(), "0003");
  await client.locator("#toggle").click();
  assert.equal(await client.locator("article:visible").count(), files.length);
  assert.deepEqual(remote, []);
  return receipt;
}
async function checkSheet(dir) {
  const names = readdirSync(dir).sort();
  assert.equal(names.length,sheetCount);
  const client = await browser.newPage({ viewport: { width: 760, height: 930 }, offline: true });
  for (const [i, name] of names.entries()) {
    assert.equal(name, "IS-" + basename(dir).slice("ImageSelect-".length) + "-" + String(i + 1).padStart(3,"0") + ".jpg");
    const source = readFileSync(join(dir,name));
    assert.equal(source.includes(Buffer.from("Private-")),false);
    await client.setContent('<body style="margin:0"><img width="740" src="data:image/jpeg;base64,' + source.toString("base64") + '"></body>');
    const dimensions = await client.locator("img").evaluate(async img => { await img.decode(); return [img.naturalWidth,img.naturalHeight]; });
    assert.equal(dimensions[0],2160);
    assert.ok(dimensions[1] > 600 && dimensions[1] < 4096);
    if (i === 0 || i === names.length - 1) await shot(client, (sheetBoundary ? "boundary" : "sheet") + (i + 1));
  }
}
async function runProof() {
  const role = (name, type="button") => page.getByRole(type, { name, exact:true });
  const txt = name => page.getByText(name, {exact:true}).first();
  const click = async loc => { await loc.waitFor({state:"attached"}); await loc.dispatchEvent("click"); };
  const fill = (loc, value) => loc.fill(value, { force:true });
  const proof = () => click(role("选片册与回单"));
  const dataDirs = () => readdirSync(dest).filter(n => /^ImageSelect-[A-F0-9]{10}$/.test(n));
  await click(txt("客户选片样片"));
  await proof();
  if (sheetBoundary) {
    await txt("此格式一次最多 300 张，请缩小范围后分批导出。").waitFor({state:"attached"});
    assert.ok(await role("导出 HTML 选片册").isDisabled());
    await click(role("编号联系表","tab"));
    await txt("此格式一次最多 1000 张，请缩小范围后分批导出。").waitFor({state:"attached"});
    assert.ok(await role("导出 JPEG 联系表").isDisabled());
    assert.equal(dataDirs().length, 0);
    await click(role("导入回单","tab"));
    const field = page.locator("#proof-picks");
    await fill(field, files.slice(0,1000).map((_,i)=>basename(photo(i))).join("\n"));
    await click(role("核对清单"));
    await click(role("选中匹配项 (1000)"));
    await page.getByRole("dialog").waitFor({state:"detached"});
    await proof();
    assert.equal(await page.getByLabel("导出范围").inputValue(), "selected");
    await click(role("编号联系表","tab"));
    await page.getByLabel("每页排版").selectOption("5",{force:true});
    await fill(page.getByLabel("保存位置",{exact:true}), dest);
    await click(role("导出 JPEG 联系表"));
    await txt("已导出 1000 张照片 · 34 个 JPEG 文件").waitFor({state:"attached",timeout:180000});
    assert.equal(dataDirs().length, 1);
    const output = dataDirs()[0], code = output.slice("ImageSelect-".length);
    const index = JSON.parse(readFileSync(join(root, "proofs", code + ".json"), "utf8"));
    assert.equal(index.length, 1000);
    assert.equal(new Set(index.map(item => item.key)).size, 1000);
    browser = await chromium.launch({headless:true});
    await checkSheet(join(dest,output));
    await click(role("导入回单","tab"));
    await fill(field, "IS-" + code + "\n0001, 1000, 1000, 1001");
    await click(role("核对清单"));
    await txt("匹配 2 项 · 重复 1 项 · 跳过 1 项").waitFor({state:"attached"});
    await click(role("选中匹配项 (2)"));
    await role("提取选中 (2)").waitFor({state:"attached"});
    files.forEach((file,i)=>assert.deepEqual(readFileSync(photo(i)),file));
    assert.deepEqual(readFileSync(paired),rawBytes);
    assert.equal(readdirSync(folder).filter(s=>s.endsWith(".xmp")).length, 0);
    assert.deepEqual(errors,[]);
    console.log("WebView2 sheet boundary passed",root,"1001 refused, 1000 indexed, 34 sheets decoded, first/last matched, duplicate and invalid number handled, 1002 source files intact");
    return;
  }
  await click(role("导入回单","tab"));
  await fill(page.locator("#proof-picks"), "Private-10.png");
  await click(role("核对清单"));
  await click(role("选中匹配项 (1)"));
  await page.getByRole("dialog").waitFor({state:"detached"});
  await page.keyboard.press("r");
  await proof();
  await fill(page.getByLabel("保存位置",{exact:true}), dest);
  await fill(page.getByLabel("标题",{exact:true}), "婚礼 & 人像 <预览>");
  await fill(page.getByLabel("限选张数",{exact:true}), "2");
  await fill(page.getByLabel("文字水印",{exact:true}), "PREVIEW");
  await click(role("导出 HTML 选片册"));
  await txt(`已导出 ${count} 张照片 · 1 个 HTML 文件`).waitFor({state:"attached",timeout:120000});
  assert.equal(dataDirs().length, 1);
  const album = dataDirs()[0], code = album.slice("ImageSelect-".length);
  const html = join(dest, album, "IS-" + code + ".html");
  const source = readFileSync(html, "utf8");
  assert.doesNotMatch(source, /Private-|客户选片样片|file:\/\/|data:image\/png/);
  const local = readFileSync(join(root, "proofs", code + ".json"), "utf8");
  assert.doesNotMatch(local, /Private-|jpg_path|客户选片样片/);
  assert.equal(JSON.parse(local).length, count);
  const receipt = await openOffline(html,code);
  await click(role("编号联系表","tab"));
  await page.getByLabel("每页排版").selectOption("3",{force:true});
  await click(role("导出 JPEG 联系表"));
  await txt(`已导出 ${count} 张照片 · ${sheetCount} 个 JPEG 文件`).waitFor({state:"attached", timeout:120000});
  const sheets = dataDirs().find(d => d !== album);
  await checkSheet(join(dest, sheets));
  await click(role("完成"));
  await proof();
  await click(role("导入回单","tab"));
  const field = page.locator("#proof-picks");
  await fill(field, receipt);
  await click(role("核对清单"));
  await txt("匹配 2 项 · 重复 0 项 · 跳过 0 项").waitFor({state:"attached"});
  const picked = await page.locator(".proof-hit").allTextContents();
  assert.equal(picked.length,2);
  await click(role("提取匹配项"));
  const chosen = join(root, "客户原片");
  await role("开始提取").waitFor({state:"attached"});
  const select = (name,value) => page.getByLabel(name, {exact:true}).selectOption(value, {force:true});
  assert.equal(await page.getByLabel("提取范围",{exact:true}).inputValue(), "selected");
  assert.equal(await page.getByLabel("操作方式",{exact:true}).inputValue(), "copy");
  await select("JPG + RAW 选项","raw_only");
  assert.ok(await role("开始提取").isDisabled());
  await select("JPG + RAW 选项","both");
  await fill(page.getByLabel("目标文件夹",{exact:true}),chosen);
  await click(role("开始提取"));
  await page.getByText(/提取完成.*图片 2 个/).first().waitFor({state:"attached"});
  const copied = readdirSync(chosen).sort();
  assert.deepEqual(copied,picked.map(s=>s.split("待审")[0]).sort());
  for(const name of copied) assert.deepEqual(readFileSync(join(chosen,name)), readFileSync(join(folder,name)));
  await select("操作方式","move");
  await click(role("关闭提取弹窗"));
  await click(role("提取选中 (2)"));
  assert.equal(await page.getByLabel("操作方式",{exact:true}).inputValue(), "copy");
  await click(role("关闭提取弹窗"));
  await proof();
  assert.equal(await page.getByLabel("导出范围").inputValue(), "selected");
  await click(role("导入回单","tab"));
  await fill(field,"Private-05.arw,Private-05.PNG");
  await click(role("核对清单"));
  await txt("匹配 1 项 · 重复 1 项 · 跳过 0 项").waitFor({state:"attached"});
  await click(role("提取匹配项"));
  const pairedOutput = join(root, "配对");
  await fill(page.getByLabel("目标文件夹",{exact:true}),pairedOutput);
  await click(role("开始提取"));
  await page.getByText(/提取完成.*图片 1 个.*RAW 1 个/).first().waitFor({state:"attached"});
  assert.deepEqual(readFileSync(join(pairedOutput,"Private-05.ARW")), rawBytes);
  assert.deepEqual(readFileSync(paired), rawBytes);
  assert.deepEqual(readFileSync(join(pairedOutput,"Private-05.png")), files[5]);
  await click(role("关闭提取弹窗"));
  await proof();
  await click(role("导入回单","tab"));
  await fill(field,"Private-01,Private-01.PNG,Private-03,not_found");
  await click(role("核对清单"));
  await txt("匹配 2 项 · 重复 1 项 · 跳过 1 项").waitFor({state:"attached"});
  await click(role("选中匹配项 (2)"));
  await page.getByRole("dialog").waitFor({state:"detached"});
  await page.keyboard.press("F3");
  await wait(1200);
  assert.deepEqual(readdirSync(folder).filter(s=>s.endsWith(".xmp")).sort(), ["Private-01.xmp","Private-03.xmp"]);
  files.forEach((file,i)=>assert.deepEqual(readFileSync(photo(i)), file));
  // Replace only our synthetic RAW after review. The real backend must block
  // a transfer even though the primary photo and RAW byte count still match.
  await proof();
  await click(role("导入回单","tab"));
  await fill(field, "Private-05.arw");
  await click(role("核对清单"));
  await role("提取匹配项").waitFor({state:"attached"});
  try {
    writeFileSync(paired, Buffer.alloc(rawBytes.length, 5));
    await click(role("提取匹配项"));
    await txt("素材已变更，请重新扫描目录").waitFor({state:"attached"});
    assert.equal(await role("开始提取").count(), 0);
  } finally {
    writeFileSync(paired, rawBytes);
  }
  assert.deepEqual(errors, []);
  console.log("WebView2 proof roundtrip passed", root, picked, count, "unchanged PNGs, album, TXT, JPEG x" + sheetCount, "selected copies x2, XMP x2, stale pair blocked");
}
async function runAdvanced() {
  const role = name => page.getByRole("button", {name, exact:true});
  const click = async loc => { await loc.waitFor({state:"attached"}); await loc.dispatchEvent("click"); };
  const dialog = page.getByRole("dialog");
  const pick = async side => {
    const loc = role("选 " + side);
    await loc.waitFor({state:"attached"});
    await page.waitForFunction(() => document.querySelectorAll(".duel-choices button:enabled").length===2);
    await click(loc);
  };
  const ready = () => page.waitForFunction(() => !!document.querySelector(".duel-actions button:enabled"));
  await click(page.getByText("客户选片样片",{exact:true}).first());
  await role("逐轮优选").waitFor({state:"attached"});
  const bridge = join(root, "mcp_bridge.json");
  assert.equal(JSON.parse(readFileSync(bridge,"utf8")).pid,proc.pid);
  const cli = spawn(exe, ["--mcp"], {windowsHide:true, stdio:["pipe","pipe","inherit"],
    env: {...process.env,IMAGE_SELECT_DATA_DIR:root,TEMP:root,TMP:root,TMPDIR:root}});
  const timeoutClient = setTimeout(()=>cli.kill(),90000);
  const out = createInterface({input:cli.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]();
  let seq=0;
  const call = async (name,args={},fail=false) => {
    assert.equal(JSON.parse(readFileSync(bridge,"utf8")).pid,proc.pid);
    cli.stdin.write(JSON.stringify({jsonrpc:"2.0",id:++seq,method:"tools/call",params:{name,arguments:args}})+"\n");
    const result=JSON.parse((await out.next()).value).result;
    assert.equal(result.isError,fail,JSON.stringify(result).slice(0,400));
    return fail ? result.content[0].text : JSON.parse(result.content[0].text);
  };
  const state = async () => {
    const live=(await call("get_app_state")).live_ui;
    assert.ok(live.connected,live.bridge_error);
    return live.state;
  };
  try {
    assert.equal((await state()).total_items,13);
    await click(role("组合筛选"));
    await click(role("待审配对"));
    await dialog.getByLabel("方案名称").fill("待审双文件",{force:true});
    await click(role("保存方案"));
    assert.match(await call("set_ui_view",{search_query:"missing"},true),/审图窗口/);
    await click(role("应用筛选"));
    await role("编辑组合筛选").waitFor({state:"attached"});
    const pairState = await state();
    assert.equal(pairState.filtered_items_count,1);
    assert.match(pairState.smart_filter,/RAW/);
    const invalid = await call("set_ui_view",{status_filter:"reject",active_id:pairState.selected_id},true);
    assert.match(invalid,/筛选结果/);
    assert.equal((await state()).status_filter,"all");
    assert.equal((await call("set_ui_view",{search_query:"private"})).snapshot.filtered_items_count,1);
    await call("set_ui_view",{search_query:""});
    await click(role("清除组合筛选"));
    await click(role("全选"));
    const ids = (await state()).selected_ids;
    assert.equal(ids.length,13);
    const selected = [ids[0],ids[1],ids[2],ids[3],ids[4]];
    await call("set_ui_view",{selected_ids:[...selected,selected[0]]});
    assert.deepEqual((await state()).selected_ids,selected);
    await click(role("逐轮优选"));
    await pick("A");
    await pick("B");
    await click(role("撤回上一步"));
    await pick("A");
    await click(role("退出对比优选"));
    await click(role("放弃并退出"));
    assert.equal((await state()).pending_count,13);
    await click(role("逐轮优选"));
    await pick("A");
    await pick("B");
    await pick("A");
    await pick("B");
    await ready();
    await click(role("保留优选，其余标去除…"));
    await click(role("确认标记"));
    await dialog.waitFor({state:"detached"});
    const result=await state();
    assert.deepEqual(result.selected_ids,[selected[4]]);
    assert.deepEqual([result.kept_count,result.rejected_count,result.pending_count],[1,4,8]);
    await call("undo_last_ui_action");
    assert.equal((await state()).pending_count,13);
    await call("undo_last_ui_action",{direction:"redo"});
    assert.equal((await state()).rejected_count,4);
    await call("undo_last_ui_action");
    await call("set_ui_view",{selected_ids:[ids[10],ids[11]]});
    await click(role("逐轮优选"));
    await click(role("滑动"));
    await pick("A");
    await ready();
    await click(role("仅选中优选"));
    await dialog.waitFor({state:"detached"});
    assert.equal((await state()).pending_count,13);
    await call("set_ui_view",{selected_ids:ids.slice(0,2)});
    await click(role("逐轮优选"));
    await pick("A");
    await ready();
    await click(role("标记优选为保留"));
    await dialog.waitFor({state:"detached"});
    assert.equal((await state()).kept_count,1);
    assert.equal((await state()).rejected_count,0);
    await call("undo_last_ui_action");
    await call("set_ui_view",{selected_ids:[ids[1],pairState.selected_id]});
    await click(role("逐轮优选"));
    await pick("A");
    await ready();
    const changed = Buffer.from(rawBytes);
    changed[433_111] ^= 1;
    writeFileSync(paired,changed);
    await click(role("标记优选为保留"));
    await dialog.getByRole("alert").waitFor({state:"attached"});
    assert.equal((await state()).pending_count,13);
    files.forEach((original,i)=>assert.deepEqual(readFileSync(photo(i)),original));
    assert.deepEqual(errors,[]);
    console.log("WebView2 advanced passed",seq,"isolated MCP calls, paired selection/filter, 5 photos, abort, 3 actions, undo/redo, stale RAW rejected, 13 PNGs identical");
  } finally {
    clearTimeout(timeoutClient);
    cli.stdin.end();
    if (cli.exitCode===null) cli.kill();
  }
}
try {
  await connect();
  if (process.argv.includes("--advanced")) await runAdvanced();
  else await runProof();
} catch(err) {
  if(page) console.log((await page.locator("body").innerText().catch(()=>"")).slice(-1300));
  console.log(root,errors);
  throw err;
} finally {
  clearTimeout(timeout);
  if(browser) await browser.close().catch(()=>{});
  if(app) await app.close().catch(()=>{});
  if(proc.exitCode===null) proc.kill();
}
