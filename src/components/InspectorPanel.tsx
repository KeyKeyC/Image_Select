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
  FlipHorizontal2,
  FlipVertical2,
  FolderSearch,
  Layers,
  Plus,
  RefreshCw,
  RotateCcw,
  RotateCw,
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
  TransformAction,
} from "../types";
import { COLOR_LABELS } from "../utils/labels";
import { hasCustomTransform, normalizeRotation } from "../utils/transform";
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
  onTransformItems?: (ids: string[], action: TransformAction) => void;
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
  width?: number;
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

function HistogramChart({
  data,
  tall = false,
}: {
  data: HistogramData;
  tall?: boolean;
}) {
  return (
    <div
      style={{ borderWidth: "var(--cds-ring-hairline)" }}
      className="rounded-xl bg-[var(--cds-hist-bg)] border border-[var(--cds-border)] p-2 shadow-2xs"
    >
      <svg
        viewBox="0 0 240 56"
        className={`w-full block overflow-visible ${tall ? "h-16" : "h-14"}`}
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
  onTransformItems,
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
  width = 324,
}: InspectorPanelProps) {
  const isCompactWidth = width < 300;
  const isWideWidth = width >= 400;
  const [tagDraft, setTagDraft] = useState("");
  const [detailsState, setDetailsState] = useState<{
    key: string;
    data: MediaDetails;
  } | null>(null);
  const isBatch = selectedItems.length > 1;
  const itemDetailsKey =
    !isBatch && item
      ? `${item.id}|${item.jpg_path ?? ""}|${item.raw_path ?? ""}|${item.video_path ?? ""}`
      : null;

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
    setDetailsState(null);
    if (isBatch || !item || !itemDetailsKey) {
      return;
    }
    let cancelled = false;
    const reqKey = itemDetailsKey;
    invoke<MediaDetails>("get_media_details", {
      jpgPath: item.jpg_path,
      rawPath: item.raw_path,
      videoPath: item.video_path,
    })
      .then((res) => {
        if (!cancelled) setDetailsState({ key: reqKey, data: res });
      })
      .catch(() => {
        if (!cancelled) setDetailsState(null);
      });
    return () => {
      cancelled = true;
    };
  }, [isBatch, itemDetailsKey, item?.jpg_path, item?.raw_path, item?.video_path]);

  const details =
    detailsState && itemDetailsKey && detailsState.key === itemDetailsKey
      ? detailsState.data
      : null;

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
        style={{
          width: `${width}px`,
          borderLeftWidth: "var(--cds-ring-hairline)",
        }}
        className="bg-surface-1 shrink-0 min-w-0 h-full border-l border-[var(--cds-border)] py-4 px-5 flex items-center justify-center text-[13.5px] text-[var(--cds-text-muted)] text-center leading-relaxed"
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
  const displayCamera = exif?.camera || item?.camera || null;
  const displayDateTaken = exif?.date_taken || item?.date_taken || null;
  const displayDimensions = exif?.dimensions || null;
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
      <div className="flex flex-wrap items-center justify-between gap-x-1 gap-y-1">
        <span className="text-[13px] text-[var(--cds-text-muted)] shrink-0">
          星级{" "}
          {width >= 316 && (
            <span className="text-[12px] text-[var(--cds-text-muted)]">(Shift+1~5)</span>
          )}
        </span>
        <div className="flex items-center">
          {[1, 2, 3, 4, 5].map((star) => {
            const active = currentRating >= star;
            return (
              <button
                key={star}
                type="button"
                aria-label={`${star}星`}
                title={`${star}星 (Shift+${star}，再按清除)`}
                onClick={() =>
                  onSetRating(targetIds, currentRating === star ? 0 : star)
                }
                className="w-6.5 h-6.5 rounded-md flex items-center justify-center hover:bg-[var(--cds-alpha-2)] cursor-pointer transition-transform hover:scale-110"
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

      <div className="flex flex-wrap items-center justify-between gap-x-1 gap-y-1">
        <span className="text-[13px] text-[var(--cds-text-muted)]">色标</span>
        <div className="flex items-center gap-0.5">
          {COLOR_LABELS.map((c, index) => {
            const selected = currentColor === c.id;
            return (
              <button
                key={c.id}
                type="button"
                aria-label={`色标 ${c.name}`}
                title={`${c.name}色标记 F${index + 1}（再按清除）`}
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

      {onTransformItems && targetIds.length > 0 && (
        <div className="pt-2 border-t border-[var(--cds-alpha-2)] space-y-1.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[13px] text-[var(--cds-text-muted)] shrink-0">
              旋转 / 翻转
            </span>
            {!isBatch && item && hasCustomTransform(item) && (
              <span className="text-[11.5px] font-mono text-[var(--cds-text-accent)] truncate">
                {[
                  normalizeRotation(item.rotation) > 0
                    ? `${normalizeRotation(item.rotation)}°`
                    : "",
                  item.flip_h ? "水平翻转" : "",
                  item.flip_v ? "垂直翻转" : "",
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            )}
          </div>
          <div className="grid grid-cols-6 gap-1">
            <button
              type="button"
              title="逆时针旋转 90° (Shift+R)"
              onClick={() => onTransformItems(targetIds, "ccw90")}
              className="cds-press h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] flex items-center justify-center text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              title="顺时针旋转 90° (R)"
              onClick={() => onTransformItems(targetIds, "cw90")}
              className="cds-press h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] flex items-center justify-center text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              <RotateCw className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              title="旋转 180°"
              onClick={() => onTransformItems(targetIds, "rot180")}
              className="cds-press h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] flex items-center justify-center text-[11.5px] font-mono text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              180°
            </button>
            <button
              type="button"
              title="左右水平翻转"
              onClick={() => onTransformItems(targetIds, "flipH")}
              className={`cds-press h-7.5 rounded-lg flex items-center justify-center cursor-pointer transition-colors ${
                !isBatch && item?.flip_h
                  ? "bg-[var(--cds-fill-accent)] text-white"
                  : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
              }`}
            >
              <FlipHorizontal2 className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              title="上下垂直翻转"
              onClick={() => onTransformItems(targetIds, "flipV")}
              className={`cds-press h-7.5 rounded-lg flex items-center justify-center cursor-pointer transition-colors ${
                !isBatch && item?.flip_v
                  ? "bg-[var(--cds-fill-accent)] text-white"
                  : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
              }`}
            >
              <FlipVertical2 className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              title="还原方向（清除旋转和翻转）"
              disabled={!(isBatch ? selectedItems : item ? [item] : []).some((m) => hasCustomTransform(m))}
              onClick={() => onTransformItems(targetIds, "reset")}
              className="cds-press h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] disabled:opacity-35 disabled:cursor-default flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              <RefreshCw className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      )}
    </div>
  );

  return (
    <aside
      data-cds="Panel"
      data-tour="inspector"
      style={{
        width: `${width}px`,
        borderLeftWidth: "var(--cds-ring-hairline)",
      }}
      className={`cds-scroll-fade-y bg-surface-1 shrink-0 min-w-0 h-full border-l border-[var(--cds-border)] py-4 ${
        width < 290 ? "px-3.5" : "px-4.5"
      } flex flex-col gap-4 overflow-y-auto overflow-x-hidden`}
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
          <div className={`grid grid-cols-3 pt-0.5 ${isCompactWidth ? "gap-1.5" : "gap-2"}`}>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "keep")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap font-medium bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-emerald-600 hover:border-transparent hover:text-white text-[var(--cds-text-primary)] flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
              }`}
            >
              <Check className="w-4 h-4 shrink-0 text-[var(--cds-status-keep)] group-hover:text-white" /> 保留
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "pending")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)] flex items-center justify-center gap-1 cursor-pointer transition-colors ${
                isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
              }`}
            >
              <RotateCcw className="w-3.5 h-3.5 shrink-0" /> 重置
            </button>
            <button
              type="button"
              onClick={() => onSetStatus(targetIds, "reject")}
              style={{ borderWidth: "var(--cds-ring-hairline)" }}
              className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap font-medium bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-rose-600 hover:border-transparent hover:text-white text-[var(--cds-text-primary)] flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
              }`}
            >
              <X className="w-4 h-4 shrink-0 text-[var(--cds-status-reject)] group-hover:text-white" /> 去除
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

            <div className={`grid grid-cols-3 pt-0.5 ${isCompactWidth ? "gap-1.5" : "gap-2"}`}>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "keep")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap font-medium flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                  isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
                } ${
                  item.status === "keep"
                    ? "bg-emerald-600 border-transparent text-white shadow-xs"
                    : "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-keep-bg)] text-[var(--cds-text-primary)]"
                }`}
              >
                <Check className={`w-4 h-4 shrink-0 ${item.status === "keep" ? "text-white" : "text-[var(--cds-status-keep)]"}`} /> 保留
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "pending")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap flex items-center justify-center gap-1 cursor-pointer transition-colors ${
                  isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
                } ${
                  item.status === "pending"
                    ? "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] text-[var(--cds-text-primary)] font-medium shadow-2xs"
                    : "bg-[var(--cds-fill-secondary)] border-transparent hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                }`}
              >
                <RotateCcw className="w-3.5 h-3.5 shrink-0 text-[var(--cds-text-muted)]" /> 重置
              </button>
              <button
                type="button"
                onClick={() => onSetStatus([item.id], "reject")}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className={`cds-press h-8.5 rounded-xl px-1 whitespace-nowrap font-medium flex items-center justify-center gap-1 cursor-pointer transition-colors group ${
                  isCompactWidth ? "text-[12.5px]" : "text-[13.5px]"
                } ${
                  item.status === "reject"
                    ? "bg-rose-600 border-transparent text-white shadow-xs"
                    : "bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-reject-bg)] text-[var(--cds-text-primary)]"
                }`}
              >
                <X className={`w-4 h-4 shrink-0 ${item.status === "reject" ? "text-white" : "text-[var(--cds-status-reject)]"}`} /> 去除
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
                    className="cds-btn-squish flex-1 min-w-0 h-8.5 px-2.5 rounded-xl bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:border-[var(--cds-border-strong)] hover:bg-[var(--cds-surface-3)] text-[var(--cds-text-primary)] text-[13.5px] font-medium flex items-center justify-center gap-1.5 cursor-pointer transition-colors disabled:opacity-65 shadow-2xs"
                  >
                    {aiRunning ? (
                      <>
                        <span className="cds-status-dot shrink-0" data-kind="running" />
                        <span className="cds-shimmer-text truncate">AI 分析中…</span>
                      </>
                    ) : (
                      <>
                        <Bot className="w-4 h-4 shrink-0 text-[var(--cds-text-accent)]" />
                        <span className="truncate">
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
                      className="shrink-0"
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
        (details?.histogram ||
          hasExifPills ||
          displayCamera ||
          displayDateTaken ||
          displayDimensions ||
          (details?.focus && details.focus.boxes.length > 0)) && (
        <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5">
          {details?.histogram && (
            <HistogramChart data={details.histogram} tall={isWideWidth} />
          )}

          {(displayCamera || exif?.lens || hasExifPills || displayDimensions || displayDateTaken) && (
            <div className="space-y-2 text-[12.5px]">
              {displayCamera && (
                <div className="flex items-center gap-2 text-[var(--cds-text-primary)] truncate">
                  <Camera className="w-4 h-4 text-[var(--cds-text-muted)] shrink-0" />
                  <span className="truncate font-medium text-[13px]">{displayCamera}</span>
                </div>
              )}
              {exif?.lens && (
                <div className="text-[12.5px] text-[var(--cds-text-muted)] truncate pl-6">
                  {exif.lens}
                </div>
              )}
              {hasExifPills && (
                <div
                  className={`grid gap-1.5 pt-0.5 text-center ${
                    width >= 430 ? "grid-cols-4" : "grid-cols-2"
                  }`}
                >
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
              {item?.media_type === "video" && displayDimensions && (
                <div className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">
                  分辨率：{displayDimensions}
                </div>
              )}
              {displayDateTaken && (
                <div className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">
                  拍摄：{displayDateTaken}
                </div>
              )}
            </div>
          )}

          {details?.focus && details.focus.boxes.length > 0 && (
            <div className="flex items-center gap-1.5 text-[12.5px] text-[var(--cds-text-secondary)] pt-0.5 truncate">
              <Crosshair className="w-4 h-4 text-[var(--cds-text-muted)] shrink-0" />
              <span className="truncate">
                对焦点：{details.focus.source || "EXIF"} ({details.focus.boxes.length} 个点位)
              </span>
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
            className="flex-1 min-w-0 h-9 bg-[var(--cds-surface-2)] border border-[var(--cds-border)] rounded-xl px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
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
        <div className="flex items-center justify-between gap-2 pb-1">
          <span className="flex items-center gap-2 min-w-0 text-[13px] text-[var(--cds-text-secondary)]">
            <FileCode2 className="w-4 h-4 shrink-0 text-[var(--cds-text-muted)]" />
            <span className="truncate">同步 .xmp 伴随文件</span>
          </span>
          <div className="shrink-0">
            <ToggleSwitch checked={xmpSyncEnabled} onChange={onToggleXmpSync} />
          </div>
        </div>

        <CdsButton
          variant="secondary"
          size="md"
          className="w-full min-w-0"
          onClick={() =>
            onCopyFiles(isBatch ? selectedItems : item ? [item] : [])
          }
          icon={<Copy className="w-4 h-4 shrink-0" />}
        >
          <span className="truncate">
            {isBatch
              ? `复制 ${selectedItems.length} 个文件到剪贴板`
              : `复制文件到剪贴板 (${MOD_KEY}+C)`}
          </span>
        </CdsButton>

        {!isBatch && primaryPath && (
          <CdsButton
            variant="secondary"
            size="md"
            className="w-full min-w-0"
            onClick={() => onRevealFile(primaryPath)}
            icon={<FolderSearch className="w-4 h-4 shrink-0" />}
          >
            <span className="truncate">
              {IS_MAC ? "在访达 (Finder) 中显示" : "在资源管理器中显示"}
            </span>
          </CdsButton>
        )}

        <button
          type="button"
          onClick={() =>
            onTrashItems(isBatch ? selectedItems : item ? [item] : [])
          }
          style={{ borderWidth: "var(--cds-ring-hairline)" }}
          className="cds-press w-full h-9 px-2.5 rounded-xl bg-[var(--cds-surface-2)] border border-[var(--cds-border)] hover:bg-[var(--cds-status-reject-bg)] hover:border-transparent flex items-center justify-center gap-1.5 text-[13.5px] font-medium text-[var(--cds-status-reject)] cursor-pointer transition-colors"
        >
          <Trash2 className="w-4 h-4 shrink-0" />
          <span className="truncate">
            {isBatch
              ? `将 ${selectedItems.length} 组移入回收站…`
              : IS_MAC
              ? "移入废纸篓…"
              : "移入系统回收站…"}
          </span>
        </button>
      </div>
    </aside>
  );
}
