import { useEffect, useMemo, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Camera,
  Check,
  Copy,
  FileCode2,
  FolderSearch,
  Layers,
  Plus,
  RotateCcw,
  Tag as TagIcon,
  X,
} from "lucide-react";
import type { HistogramData, MediaDetails, MediaItem, MediaStatus } from "../types";
import { ToggleSwitch } from "./ToggleSwitch";

interface InspectorPanelProps {
  item: MediaItem | null;
  selectedItems: MediaItem[];
  tagInputRef: RefObject<HTMLInputElement | null>;
  suggestedTags: string[];
  xmpSyncEnabled: boolean;
  onToggleXmpSync: (val: boolean) => void;
  onSetStatus: (ids: string[], status: MediaStatus) => void;
  onAddTag: (ids: string[], tag: string) => void;
  onRemoveTag: (id: string, tag: string) => void;
  onChangeDescription: (id: string, description: string) => void;
  onRevealFile: (path: string) => void;
  onCopyFiles: (items: MediaItem[]) => void;
  onClearSelection: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function buildAreaPath(bins: number[]): string {
  if (bins.length === 0) return "";
  const w = 240;
  const h = 56;
  const step = w / (bins.length - 1);
  const pts = bins.map((v, i) => `${(i * step).toFixed(1)},${(h - (v / 100) * h).toFixed(1)}`);
  return `M0,${h} L${pts.join(" L")} L${w},${h} Z`;
}

function HistogramChart({ data }: { data: HistogramData }) {
  return (
    <div className="rounded-xl bg-[var(--cds-surface-canvas)] border border-[var(--cds-alpha-2)] p-2">
      <svg
        viewBox="0 0 240 56"
        className="w-full h-14 block overflow-visible"
        preserveAspectRatio="none"
        aria-label="亮度与RGB直方图"
      >
        <path d={buildAreaPath(data.r)} fill="rgba(239,68,68,0.28)" />
        <path d={buildAreaPath(data.g)} fill="rgba(34,197,94,0.26)" />
        <path d={buildAreaPath(data.b)} fill="rgba(59,130,246,0.28)" />
        <path
          d={buildAreaPath(data.luma)}
          fill="rgba(255,255,255,0.16)"
          stroke="rgba(255,255,255,0.45)"
          strokeWidth="1"
        />
      </svg>
    </div>
  );
}

export function InspectorPanel({
  item,
  selectedItems,
  tagInputRef,
  suggestedTags,
  xmpSyncEnabled,
  onToggleXmpSync,
  onSetStatus,
  onAddTag,
  onRemoveTag,
  onChangeDescription,
  onRevealFile,
  onCopyFiles,
  onClearSelection,
}: InspectorPanelProps) {
  const [tagDraft, setTagDraft] = useState("");
  const [details, setDetails] = useState<MediaDetails | null>(null);
  const isBatch = selectedItems.length > 1;

  const targetIds = useMemo(
    () =>
      isBatch
        ? selectedItems.map((i) => i.id)
        : item
        ? [item.id]
        : [],
    [isBatch, selectedItems, item]
  );

  // Lazy load EXIF + Histogram for the focused single item
  useEffect(() => {
    if (isBatch || !item) {
      setDetails(null);
      return;
    }
    let cancelled = false;
    invoke<MediaDetails>("get_media_details", {
      jpgPath: item.jpg_path,
      rawPath: item.raw_path,
      videoPath: item.video_path,
    })
      .then((res) => {
        if (!cancelled) setDetails(res);
      })
      .catch(() => {
        if (!cancelled) setDetails(null);
      });
    return () => {
      cancelled = true;
    };
  }, [isBatch, item?.id, item?.jpg_path, item?.raw_path, item?.video_path]);

  const matchingSuggestions = useMemo(() => {
    const q = tagDraft.trim().toLowerCase();
    const existing = new Set(item && !isBatch ? item.tags : []);
    return suggestedTags
      .filter((t) => !existing.has(t))
      .filter((t) => !q || t.toLowerCase().includes(q))
      .slice(0, 8);
  }, [tagDraft, suggestedTags, item, isBatch]);

  if (!item && !isBatch) {
    return (
      <aside
        data-tour="inspector"
        className="w-[276px] shrink-0 h-full border-l border-[var(--cds-alpha-2)] bg-[var(--cds-surface-0)] py-4 px-4 flex items-center justify-center text-xs text-[var(--cds-text-muted)] text-center"
      >
        选择任意图片或视频查看详情与打标
      </aside>
    );
  }

  const commitTag = (raw: string) => {
    const clean = raw.trim();
    if (!clean || targetIds.length === 0) return;
    onAddTag(targetIds, clean);
    setTagDraft("");
  };

  const primaryPath = item
    ? item.jpg_path || item.raw_path || item.video_path || ""
    : "";

  const exif = details?.exif;
  const hasExifPills =
    exif &&
    (exif.focal_length || exif.aperture || exif.shutter_speed || exif.iso);

  return (
    <aside
      data-tour="inspector"
      className="w-[276px] shrink-0 h-full border-l border-[var(--cds-alpha-2)] bg-[var(--cds-surface-0)] py-3.5 px-4 flex flex-col gap-3.5 overflow-y-auto"
    >
      {/* Header: Batch or Single */}
      {isBatch ? (
        <div
          className="space-y-2.5 p-3 rounded-xl bg-[var(--cds-surface-2)]"
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
        >
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1.5 text-xs font-semibold text-[var(--cds-text-primary)]">
              <Layers className="w-3.5 h-3.5 text-[#c6613f]" />
              批量编辑 ({selectedItems.length} 项)
            </span>
            <button
              type="button"
              onClick={onClearSelection}
              className="text-[11px] text-[#c6613f] hover:underline cursor-pointer"
            >
              取消 (Esc)
            </button>
          </div>
          <p className="text-[11px] text-[var(--cds-text-muted)] leading-relaxed">
            支持按住 Ctrl / Shift 点击，或直接按 P / U / X 批量筛片
          </p>
          <div className="grid grid-cols-3 gap-1.5 pt-0.5">
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "keep")}
              className="cds-press h-7 rounded-lg text-xs font-medium bg-emerald-600/14 hover:bg-emerald-600 hover:text-white text-emerald-500 flex items-center justify-center gap-1 cursor-pointer"
            >
              <Check className="w-3 h-3" /> 保留
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "pending")}
              className="cds-press h-7 rounded-lg text-xs bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] flex items-center justify-center gap-1 cursor-pointer"
            >
              <RotateCcw className="w-3 h-3" /> 重置
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "reject")}
              className="cds-press h-7 rounded-lg text-xs font-medium bg-rose-600/14 hover:bg-rose-600 hover:text-white text-rose-500 flex items-center justify-center gap-1 cursor-pointer"
            >
              <X className="w-3 h-3" /> 去除
            </button>
          </div>
        </div>
      ) : (
        item && (
          <div className="space-y-2.5">
            <div className="text-xs font-semibold text-[var(--cds-text-primary)] break-all leading-snug">
              {item.base_name}
            </div>
            <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
              <span className="px-2 py-0.5 rounded-md bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)] font-mono">
                {item.media_type === "video"
                  ? "VIDEO"
                  : item.jpg_path && item.raw_path
                  ? "JPG + RAW"
                  : item.raw_path
                  ? "RAW"
                  : "JPG"}
              </span>
              <span className="text-[var(--cds-text-muted)] tabular-nums">
                {formatBytes(item.file_size)}
              </span>
              {exif?.dimensions && (
                <span className="text-[var(--cds-text-muted)] tabular-nums">
                  {exif.dimensions}
                </span>
              )}
            </div>

            <div className="grid grid-cols-3 gap-1.5 pt-0.5">
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "keep")}
                className={`cds-press h-7 rounded-lg text-xs font-medium flex items-center justify-center gap-1 cursor-pointer ${
                  item.status === "keep"
                    ? "bg-emerald-600 text-white shadow-sm"
                    : "bg-[var(--cds-alpha-1)] hover:bg-emerald-600/20 text-emerald-500"
                }`}
              >
                <Check className="w-3 h-3" /> 保留
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "pending")}
                className={`cds-press h-7 rounded-lg text-xs flex items-center justify-center gap-1 cursor-pointer ${
                  item.status === "pending"
                    ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)] font-medium"
                    : "bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-muted)]"
                }`}
              >
                <RotateCcw className="w-3 h-3" /> 重置
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "reject")}
                className={`cds-press h-7 rounded-lg text-xs font-medium flex items-center justify-center gap-1 cursor-pointer ${
                  item.status === "reject"
                    ? "bg-rose-600 text-white shadow-sm"
                    : "bg-[var(--cds-alpha-1)] hover:bg-rose-600/20 text-rose-500"
                }`}
              >
                <X className="w-3 h-3" /> 去除
              </button>
            </div>
          </div>
        )
      )}

      {/* Histogram & EXIF */}
      {!isBatch && details && (details.histogram || hasExifPills || exif?.camera) && (
        <div className="space-y-2 border-t border-[var(--cds-alpha-2)] pt-3">
          {details.histogram && <HistogramChart data={details.histogram} />}

          {(exif?.camera || exif?.lens || hasExifPills || exif?.date_taken) && (
            <div className="space-y-1.5 text-[11px]">
              {exif?.camera && (
                <div className="flex items-center gap-1.5 text-[var(--cds-text-secondary)] truncate">
                  <Camera className="w-3 h-3 text-[#c6613f] shrink-0" />
                  <span className="truncate">{exif.camera}</span>
                </div>
              )}
              {exif?.lens && (
                <div className="text-[10px] text-[var(--cds-text-muted)] truncate pl-4">
                  {exif.lens}
                </div>
              )}
              {hasExifPills && (
                <div className="grid grid-cols-4 gap-1 pt-0.5 text-center">
                  <div className="rounded-md bg-[var(--cds-alpha-1)] py-1 px-1 tabular-nums text-[10px] text-[var(--cds-text-primary)] truncate">
                    {exif?.focal_length ?? "—"}
                  </div>
                  <div className="rounded-md bg-[var(--cds-alpha-1)] py-1 px-1 tabular-nums text-[10px] text-[var(--cds-text-primary)] truncate">
                    {exif?.aperture ?? "—"}
                  </div>
                  <div className="rounded-md bg-[var(--cds-alpha-1)] py-1 px-1 tabular-nums text-[10px] text-[var(--cds-text-primary)] truncate">
                    {exif?.shutter_speed ?? "—"}
                  </div>
                  <div className="rounded-md bg-[var(--cds-alpha-1)] py-1 px-1 tabular-nums text-[10px] text-[var(--cds-text-primary)] truncate">
                    {exif?.iso ?? "—"}
                  </div>
                </div>
              )}
              {exif?.date_taken && (
                <div className="text-[10px] text-[var(--cds-text-muted)] tabular-nums">
                  拍摄：{exif.date_taken}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Tags Input (Enter stays on current item!) */}
      <div className="space-y-2 border-t border-[var(--cds-alpha-2)] pt-3">
        <div className="flex items-center justify-between">
          <label className="flex items-center gap-1.5 text-xs font-medium text-[var(--cds-text-secondary)]">
            <TagIcon className="w-3.5 h-3.5 text-[#c6613f]" />
            {isBatch ? "批量添加标签" : "标签 (按 T 聚焦)"}
          </label>
          <span className="text-[10px] text-[var(--cds-text-muted)]">
            回车留在本页
          </span>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            commitTag(tagDraft);
          }}
          className="flex gap-1.5"
        >
          <input
            ref={tagInputRef}
            type="text"
            value={tagDraft}
            onChange={(e) => setTagDraft(e.target.value)}
            placeholder={isBatch ? "输入标签批量添加…" : "输入标签后回车…"}
            className="flex-1 h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-2.5 text-xs text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] outline-none focus:border-[#c6613f]"
          />
          <button
            type="submit"
            aria-label="添加标签"
            className="cds-press w-8 h-8 rounded-lg bg-[#c6613f] hover:bg-[#d97757] text-white flex items-center justify-center cursor-pointer shrink-0 shadow-xs"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
        </form>

        {!isBatch && item && item.tags.length > 0 && (
          <div className="flex flex-wrap gap-1.5 pt-1">
            {item.tags.map((tag) => (
              <span
                key={tag}
                className="inline-flex items-center gap-1 pl-2 pr-1 py-0.5 rounded-full bg-[#c6613f]/12 border border-[#c6613f]/25 text-xs text-[var(--cds-text-primary)]"
              >
                <span>#{tag}</span>
                <button
                  type="button"
                  aria-label={`移除标签 ${tag}`}
                  onClick={() => onRemoveTag(item.id, tag)}
                  className="w-4 h-4 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <X className="w-2.5 h-2.5" />
                </button>
              </span>
            ))}
          </div>
        )}

        {matchingSuggestions.length > 0 && (
          <div className="pt-1 space-y-1">
            <div className="text-[10px] text-[var(--cds-text-muted)]">
              {tagDraft.trim() ? "匹配历史标签：" : "常用标签（点击添加）："}
            </div>
            <div className="flex flex-wrap gap-1">
              {matchingSuggestions.map((tag) => (
                <button
                  key={tag}
                  type="button"
                  onClick={() => {
                    onAddTag(targetIds, tag);
                    setTagDraft("");
                  }}
                  className="cds-press px-2 py-0.5 rounded-full bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[11px] text-[var(--cds-text-secondary)] cursor-pointer"
                >
                  + {tag}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Description (Single item) */}
      {!isBatch && item && (
        <div className="space-y-1.5 border-t border-[var(--cds-alpha-2)] pt-3">
          <label className="block text-xs font-medium text-[var(--cds-text-secondary)]">
            描述 / 备注
          </label>
          <textarea
            rows={2}
            value={item.description}
            onChange={(e) => onChangeDescription(item.id, e.target.value)}
            placeholder="记录画面亮点、用途或剪辑备注…"
            className="w-full bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-xl p-2.5 text-xs text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] outline-none focus:border-[#c6613f] resize-none leading-relaxed"
          />
        </div>
      )}

      {/* XMP Sync & Quick Recall Actions */}
      <div className="space-y-2 border-t border-[var(--cds-alpha-2)] pt-3 mt-auto text-[11px]">
        <div className="flex items-center justify-between pb-1">
          <span className="flex items-center gap-1.5 text-xs text-[var(--cds-text-secondary)]">
            <FileCode2 className="w-3.5 h-3.5 text-[#c6613f]" />
            同步 .xmp 伴随文件
          </span>
          <ToggleSwitch checked={xmpSyncEnabled} onChange={onToggleXmpSync} />
        </div>

        <button
          type="button"
          onClick={() =>
            onCopyFiles(isBatch ? selectedItems : item ? [item] : [])
          }
          className="cds-press w-full h-8 rounded-lg bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] flex items-center justify-center gap-1.5 text-xs text-[var(--cds-text-primary)] cursor-pointer"
        >
          <Copy className="w-3.5 h-3.5" />
          {isBatch
            ? `复制 ${selectedItems.length} 个文件到剪贴板`
            : "复制文件到剪贴板 (Ctrl+C)"}
        </button>

        {!isBatch && primaryPath && (
          <button
            type="button"
            onClick={() => onRevealFile(primaryPath)}
            className="cds-press w-full h-8 rounded-lg bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] flex items-center justify-center gap-1.5 text-xs text-[var(--cds-text-primary)] cursor-pointer"
          >
            <FolderSearch className="w-3.5 h-3.5" />
            {typeof navigator !== "undefined" && /Mac/i.test(navigator.platform)
              ? "在访达 (Finder) 中显示"
              : "在资源管理器中显示"}
          </button>
        )}
      </div>
    </aside>
  );
}
