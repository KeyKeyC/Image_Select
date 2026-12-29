import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  BookOpen, Check, ChevronLeft, ChevronRight, Copy, FileText, FolderOpen,
  GalleryHorizontalEnd, Grid2X2, Import, Loader2, Upload,
} from "lucide-react";
import type { MediaItem } from "../types";
import { currentMatches, mediaTarget, type MatchContext } from "../utils/matches";
import {
  fileName, MAX_ALBUM, MAX_INPUT, MAX_SHEETS, parseProofInput, proofItems, quotedNames, resolveProof,
  type ProofIndexEntry, type ProofResult, type ProofScope, type ProofStyle,
} from "../utils/proofs";
import { exportProof, pageCapacity, type ExportResult, type ExportStep } from "../utils/renderProof";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import { MediaThumb } from "./MediaThumb";
import { SegmentedControl } from "./SegmentedControl";
import "./ProofDialog.css";

interface Props {
  context: MatchContext;
  library: MediaItem[];
  available: MediaItem[];
  session: number;
  onClose: () => void;
  onUse: (ids: string[], extract: boolean) => void;
}

type Tab = "album" | "sheet" | "import";
type Result = ProofResult & { code: string | null };
const defaultTitle = "选片预览";
const errorText = (err: unknown) => err instanceof Error ? err.message : String(err);

function MiniProof({ items, style }: { items: MediaItem[]; style: ProofStyle }) {
  const columns = style.format === "album" ? 3 : style.columns;
  return (
    <div className="proof-sample" data-dark={style.dark}>
      <div className="proof-kicker">PHOTO PROOFS　/　样式预览</div>
      <h3>{style.title}</h3>
      <div className="proof-sample-grid" style={{ gridTemplateColumns: "repeat(" + columns + ", minmax(0, 1fr))" }}>
        {items.slice(0, columns * (columns === 3 ? 2 : 3)).map((item, i) =>
          <div key={item.id} className="min-w-0">
            <div className="proof-mini-photo">
              <MediaThumb item={item} />
              {style.watermark && <span>{style.watermark}</span>}
            </div>
            <div className="proof-mini-label">
              <b>{String(i + 1).padStart(4, "0")}</b>
              {style.names && <span className="truncate">{fileName(item)}</span>}
              {style.format === "album" && <span className="ml-auto">♡</span>}
            </div>
          </div>
        )}
      </div>
      {!items.length && <p className="my-8 text-center">当前范围没有照片</p>}
    </div>
  );
}

function PickResults({ result }: { result: Result }) {
  const [page, setPage] = useState(0);
  const total = Math.ceil(result.matched.length / 6);
  const kept = result.matched.filter(row => row.item.status === "keep").length;
  const rejected = result.matched.filter(row => row.item.status === "reject").length;
  return (
    <div className="space-y-2.5">
      <div className="flex items-center justify-between gap-2">
        <strong className="tabular-nums">
          匹配 {result.matched.length} 项 · 重复 {result.duplicates} 项 · 跳过 {result.issues.length} 项
        </strong>
        {total > 1 && <div className="flex items-center tabular-nums gap-1">
          <CdsButton variant="ghost" size="iconSm" aria-label="上一页匹配" disabled={!page}
            icon={<ChevronLeft size={14} />} onClick={() => setPage(page - 1)} />
          {page + 1} / {total}
          <CdsButton variant="ghost" size="iconSm" aria-label="下一页匹配" disabled={page + 1 === total}
            icon={<ChevronRight size={14} />} onClick={() => setPage(page + 1)} />
        </div>}
      </div>
      {result.matched.length > 0 && <>
        <div className="proof-note">
          已保留 {kept} · 待审 {result.matched.length - kept - rejected} ·
          <span className={rejected ? "text-[var(--cds-status-reject)]" : ""}> 已去除 {rejected}</span>
        </div>
        <div className="grid grid-cols-3 gap-2">
          {result.matched.slice(page * 6, page * 6 + 6).map(({ item, value }) =>
            <div className="proof-hit" key={item.id} title={item.dir_path + " · " + value}>
              <div className="w-12 h-11 rounded-md overflow-hidden shrink-0"><MediaThumb item={item} /></div>
              <div className="min-w-0">
                <div className="truncate text-[12.5px] font-medium">{fileName(item)}</div>
                <div className="proof-note truncate">
                  {item.status === "keep" ? "保留" : item.status === "reject" ? "去除" : "待审"} · {value}
                </div>
              </div>
            </div>)}
        </div>
      </>}
      {result.issues.length > 0 && <details open className="proof-issues">
        <summary>未选入 {result.issues.length} 项。重名时可填文件夹名和完整文件名。</summary>
        <div className="mt-1 max-h-24 overflow-y-auto select-text break-all">
          {result.issues.slice(0, 100).map((row, i) => <div key={i}>{row.reason}　{row.value}</div>)}
          {result.issues.length > 100 && <div>仅显示前 100 项，可分批核对。</div>}
        </div>
      </details>}
    </div>
  );
}

