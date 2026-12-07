import { useEffect, useMemo, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { IS_MAC, MOD_KEY } from "../utils/platform";
import {
  Bot,
  Camera,
  Check,
  Copy,
  Crosshair,
  FileCode2,
  FolderSearch,
  Layers,
  Plus,
  RotateCcw,
  Sparkles,
  Star,
  Tag as TagIcon,
  Trash2,
  X,
} from "lucide-react";
import type {
  AiReviewItemResult,
  ColorLabel,
  HistogramData,
  MediaDetails,
  MediaItem,
  MediaStatus,
} from "../types";
import { COLOR_LABELS } from "../utils/labels";
import { CdsButton } from "./CdsButton";
import { ToggleSwitch } from "./ToggleSwitch";

interface InspectorPanelProps {
  item: MediaItem | null;
  selectedItems: MediaItem[];
  tagInputRef: RefObject<HTMLInputElement | null>;
  suggestedTags: string[];
  xmpSyncEnabled: boolean;
  onToggleXmpSync: (val: boolean) => void;
  onSetStatus: (ids: string[], status: MediaStatus) => void;
  onSetRating: (ids: string[], rating: number) => void;
  onSetColorLabel: (ids: string[], color: ColorLabel) => void;
  onTrashItems: (items: MediaItem[]) => void;
  onAddTag: (ids: string[], tag: string) => void;
  onRemoveTag: (id: string, tag: string) => void;
  onChangeDescription: (id: string, description: string) => void;
  onRevealFile: (path: string) => void;
  onCopyFiles: (items: MediaItem[]) => void;
  onClearSelection: () => void;
  aiResult?: AiReviewItemResult | null;
  aiRunning?: boolean;
  onTriggerAiReview?: (items: MediaItem[]) => void;
  onApplyAiResult?: (res: AiReviewItemResult) => void;
  onOpenAiModal?: () => void;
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
    <div
      style={{ borderWidth: "var(--cds-ring-hairline)" }}
      className="rounded-xl bg-[var(--cds-hist-bg)] border border-[var(--cds-border)] p-2 shadow-2xs"
    >
      <svg
        viewBox="0 0 240 56"
        className="w-full h-14 block overflow-visible"
        preserveAspectRatio="none"
        aria-label="亮度与RGB直方图"
      >
        <path d={buildAreaPath(data.r)} fill="var(--cds-hist-r)" />
        <path d={buildAreaPath(data.g)} fill="var(--cds-hist-g)" />
        <path d={buildAreaPath(data.b)} fill="var(--cds-hist-b)" />
        <path
          d={buildAreaPath(data.luma)}
          fill="var(--cds-hist-luma-fill)"
          stroke="var(--cds-hist-luma-stroke)"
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
  onSetRating,
  onSetColorLabel,
  onTrashItems,
  onAddTag,
  onRemoveTag,
  onChangeDescription,
  onRevealFile,
  onCopyFiles,
  onClearSelection,
  aiResult = null,
  aiRunning = false,
  onTriggerAiReview,
  onApplyAiResult,
  onOpenAiModal,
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
        data-cds="Panel"
        data-tour="inspector"
        style={{ borderLeftWidth: "var(--cds-ring-hairline)" }}
        className="bg-surface-1 w-[324px] shrink-0 h-full border-l border-[var(--cds-border)] py-4 px-5 flex items-center justify-center text-[13.5px] text-[var(--cds-text-muted)] text-center leading-relaxed"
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

  const currentRating = !isBatch
    ? item?.rating ?? 0
    : selectedItems.every((i) => i.rating === (selectedItems[0]?.rating ?? 0))
    ? selectedItems[0]?.rating ?? 0
    : 0;

  const currentColor: ColorLabel = !isBatch
    ? item?.color_label ?? ""
    : selectedItems.every(
        (i) => i.color_label === (selectedItems[0]?.color_label ?? "")
      )
    ? selectedItems[0]?.color_label ?? ""
    : "";

  const renderRatingAndColorRow = () => (
    <div className="pt-2.5 space-y-2.5 border-t border-[var(--cds-alpha-2)]">
      <div className="flex items-center justify-between gap-1">
        <span className="text-[13px] text-[var(--cds-text-muted)]">
          星级 <span className="text-[12px] text-[var(--cds-text-muted)]">(Shift+1~5)</span>
        </span>
        <div className="flex items-center">
          {[1, 2, 3, 4, 5].map((star) => {
            const active = currentRating >= star;
            return (
              <button
                key={star}
                type="button"
                aria-label={`${star}星`}
                title={`${star}星（再按清除）`}
                onClick={() =>
                  onSetRating(targetIds, currentRating === star ? 0 : star)
                }
                className="w-7 h-7 rounded-md flex items-center justify-center hover:bg-[var(--cds-alpha-2)] cursor-pointer transition-transform hover:scale-110"
              >
                <Star
                  className={`w-4 h-4 ${
                    active
                      ? "fill-amber-400 text-amber-500"
                      : "text-[var(--cds-text-muted)]"
                  }`}
                />
              </button>
            );
          })}
        </div>
      </div>

      <div className="flex items-center justify-between gap-1">
        <span className="text-[13px] text-[var(--cds-text-muted)]">色标</span>
        <div className="flex items-center gap-0.5">
          {COLOR_LABELS.map((c) => {
            const selected = currentColor === c.id;
            return (
              <button
                key={c.id}
                type="button"
                aria-label={`色标 ${c.name}`}
                title={`${c.name}色标记（再按清除）`}
                onClick={() => onSetColorLabel(targetIds, selected ? "" : c.id)}
                className="w-6.5 h-6.5 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-1)] cursor-pointer"
              >
                <span
                  className={`w-4 h-4 rounded-full ${c.bgClass} transition-transform ${
                    selected
                      ? "ring-2 ring-[var(--cds-text-primary)] ring-offset-2 ring-offset-[var(--cds-surface-0)] scale-110 shadow-sm"
                      : "opacity-70 hover:opacity-100"
                  }`}
                />
              </button>
            );
          })}
          {currentColor !== "" && (
            <button
              type="button"
              onClick={() => onSetColorLabel(targetIds, "")}
              className="text-[12px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] ml-1 px-1 cursor-pointer"
            >
              清除
            </button>
          )}
        </div>
      </div>
    </div>
  );

  return (
    <aside
      data-cds="Panel"
      data-tour="inspector"
      style={{ borderLeftWidth: "var(--cds-ring-hairline)" }}
      className="cds-scroll-fade-y bg-surface-1 w-[324px] shrink-0 h-full border-l border-[var(--cds-border)] py-4 px-4.5 flex flex-col gap-4 overflow-y-auto"
    >
      {/* Header: Batch or Single */}
      {isBatch ? (
        <div
          data-cds="Card"
          className="space-y-3 p-3.5 rounded-2xl bg-surface-2"
          style={{
            boxShadow:
              "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border), var(--cds-panel-shadow)",
          }}
        >
          <div className="flex items-center justify-between">
            <span className="font-voice flex items-center gap-2 text-[17px] font-semibold text-[var(--cds-text-primary)]">
              <Layers className="w-4 h-4 text-[var(--cds-text-muted)]" />
              批量编辑 ({selectedItems.length} 项)
            </span>
            <button
              type="button"
              onClick={onClearSelection}
              className="text-[12.5px] font-medium text-[var(--cds-text-accent)] hover:underline cursor-pointer"
            >
              取消 (Esc)
            </button>
          </div>
          <p className="text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
            支持按住 {MOD_KEY} / Shift 点击，或直接按 P / U / X 批量筛片
          </p>
          <div className="grid grid-cols-3 gap-2 pt-0.5">
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "keep")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className="cds-press h-8.5 rounded-xl text-[13.5px] font-medium bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-emerald-600 hover:border-transparent hover:text-white text-[var(--cds-text-primary)] flex items-center justify-center gap-1 cursor-pointer transition-colors group"
            >
              <Check className="w-4 h-4 text-[var(--cds-status-keep)] group-hover:text-white" /> 保留
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "pending")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className="cds-press h-8.5 rounded-xl text-[13.5px] bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)] flex items-center justify-center gap-1 cursor-pointer transition-colors"
            >
              <RotateCcw className="w-3.5 h-3.5" /> 重置
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "reject")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className="cds-press h-8.5 rounded-xl text-[13.5px] font-medium bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-rose-600 hover:border-transparent hover:text-white text-[var(--cds-text-primary)] flex items-center justify-center gap-1 cursor-pointer transition-colors group"
            >
              <X className="w-4 h-4 text-[var(--cds-status-reject)] group-hover:text-white" /> 去除
            </button>
          </div>
          {renderRatingAndColorRow()}
          {onTriggerAiReview && (() => {
            const aiEligible = selectedItems.filter(
              (i) => i.media_type === "image" || i.media_type === "video"
            );
            return (
              <button
                type="button"
                disabled={aiRunning || aiEligible.length === 0}
                onClick={() => onTriggerAiReview(aiEligible)}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className="cds-btn-squish w-full h-9 rounded-xl bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:border-[var(--cds-border-strong)] hover:bg-[var(--cds-surface-3)] text-[var(--cds-text-primary)] text-[13.5px] font-medium flex items-center justify-center gap-1.5 cursor-pointer transition-colors disabled:opacity-45 shadow-2xs"
              >
                {aiRunning ? (
                  <>
                    <span className="cds-status-dot" data-kind="running" />
                    <span className="cds-shimmer-text">AI 批量分析中…</span>
                  </>
                ) : (
                  <>
                    <Sparkles className="w-4 h-4 text-[var(--cds-text-accent)]" />
                    <span>
                      AI 批量智能审片 ({aiEligible.length} 项)
                    </span>
                  </>
                )}
              </button>
            );
          })()}
        </div>
      ) : (
        item && (
          <div className="space-y-3">
            <div className="text-[16px] font-semibold text-[var(--cds-text-primary)] break-all leading-snug">
              {item.base_name}
            </div>
            <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
              <span className="px-2 py-0.5 rounded-md bg-[var(--cds-fill-secondary)] text-[var(--cds-text-secondary)] font-mono text-[12px]">
                {item.media_type === "video"
                  ? "VIDEO"
                  : item.jpg_path && item.raw_path
                  ? "JPG + RAW"
                  : item.raw_path
                  ? "RAW"
                  : "JPG"}
              </span>
              <span className="font-mono text-[var(--cds-text-muted)] tabular-nums">
                {formatBytes(item.file_size)}
              </span>
              {exif?.dimensions && (
                <span className="font-mono text-[var(--cds-text-muted)] tabular-nums">
                  {exif.dimensions}
                </span>
              )}
            </div>

            <div className="grid grid-cols-3 gap-2 pt-0.5">
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "keep")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl text-[13.5px] font-medium flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                  item.status === "keep"
                    ? "bg-emerald-600 border-transparent text-white shadow-xs"
                    : "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-keep-bg)] text-[var(--cds-text-primary)]"
                }`}
              >
                <Check className={`w-4 h-4 ${item.status === "keep" ? "text-white" : "text-[var(--cds-status-keep)]"}`} /> 保留
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "pending")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl text-[13.5px] flex items-center justify-center gap-1 cursor-pointer transition-colors ${
                  item.status === "pending"
                    ? "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] text-[var(--cds-text-primary)] font-medium shadow-2xs"
                    : "bg-[var(--cds-fill-secondary)] border-transparent hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                }`}
              >
                <RotateCcw className="w-3.5 h-3.5 text-[var(--cds-text-muted)]" /> 重置
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "reject")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl text-[13.5px] font-medium flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                  item.status === "reject"
                    ? "bg-rose-600 border-transparent text-white shadow-xs"
                    : "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-reject-bg)] text-[var(--cds-text-primary)]"
                }`}
              >
                <X className={`w-4 h-4 ${item.status === "reject" ? "text-white" : "text-[var(--cds-status-reject)]"}`} /> 去除
              </button>
            </div>
            {renderRatingAndColorRow()}
            {(item.media_type === "image" || item.media_type === "video") && onTriggerAiReview && (
              <div className="pt-2.5 border-t border-[var(--cds-alpha-2)] space-y-2.5">
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={aiRunning}
                    onClick={() => onTriggerAiReview([item])}
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className="cds-btn-squish flex-1 h-8.5 rounded-xl bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:border-[var(--cds-border-strong)] hover:bg-[var(--cds-surface-3)] text-[var(--cds-text-primary)] text-[13.5px] font-medium flex items-center justify-center gap-1.5 cursor-pointer transition-colors disabled:opacity-65 shadow-2xs"
                  >
                    {aiRunning ? (
                      <>
                        <span className="cds-status-dot" data-kind="running" />
                        <span className="cds-shimmer-text">AI 分析中…</span>
                      </>
                    ) : (
                      <>
                        <Bot className="w-4 h-4 text-[var(--cds-text-accent)]" />
                        <span>
                          {aiResult
                            ? "重新 AI 审片"
                            : item.media_type === "video"
                            ? "AI 视频审片"
                            : "AI 智能评片"}
                        </span>
                      </>
                    )}
                  </button>
                  {onOpenAiModal && (
                    <CdsButton
                      variant="secondary"
                      size="sm"
                      onClick={onOpenAiModal}
                      title="打开 AI 审片工作台与配置"
                    >
                      工作台
                    </CdsButton>
                  )}
                </div>

                {aiResult && !aiResult.error && (
                  <div
                    className="p-3 rounded-xl bg-[var(--cds-surface-2)] space-y-2 text-[13px]"
                    style={{ boxShadow: "var(--cds-panel-shadow)" }}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-semibold text-[var(--cds-status-warn)] flex items-center gap-1 tabular-nums text-[12.5px]">
                        <Sparkles className="w-3.5 h-3.5 text-[var(--cds-text-brand)]" />
                        AI ★{aiResult.rating} ·{" "}
                        {aiResult.recommended_status === "keep"
                          ? "建议保留"
                          : aiResult.recommended_status === "reject"
                          ? "建议去除"
                          : "待定复核"}
                      </span>
                      {onApplyAiResult && (
                        <CdsButton
                          variant="brand"
                          size="xs"
                          onClick={() => onApplyAiResult(aiResult)}
                        >
                          应用建议
                        </CdsButton>
                      )}
                    </div>
                    <p className="font-voice text-[13.5px] text-[var(--cds-text-secondary)] leading-relaxed">
                      {aiResult.summary}
                    </p>
                    {aiResult.issues.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {aiResult.issues.map((iss) => (
                          <span
                            key={iss}
                            className="px-2 py-0.5 rounded bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)] text-[12px]"
                          >
                            ⚠ {iss}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                )}

                {aiResult?.error && (
                  <div className="p-2.5 rounded-lg bg-[var(--cds-status-reject-bg)] text-[12.5px] text-[var(--cds-status-reject)] break-all">
                    AI 失败：{aiResult.error}
                  </div>
                )}
              </div>
            )}
          </div>
        )
      )}

      {/* Histogram & EXIF */}
      {!isBatch &&
        details &&
        (details.histogram ||
          hasExifPills ||
          exif?.camera ||
          (details.focus && details.focus.boxes.length > 0)) && (
        <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5">
          {details.histogram && <HistogramChart data={details.histogram} />}

          {(exif?.camera || exif?.lens || hasExifPills || exif?.date_taken) && (
            <div className="space-y-2 text-[12.5px]">
              {exif?.camera && (
                <div className="flex items-center gap-2 text-[var(--cds-text-primary)] truncate">
                  <Camera className="w-4 h-4 text-[var(--cds-text-muted)] shrink-0" />
                  <span className="truncate font-medium text-[13px]">{exif.camera}</span>
                </div>
              )}
              {exif?.lens && (
                <div className="text-[12.5px] text-[var(--cds-text-muted)] truncate pl-6">
                  {exif.lens}
                </div>
              )}
              {hasExifPills && (
                <div className="grid grid-cols-2 gap-1.5 pt-0.5 text-center">
                  <div
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className="rounded-lg bg-[var(--cds-surface-2)] border border-[var(--cds-border)] py-1.5 px-2 font-mono tabular-nums text-[12.5px] text-[var(--cds-text-primary)] truncate"
                  >
                    {exif?.focal_length ?? "—"}
                  </div>
                  <div
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className="rounded-lg bg-[var(--cds-surface-2)] border border-[var(--cds-border)] py-1.5 px-2 font-mono tabular-nums text-[12.5px] text-[var(--cds-text-primary)] truncate"
                  >
                    {exif?.aperture ?? "—"}
                  </div>
                  <div
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className="rounded-lg bg-[var(--cds-surface-2)] border border-[var(--cds-border)] py-1.5 px-2 font-mono tabular-nums text-[12.5px] text-[var(--cds-text-primary)] truncate"
                  >
                    {exif?.shutter_speed ?? "—"}
                  </div>
                  <div
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className="rounded-lg bg-[var(--cds-surface-2)] border border-[var(--cds-border)] py-1.5 px-2 font-mono tabular-nums text-[12.5px] text-[var(--cds-text-primary)] truncate"
                  >
                    {exif?.iso ?? "—"}
                  </div>
                </div>
              )}
              {exif?.date_taken && (
                <div className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">
                  拍摄：{exif.date_taken}
                </div>
              )}
              {details.focus && details.focus.boxes.length > 0 && (
                <div className="flex items-center gap-1.5 text-[12.5px] text-[var(--cds-text-secondary)] pt-0.5 truncate">
                  <Crosshair className="w-4 h-4 text-[var(--cds-text-muted)] shrink-0" />
                  <span className="truncate">
                    对焦点：{details.focus.source || "EXIF"} ({details.focus.boxes.length} 个点位)
                  </span>
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Tags Input (Enter stays on current item!) */}
      <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5">
        <div className="flex items-center justify-between">
          <label className="flex items-center gap-1.5 text-[13px] font-medium text-[var(--cds-text-secondary)]">
            <TagIcon className="w-4 h-4 text-[var(--cds-text-muted)]" />
            {isBatch ? "批量添加标签" : "标签 (按 T 聚焦)"}
          </label>
          <span className="text-[12px] text-[var(--cds-text-muted)]">
            回车留在本页
          </span>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            commitTag(tagDraft);
          }}
          className="flex gap-2"
        >
          <input
            ref={tagInputRef}
            type="text"
            value={tagDraft}
            onChange={(e) => setTagDraft(e.target.value)}
            placeholder={isBatch ? "输入标签批量添加…" : "输入标签后回车…"}
            style={{ borderWidth: "var(--cds-ring-hairline)" }}
            className="flex-1 h-9 bg-[var(--cds-surface-2)] border border-[var(--cds-border)] rounded-xl px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
          />
          <CdsButton
            type="submit"
            variant={tagDraft.trim() ? "accent" : "secondary"}
            size="icon"
            aria-label="添加标签"
            icon={<Plus className="w-4 h-4" />}
          />
        </form>

        {!isBatch && item && item.tags.length > 0 && (
          <div className="flex flex-wrap gap-1.5 pt-1">
            {item.tags.map((tag) => (
              <span
                key={tag}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className="inline-flex items-center gap-1 pl-2.5 pr-1 py-0.5 rounded-full bg-surface-2 border border-[var(--cds-border)] text-[13px] text-[var(--cds-text-primary)]"
              >
                <span>#{tag}</span>
                <button
                  type="button"
                  aria-label={`移除标签 ${tag}`}
                  onClick={() => onRemoveTag(item.id, tag)}
                  className="w-5.5 h-5.5 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </span>
            ))}
          </div>
        )}

        {matchingSuggestions.length > 0 && (
          <div className="pt-1 space-y-1.5">
            <div className="text-[12px] text-[var(--cds-text-muted)]">
              {tagDraft.trim() ? "匹配历史标签：" : "常用标签（点击添加）："}
            </div>
            <div className="flex flex-wrap gap-1.5">
              {matchingSuggestions.map((tag) => (
                <button
                  key={tag}
                  type="button"
                  onClick={() => {
                    onAddTag(targetIds, tag);
                    setTagDraft("");
                  }}
                  style={{ borderWidth: "var(--cds-ring-hairline)" }}
                  className="cds-press px-2.5 py-1 rounded-full bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer transition-colors"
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
        <div className="space-y-2 border-t border-[var(--cds-alpha-2)] pt-3.5">
          <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)]">
            描述 / 备注
          </label>
          <textarea
            rows={2}
            value={item.description}
            onChange={(e) => onChangeDescription(item.id, e.target.value)}
            placeholder="记录画面亮点、用途或剪辑备注…"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
            className="w-full bg-[var(--cds-surface-2)] rounded-xl p-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] resize-none leading-relaxed"
          />
        </div>
      )}

      {/* XMP Sync & Quick Recall Actions */}
      <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5 mt-auto text-[13px]">
        <div className="flex items-center justify-between pb-1">
          <span className="flex items-center gap-2 text-[13px] text-[var(--cds-text-secondary)]">
            <FileCode2 className="w-4 h-4 text-[var(--cds-text-muted)]" />
            同步 .xmp 伴随文件
          </span>
          <ToggleSwitch checked={xmpSyncEnabled} onChange={onToggleXmpSync} />
        </div>

        <CdsButton
          variant="secondary"
          size="md"
          className="w-full"
          onClick={() =>
            onCopyFiles(isBatch ? selectedItems : item ? [item] : [])
          }
          icon={<Copy className="w-4 h-4" />}
        >
          {isBatch
            ? `复制 ${selectedItems.length} 个文件到剪贴板`
            : `复制文件到剪贴板 (${MOD_KEY}+C)`}
        </CdsButton>

        {!isBatch && primaryPath && (
          <CdsButton
            variant="secondary"
            size="md"
            className="w-full"
            onClick={() => onRevealFile(primaryPath)}
            icon={<FolderSearch className="w-4 h-4" />}
          >
            {IS_MAC ? "在访达 (Finder) 中显示" : "在资源管理器中显示"}
          </CdsButton>
        )}

        <button
          type="button"
          onClick={() =>
            onTrashItems(isBatch ? selectedItems : item ? [item] : [])
          }
          style={{ borderWidth: "var(--cds-ring-hairline)" }}
          className="cds-press w-full h-9 rounded-xl bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-reject-bg)] hover:border-transparent flex items-center justify-center gap-1.5 text-[13.5px] font-medium text-[var(--cds-status-reject)] cursor-pointer transition-colors"
        >
          <Trash2 className="w-4 h-4" />
          {isBatch
            ? `将 ${selectedItems.length} 组移入回收站…`
            : IS_MAC
            ? "移入废纸篓…"
            : "移入系统回收站…"}
        </button>
      </div>
    </aside>
  );
}
