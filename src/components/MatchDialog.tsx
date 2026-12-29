import { useEffect, useMemo, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import {
  Check, ChevronLeft, ChevronRight, Columns2, CopyCheck, Image as ImageIcon,
  Loader2, ScanSearch, Search,
} from "lucide-react";
import type { MediaItem } from "../types";
import { currentMatches, matchGroups, matchScope, mediaTarget, type MatchContext, type MatchReport } from "../utils/matches";
import { getItemExtInfo } from "../utils/viewPrefs";
import { MediaThumb } from "./MediaThumb";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import { SegmentedControl } from "./SegmentedControl";

interface MatchDialogProps {
  context: MatchContext;
  visible: boolean;
  available: MediaItem[];
  session: number;
  onClose: () => void;
  onUse: (ids: string[], action: "select" | "compare" | "pairs") => void;
}

interface Progress { current: number; total: number }
const PAGE_SIZE = 8;
let sequence = 0;

function Pager({ index, total, unit, change }: {
  index: number; total: number; unit: string; change: (index: number) => void;
}) {
  return (
    <div className="inline-flex items-center gap-1 text-[12.5px] tabular-nums">
      <CdsButton variant="ghost" size="iconSm" aria-label={"上一" + unit} disabled={index <= 0}
        onClick={() => change(index - 1)} icon={<ChevronLeft size={15} />} />
      {index + 1} / {total} {unit}
      <CdsButton variant="ghost" size="iconSm" aria-label={"下一" + unit} disabled={index >= total - 1}
        onClick={() => change(index + 1)} icon={<ChevronRight size={15} />} />
    </div>
  );
}

export function MatchDialog({ context, visible, available, session, onClose, onUse }: MatchDialogProps) {
  const [mode, setMode] = useState<"exact" | "similar">("exact");
  const [selectedOnly, setSelectedOnly] = useState(false);
  const [minimum, setMinimum] = useState(90);
  const [report, setReport] = useState<MatchReport | null>(null);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [message, setMessage] = useState("");
  const [index, setIndex] = useState(0);
  const [page, setPage] = useState(0);
  const [picked, setPicked] = useState<string[] | null>(null);
  const task = useRef<string | null>(null);
  const similar = mode === "similar";
  const { candidates, reference } = useMemo(
    () => matchScope(context, selectedOnly, similar), [context, selectedOnly, similar]);
  const byId = useMemo(() => new Map(available.map(item => [item.id, item])), [available]);
  const groups = useMemo(() => matchGroups(report, similar, minimum), [report, similar, minimum]);
  const group = groups[index];
  const allIds = useMemo(() => group?.map(hit => hit.id) ?? [], [group]);
  const valid = useMemo(() => visible && currentMatches(context, session, available, allIds),
    [visible, context, session, available, allIds]);
  const chosen = picked ?? allIds.slice(0, 4);
  const pageCount = Math.ceil(allIds.length / PAGE_SIZE);
  const busy = progress !== null;

  useEffect(() => () => {
    const taskId = task.current;
    task.current = null;
    if (taskId) void invoke("cancel_media_matches", { taskId }).catch(() => {});
  }, []);

  function selectGroup(i: number) {
    setIndex(i);
    setPage(0);
    setPicked(null);
  }

  function reset() {
    setReport(null);
    setMessage("");
    selectGroup(0);
  }

  function cancel() {
    const taskId = task.current;
    if (!taskId) return;
    task.current = null;
    setProgress(null);
    setMessage("已取消，本次结果已丢弃。");
    void invoke("cancel_media_matches", { taskId }).catch(() => {
      if (!task.current) setMessage("未能停止后台查找，结果将被忽略。");
    });
  }

  async function run() {
    if (task.current || candidates.length < 2) return;
    reset();
    const taskId = "match-" + Date.now() + "-" + ++sequence;
    task.current = taskId;
    setProgress({ current: 0, total: candidates.length });
    try {
      const onProgress = new Channel<Progress>();
      onProgress.onmessage = step => {
        if (task.current === taskId) setProgress(step);
      };
      const result = await invoke<MatchReport>("find_media_matches", {
        items: candidates.map(mediaTarget),
        taskId, referenceId: similar ? reference.id : null, onProgress,
      });
      if (task.current === taskId) setReport(result);
    } catch (err) {
      if (task.current === taskId) setMessage(String(err));
    } finally {
      if (task.current === taskId) {
        task.current = null;
        setProgress(null);
      }
    }
  }

  if (!visible) return null;

  return (
    <CdsDialog titleId="matches-title" size="lg" title="查重与相似图"
      subtitle="仅在本机查找，结果可选中或送入对比。不会自动改标记或删除文件。"
      icon={<ScanSearch size={19} />} onClose={() => { cancel(); onClose(); }} closeLabel="关闭查找"
      footer={
        <>
          <div role="status" className="text-[12.5px] text-[var(--cds-text-muted)] tabular-nums">
            {progress ? "检查中 " + progress.current + " / " + progress.total :
              report ? "已检查 " + report.checked + " 项 · 跳过 " + report.skipped + " 项" :
              "范围内共 " + candidates.length + (similar ? " 张照片" : " 项素材")}
          </div>
          <div className="flex items-center gap-2">
            {busy ? <CdsButton variant="secondary" onClick={cancel}>取消查找</CdsButton> :
              <CdsButton variant={report ? "ghost" : "primary"} disabled={candidates.length < 2}
                onClick={run} icon={<Search size={15} />}>{report ? "重新查找" : "开始查找"}</CdsButton>}
            {group && <>
              <CdsButton variant="secondary" disabled={!valid}
                onClick={() => onUse(allIds, "select")}>选中整组 ({group.length})</CdsButton>
              {similar && group.length > 2 && (
                <CdsButton variant="secondary" disabled={!valid} title="固定参考图，用左右键逐张查看所有相似候选"
                  onClick={() => onUse(allIds, "pairs")}>逐张对照</CdsButton>
              )}
              <CdsButton variant="primary" disabled={!valid || chosen.length < 2}
                icon={<Columns2 size={15} />} onClick={() => onUse(chosen, "compare")}>
                并排对比 ({chosen.length})
              </CdsButton>
            </>}
          </div>
        </>
      }
    >
      <div className="space-y-4">
        <div className="flex items-center justify-between gap-3">
          <SegmentedControl<"exact" | "similar"> ariaLabel="查找方式" className="w-[312px]" value={mode}
            onChange={next => { if (!busy && next !== mode) { reset(); setMode(next); } }}
            tabs={[
              { id: "exact", label: "精确查重", icon: <CopyCheck size={15} /> },
              { id: "similar", label: "以图找相似", icon: <ImageIcon size={15} /> },
            ]} />
          <select aria-label="查找范围" disabled={busy} value={selectedOnly ? "selected" : "filtered"}
            onChange={e => { reset(); setSelectedOnly(e.target.value === "selected"); }}
            className="rounded-lg h-8 px-2 bg-[var(--cds-surface-1)] text-[13px]">
            <option value="filtered">当前筛选 ({context.items.length})</option>
            <option value="selected" disabled={context.selected.length < 2}>仅多选项 ({context.selected.length})</option>
          </select>
        </div>

        <div className="bg-[var(--cds-surface-1)] rounded-xl p-3.5 text-[13px] text-[var(--cds-text-secondary)]">
          {similar && reference ? (
            <div className="flex items-center gap-4">
              <div className="w-20 h-16 overflow-hidden rounded-lg shrink-0"><MediaThumb item={reference} /></div>
              <div className="flex-1 min-w-0 space-y-1">
                <div className="flex gap-4 items-center justify-between">
                  <strong className="truncate" title={reference.dir_path}>参考图 · {reference.base_name}</strong>
                  <label className="flex items-center gap-2 tabular-nums shrink-0">
                    最低相似度 <input type="range" min="70" max="100" value={minimum} aria-label="最低相似度"
                      onChange={e => { selectGroup(0); setMinimum(Number(e.target.value)); }} /> {minimum}%
                  </label>
                </div>
                <p className="text-[12.5px] leading-relaxed">
                  比较预览图的构图和色彩，跳过视频。100% 也可能是不同文件。调节阈值无需重扫。
                </p>
              </div>
            </div>
          ) : similar ? "范围中没有照片，请更改查找范围。" :
            "逐字节核对照片和视频。成对素材的照片与 RAW 都相同才会归为一组。XMP 与审片标记不参与比较，请单独核对。"}
        </div>
        {candidates.length < 2 && <p>至少需要两{similar ? "张照片" : "项素材"}，请扩大查找范围。</p>}
        {message && <p role="alert" className="break-all">{message}</p>}
        {progress && <div className="flex items-center gap-3">
          <Loader2 size={17} className="animate-spin" />
          <progress className="h-2 w-full" max={progress.total} value={progress.current} />
        </div>}
        {report && report.skipped > 0 && <details className="text-[12.5px] text-[var(--cds-text-secondary)]">
          <summary className="cursor-pointer">有 {report.skipped} 项无法检查，查看原因（最多显示 5 项）</summary>
          {report.errors.map((error, i) => <div key={i} className="break-all mt-1">{error}</div>)}
        </details>}
        {report && !groups.length && <p className="text-center py-5">
          {report.checked < 2 ? "可检查的素材不足两项。" : similar ? "未找到符合阈值的照片，可调低相似度。" : "未发现完全相同的素材。"}
        </p>}

        {group && (
          <div className="space-y-2">
            <div className="flex items-center gap-2 text-[13px]">
              <strong>{similar ? "相似照片 " + (group.length - 1) + " 张" : "重复素材 " + group.length + " 项"}</strong>
              {groups.length > 1 && <Pager index={index} total={groups.length} unit="组" change={selectGroup} />}
              <span className="ml-auto text-[12px] text-[var(--cds-text-muted)]">点选 2–4 项对比</span>
              <CdsButton size="xs" variant="ghost" onClick={() => setPicked([])}>清空勾选</CdsButton>
              {pageCount > 1 && <Pager index={page} total={pageCount} unit="页" change={setPage} />}
            </div>
            {!valid && <p role="alert">素材或筛选范围已变更，请关闭此窗口重新查找。</p>}
            <div className="grid grid-cols-4 gap-2.5">
              {group.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE).map(hit => {
                const item = byId.get(hit.id);
                if (!item) return null;
                const checked = chosen.includes(hit.id);
                const isReference = similar && hit.id === reference.id;
                const size = item.file_size < 1048576
                  ? Math.ceil(item.file_size / 1024) + " KB"
                  : (item.file_size / 1048576).toFixed(1) + " MB";
                return (
                  <button type="button" key={hit.id} aria-pressed={checked}
                    disabled={!checked && chosen.length >= 4}
                    onClick={() => setPicked(checked ? chosen.filter(id => id !== hit.id) : [...chosen, hit.id])}
                    title={[item.jpg_path, item.raw_path, item.video_path].filter(Boolean).join("\n")}
                    className={"min-w-0 rounded-xl overflow-hidden text-left bg-[var(--cds-surface-1)] cursor-pointer " +
                      (checked ? "ring-2 ring-[var(--cds-fill-accent)]" : "disabled:cursor-default")}>
                    <div className="h-[100px] relative overflow-hidden">
                      <MediaThumb item={item} />
                      {checked && <span className="absolute top-2 right-2 rounded-full p-1 text-white bg-[var(--cds-fill-accent)]">
                        <Check size={12} strokeWidth={3} /></span>}
                      {similar && <span className="absolute top-2 left-2 py-0.5 px-2 bg-black/70 rounded-full text-white text-[11.5px]">
                        {isReference ? "参考图" : hit.score + "%"}
                      </span>}
                    </div>
                    <div className="p-2 text-[12px] leading-relaxed">
                      <div className="flex gap-1 items-center">
                        <strong className="truncate">{item.base_name}</strong>
                        <span className="ml-auto shrink-0 text-[11px]">{item.status === "keep" ? "已保留" :
                          item.status === "reject" ? "已去除" : "待审"}{item.rating > 0 ? " · " + item.rating + "★" : ""}</span>
                      </div>
                      <div className="text-[var(--cds-text-muted)] truncate">{getItemExtInfo(item).label} · {size}</div>
                      <div className="text-[var(--cds-text-secondary)] truncate" dir="rtl">
                        <bdi>{item.dir_path}</bdi>
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </CdsDialog>
  );
}