export function ProofDialog({ context, library, available, session, onClose, onUse }: Props) {
  const [tab, setTab] = useState<Tab>("album");
  const [scope, setScope] = useState<ProofScope>(context.selected.length > 1 ? "selected" :
    context.items.some(i => i.status === "keep" && i.media_type === "image") ? "kept" : "filtered");
  const [names, setNames] = useState(false);
  const [title, setTitle] = useState("");
  const [watermark, setWatermark] = useState("");
  const [dark, setDark] = useState(true);
  const [columns, setColumns] = useState<ProofStyle["columns"]>(4);
  const [quota, setQuota] = useState("");
  const [destination, setDestination] = useState("");
  const [text, setText] = useState("");
  const [result, setResult] = useState<Result | null>(null);
  const [receipt, setReceipt] = useState<ExportResult | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<ExportStep | null>(null);
  const job = useRef<AbortController | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const latest = useRef({ library, available, session, onUse });
  latest.current = { library, available, session, onUse };

  const { photos, videos, rejected } = useMemo(
    () => proofItems(context.items, context.selected, scope), [context, scope]);
  const style: ProofStyle = {
    title: title.trim() || defaultTitle, watermark: watermark.trim(), dark, names, columns,
    quota: Number(quota), format: tab === "sheet" ? "sheet" : "album",
  };
  const limit = tab === "sheet" ? MAX_SHEETS : MAX_ALBUM;
  const badQuota = tab === "album" && quota !== "" &&
    (!/^\d+$/.test(quota) || Number(quota) < 1 || Number(quota) > photos.length);
  const ids = useMemo(() => (result ? result.matched.map(m => m.item) : photos).map(i => i.id), [result, photos]);
  const valid = useMemo(() => !ids.length || currentMatches(context, session, available, ids),
    [context, session, available, ids]);
  const ready = valid && !busy && photos.length > 0 && photos.length <= limit && !badQuota;
  const message = !valid ? "目录或筛选已变更，请关闭后重新打开。" : error;

  useEffect(() => () => job.current?.abort(), []);
  function resetFeedback() { setError(""); setNotice(""); }
  function switchTab(next: Tab) {
    if (busy || next === tab) return;
    resetFeedback();
    setReceipt(null);
    setResult(null);
    setTab(next);
  }
  function updateInput(value: string) {
    setText(value);
    setResult(null);
    resetFeedback();
  }
  function assertCurrent() {
    const now = latest.current;
    if (!currentMatches(context, now.session, now.available, ids)) {
      throw new Error("目录或筛选已变更，请关闭后重新打开。");
    }
  }
  async function run(task: (signal: AbortSignal) => Promise<void>) {
    if (job.current) return;
    const controller = new AbortController();
    job.current = controller;
    setBusy(true);
    resetFeedback();
    try {
      await task(controller.signal);
    } catch (err) {
      if (controller.signal.aborted) setNotice("已取消，本次未导出文件。");
      else setError(errorText(err));
    } finally {
      if (job.current === controller) {
        job.current = null;
        setStep(null);
        setBusy(false);
      }
    }
  }
  function start() {
    if (!ready) return;
    void run(async signal => {
      const dest = destination.trim() || await invoke<string | null>("pick_folder", { title: "选择选片册的保存位置" });
      if (!dest) return;
      setDestination(dest);
      signal.throwIfAborted();
      assertCurrent();
      setStep({ done: 0, committing: false });
      const delivery = await exportProof(dest, photos, style, signal, setStep);
      if (!signal.aborted) setReceipt(delivery);
    });
  }
  function match() {
    void run(async signal => {
      const input = parseProofInput(text);
      const index = input.code ? await invoke<ProofIndexEntry[]>("proof_receipt", { code: input.code }) : undefined;
      signal.throwIfAborted();
      const now = latest.current;
      const resolved = resolveProof(input, now.library, now.available, index);
      setResult({ ...resolved, code: input.code });
    });
  }
  function select(extract: boolean) {
    if (!result || !ids.length || !valid) return;
    void run(async signal => {
      assertCurrent();
      await invoke("verify_proof_selection", {
        code: result.code, targets: result.matched.map(hit => mediaTarget(hit.item)),
        positions: result.code ? result.matched.map(hit => hit.position) : [],
      });
      signal.throwIfAborted();
      assertCurrent();
      latest.current.onUse(ids, extract);
    });
  }

  const scopeLabel = scope === "kept" ? "筛选内已保留" : scope === "selected" ? "当前选中" : "当前筛选";
  const total = photos.length;
  return (
    <CdsDialog titleId="proof-title" size="lg" title="选片册与回单" icon={<BookOpen size={19} />}
      subtitle="本地生成样片，按回单选中原片。不会上传照片或自动改标记。"
      preventClose={busy} onClose={onClose} closeLabel="关闭选片册" bodyClassName="!py-4"
      footer={<>
        <div className="proof-note tabular-nums min-w-0" role="status">
          {step ? step.committing ? "正在复核并保存…" : "正在排版 " + step.done + " / " + total :
            notice || (receipt ? "册号 IS-" + receipt.code : tab === "import" ?
              "只选中当前筛选内的唯一匹配项" : scopeLabel + " · " + total + " 张照片" +
              (tab === "sheet" ? " · " + Math.ceil(total / pageCapacity(style)) + " 页" : ""))}
        </div>
        <div className="flex items-center gap-2 shrink-0">
          {step ? <CdsButton variant="secondary" disabled={step.committing}
            onClick={() => job.current?.abort()}>取消导出</CdsButton> :
            receipt ? <>
              <CdsButton variant="secondary" onClick={() => { setReceipt(null); resetFeedback(); }}>再导一份</CdsButton>
              <CdsButton variant="primary" onClick={onClose}>完成</CdsButton>
            </> : tab === "import" ? <>
              {result && <CdsButton variant="ghost" disabled={busy} onClick={() => { setResult(null); resetFeedback(); }}>
                编辑清单</CdsButton>}
              {result ? <>
                <CdsButton variant="secondary" disabled={!ids.length || !valid || busy} onClick={() => select(true)}
                  icon={<FolderOpen size={15} />}>提取匹配项</CdsButton>
                <CdsButton variant="primary" disabled={!ids.length || !valid || busy} onClick={() => select(false)}
                  icon={<Check size={15} />}>选中匹配项 ({ids.length})</CdsButton>
              </> :
                <CdsButton variant="primary" disabled={!text.trim() || busy} onClick={match}
                  icon={<Import size={15} />}>核对清单</CdsButton>}
            </> : <>
              <CdsButton variant="ghost" disabled={!total || busy || !valid}
                onClick={() => void run(async () => {
                  await navigator.clipboard.writeText(quotedNames(photos));
                  setNotice("已复制 " + total + " 个文件名");
                })} icon={<Copy size={14} />}>复制文件名</CdsButton>
              <CdsButton variant="primary" disabled={!ready} onClick={start} icon={<FolderOpen size={15} />}>
                {tab === "album" ? "导出 HTML 选片册" : "导出 JPEG 联系表"}
              </CdsButton>
            </>}
        </div>
      </>}
    >
      <div className="proof-dialog space-y-4">
        <SegmentedControl<Tab> ariaLabel="选片工具" value={tab} onChange={switchTab} tabs={[
          { id: "album", label: "离线选片册", icon: <GalleryHorizontalEnd size={15} /> },
          { id: "sheet", label: "编号联系表", icon: <Grid2X2 size={15} /> },
          { id: "import", label: "导入回单", icon: <FileText size={15} /> },
        ]} />
        {message && <div role="alert" className="proof-alert">{message}</div>}
        {receipt ? <div className="proof-done">
          <div className="proof-check"><Check size={24} /></div>
          <h3>已导出 {receipt.count} 张照片 · {receipt.files} 个{receipt.format === "album" ? " HTML" : " JPEG"} 文件</h3>
          <p>{receipt.format === "album" ? "将 HTML 文件发给客户，用浏览器打开并生成回单。" :
            "将编号联系表发给客户，请对方回复册号和照片编号。"}</p>
          <p>收到回单后，在本机打开原目录，点「导入回单」核对。</p>
          <div className="proof-path select-text">{receipt.path}　·　{Math.ceil(receipt.bytes / 1024).toLocaleString()} KB</div>
          <CdsButton variant="secondary" icon={<FolderOpen size={15} />}
            onClick={() => void invoke("reveal_in_explorer", { path: receipt.path }).catch(err => setError(errorText(err)))}>
            定位导出文件
          </CdsButton>
        </div> : tab === "import" ? result ? <PickResults result={result} /> :
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor="proof-picks" className="font-medium">粘贴选片回单或文件名清单</label>
              <input ref={picker} hidden type="file" accept=".txt,.csv,text/plain,text/csv" aria-label="回单文件"
                onChange={e => {
                  const file = e.currentTarget.files?.[0];
                  e.currentTarget.value = "";
                  if (file) void run(async signal => {
                    if (file.size > MAX_INPUT) throw new Error("请分批导入 512 KB 以内的文本。");
                    const data = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
                    signal.throwIfAborted();
                    updateInput(data);
                  });
                }} />
              <CdsButton variant="secondary" size="sm" disabled={busy} onClick={() => picker.current?.click()}
                icon={<Upload size={14} />}>打开 TXT / CSV</CdsButton>
            </div>
            <textarea id="proof-picks" disabled={busy} rows={6} className="proof-input w-full resize-y select-text"
              value={text} onChange={e => updateInput(e.target.value)}
              placeholder={"IS-A12B34C56D\n0001, 0008, 0012\n\n或粘贴文件名，如 IMG_0823.JPG、IMG_0824"} />
            <p className="proof-note">按编号核对时保留册号。按文件名核对时，可省略扩展名，用换行、逗号或分号分隔。含逗号的文件名请加双引号。</p>
            <p className="proof-note">同名文件可写成「文件夹名/文件名」。支持 UTF-8 文本和单列 CSV，JPG + RAW 只选一次。</p>
          </div> :
          <div className="proof-layout">
            <div className="min-w-0 space-y-2.5">
              <MiniProof items={photos} style={style} />
              <p className="proof-note">{tab === "album" ?
                "单个 HTML，预览长边最多 1280 像素。客户可放大、勾选并保存回单。" :
                "宽 2160 像素的 JPEG，按顺序连续编号，适合发消息或打印。"}</p>
              {!!(videos || rejected) && <p className="proof-note">
                {videos > 0 && "跳过 " + videos + " 个视频。"}
                {rejected > 0 && <span className="text-[var(--cds-status-reject)]">含 {rejected} 张已去除照片，请核对范围。</span>}
              </p>}
              {total > limit && <p className="proof-alert">此格式一次最多 {limit} 张，请缩小范围后分批导出。</p>}
            </div>
            <fieldset disabled={busy} className="min-w-0 space-y-3">
              <label className="proof-field">导出范围
                <select className="proof-input" value={scope} onChange={e => { setScope(e.target.value as ProofScope); resetFeedback(); }}>
                  <option value="kept">筛选内已保留</option>
                  <option value="selected" disabled={!context.selected.length}>当前选中</option>
                  <option value="filtered">当前筛选全部</option>
                </select>
              </label>
              <label className="proof-field">标题
                <input className="proof-input" maxLength={60} value={title} placeholder={defaultTitle}
                  onChange={e => setTitle(e.target.value)} />
              </label>
              <label className="proof-field">文字水印
                <input className="proof-input" maxLength={32} value={watermark} placeholder="可选，写入预览图"
                  onChange={e => setWatermark(e.target.value)} />
              </label>
              {tab === "album" ? <label className="proof-field">限选张数
                <input type="number" min={1} max={total || 1} value={quota} aria-invalid={badQuota} className="proof-input"
                  placeholder="留空不限" onChange={e => setQuota(e.target.value)} />
              </label> : <label className="proof-field">每页排版
                <select className="proof-input" value={columns} onChange={e => setColumns(Number(e.target.value) as ProofStyle["columns"])}>
                  <option value="3">3 × 4　每页 12 张</option>
                  <option value="4">4 × 5　每页 20 张</option>
                  <option value="5">5 × 6　每页 30 张</option>
                </select>
              </label>}
              {badQuota && <p className="proof-alert">请输入 1 至 {total} 的整数或留空。</p>}
              <div className="flex items-center justify-between gap-2">
                <label className="inline-flex items-center gap-2"><input type="checkbox" checked={dark}
                  onChange={e => setDark(e.target.checked)} /> 深色背景</label>
                <label className="inline-flex items-center gap-2"><input type="checkbox" checked={names}
                  onChange={e => setNames(e.target.checked)} /> 显示文件名</label>
              </div>
              <div className="proof-field">
                <label htmlFor="proof-dest">保存位置</label>
                <div className="flex items-center gap-1.5">
                  <input id="proof-dest" className="proof-input flex-1" placeholder="导出时选择或粘贴目录"
                    value={destination} title={destination} onChange={e => setDestination(e.target.value)} />
                  <CdsButton size="iconSm" variant="secondary" aria-label="选择保存位置" icon={<FolderOpen size={15} />}
                    onClick={() => void run(async () => {
                      const dir = await invoke<string | null>("pick_folder", { title: "选择选片册的保存位置" });
                      if (dir) setDestination(dir);
                    })} />
                </div>
              </div>
              <div className="proof-note rounded-lg bg-[var(--cds-alpha-1)] p-2.5">
                导出到新文件夹，不附原图、路径和拍摄信息。编号索引仅保存在本机。
              </div>
            </fieldset>
          </div>}
        {busy && <div className="flex items-center gap-2 proof-note">
          <Loader2 className="animate-spin" size={14} />
          {step ? <progress className="flex-1 h-1.5" value={step.done} max={total} /> : "正在处理…"}
        </div>}
      </div>
    </CdsDialog>
  );
}
