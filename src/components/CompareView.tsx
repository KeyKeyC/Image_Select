import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Bot,
  Check,
  Crown,
  ExternalLink,
  Loader2,
  Move,
  RotateCcw,
  Sparkles,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type {
  AiBurstPickResult,
  ExposureBoost,
  MediaItem,
  MediaStatus,
  SharpnessScore,
} from "../types";
import { getBestSharpnessIdInGroup } from "../utils/burst";
import { getColorLabelMeta } from "../utils/labels";
import { MOD_KEY } from "../utils/platform";
import { buildCssTransform, normalizeRotation } from "../utils/transform";
import {
  FocusImageStage,
  FocusToolbarControls,
  type PeakingColor,
  type PeakingSensitivity,
} from "./FocusImageStage";

interface CompareViewProps {
  items: MediaItem[];
  resolvePreviewSrc: (item: MediaItem) => string | null;
  focusAssistOn: boolean;
  onToggleFocusAssist: () => void;
  showFocusPeaking: boolean;
  onTogglePeaking: () => void;
  showAfBoxes: boolean;
  onToggleAfBoxes: () => void;
  peakingColor: PeakingColor;
  onChangeColor: (c: PeakingColor) => void;
  peakingSensitivity: PeakingSensitivity;
  onCycleSensitivity: () => void;
  showExposureZebra?: boolean;
  onToggleExposureZebra?: () => void;
  exposureBoost?: ExposureBoost;
  onCycleExposureBoost?: () => void;
  sharpnessMap?: Record<string, SharpnessScore>;
  aiBurstPick?: AiBurstPickResult | null;
  aiBurstLoading?: boolean;
  onAiPickBurst?: (items: MediaItem[]) => void;
  onSetStatus: (id: string, status: MediaStatus) => void;
  onOpenSingle: (id: string) => void;
  onCommitComparePick?: (keepId: string, rejectIds: string[]) => void;
  hotkeysEnabled?: boolean;
}

export function CompareView({
  items,
  resolvePreviewSrc,
  focusAssistOn,
  onToggleFocusAssist,
  showFocusPeaking,
  onTogglePeaking,
  showAfBoxes,
  onToggleAfBoxes,
  peakingColor,
  onChangeColor,
  peakingSensitivity,
  onCycleSensitivity,
  showExposureZebra = false,
  onToggleExposureZebra,
  exposureBoost = 0,
  onCycleExposureBoost,
  sharpnessMap = {},
  aiBurstPick = null,
  aiBurstLoading = false,
  onAiPickBurst,
  onSetStatus,
  onOpenSingle,
  onCommitComparePick,
  hotkeysEnabled = true,
}: CompareViewProps) {
  const [scale, setScale] = useState<number>(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [panelOffsets, setPanelOffsets] = useState<
    Record<string, { x: number; y: number }>
  >({});
  const [alignUnlock, setAlignUnlock] = useState<boolean>(false);
  const [dragging, setDragging] = useState<boolean>(false);
  const [videoErrorIds, setVideoErrorIds] = useState<Set<string>>(new Set());
  const [pickedId, setPickedId] = useState<string | null>(null);
  const [gridHeight, setGridHeight] = useState<number>(640);
  const gridRef = useRef<HTMLDivElement>(null);
  const clickCandidateRef = useRef<{
    id: string;
    startX: number;
    startY: number;
  } | null>(null);
  const viewRef = useRef<{ scale: number; pan: { x: number; y: number } }>({
    scale: 1,
    pan: { x: 0, y: 0 },
  });
  viewRef.current = { scale, pan };
  const dragRef = useRef<{
    active: boolean;
    mode: "sync" | "offset";
    panelId: string | null;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    panelW: number;
    panelH: number;
  }>({
    active: false,
    mode: "sync",
    panelId: null,
    startX: 0,
    startY: 0,
    origX: 0,
    origY: 0,
    panelW: 0,
    panelH: 0,
  });

  const shown = items;
  const shownKey = shown.map((i) => i.id).join("|");
  const isScrollableMultiRow = shown.length > 4;
  const gridCols = isScrollableMultiRow
    ? "grid-cols-2"
    : shown.length <= 2
    ? "grid-cols-2"
    : "grid-cols-2 grid-rows-2";
  const multiRowHeight = Math.max(220, Math.floor((gridHeight - 20) / 2));
  const bestSharpId = getBestSharpnessIdInGroup(shown, sharpnessMap);
  const hasAnyOffset = Object.values(panelOffsets).some(
    (o) => Math.abs(o.x) > 0.5 || Math.abs(o.y) > 0.5
  );

  const clampPan = useCallback(
    (
      nextPan: { x: number; y: number },
      nextScale: number,
      width: number,
      height: number
    ) => {
      if (nextScale <= 1.02 || width <= 0 || height <= 0) {
        return { x: 0, y: 0 };
      }
      const maxX = Math.max(0, ((nextScale - 1) * width) / 2);
      const maxY = Math.max(0, ((nextScale - 1) * height) / 2);
      return {
        x: Math.max(-maxX, Math.min(maxX, nextPan.x)),
        y: Math.max(-maxY, Math.min(maxY, nextPan.y)),
      };
    },
    []
  );

  const resetView = useCallback(() => {
    setScale(1);
    setPan({ x: 0, y: 0 });
    setPanelOffsets({});
  }, []);

  useEffect(() => {
    resetView();
    setVideoErrorIds(new Set());
    setPickedId((prev) =>
      prev && shown.some((i) => i.id === prev) ? prev : null
    );
  }, [shownKey, resetView]);

  useEffect(() => {
    const gridEl = gridRef.current;
    if (!gridEl) return;
    const measure = () => {
      if (gridEl.clientHeight > 0) {
        setGridHeight(gridEl.clientHeight);
      }
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(gridEl);
    return () => ro.disconnect();
  }, [shown.length]);

  useEffect(() => {
    if (!hotkeysEnabled || !pickedId || shown.length < 2 || !onCommitComparePick) {
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.key !== "Enter" ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey ||
        e.shiftKey
      ) {
        return;
      }
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
        return;
      }
      e.preventDefault();
      const rejectIds = shown
        .filter((i) => i.id !== pickedId)
        .map((i) => i.id);
      onCommitComparePick(pickedId, rejectIds);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [hotkeysEnabled, pickedId, shown, onCommitComparePick]);

  useEffect(() => {
    const gridEl = gridRef.current;
    if (!gridEl) return;
    const handleWheel = (e: WheelEvent) => {
      const panelEl = (e.target as HTMLElement | null)?.closest(
        "[data-compare-panel]"
      ) as HTMLElement | null;
      if (!panelEl) return;
      const { scale: curScale, pan: curPan } = viewRef.current;
      // When showing >4 burst frames at 1x, reserve plain wheel for scrolling down to see more frames
      if (isScrollableMultiRow && curScale <= 1.02 && !e.ctrlKey && !e.metaKey) {
        return;
      }
      e.preventDefault();

      const nextScale = Math.min(
        5,
        Math.max(1, curScale * Math.exp(-e.deltaY * 0.0025))
      );
      if (nextScale <= 1.02) {
        resetView();
        return;
      }

      const rect = panelEl.getBoundingClientRect();
      const cx = e.clientX - (rect.left + rect.width / 2);
      const cy = e.clientY - (rect.top + rect.height / 2);
      const ratio = nextScale / curScale;
      const rawPan = {
        x: cx - (cx - curPan.x) * ratio,
        y: cy - (cy - curPan.y) * ratio,
      };
      setScale(nextScale);
      setPan(clampPan(rawPan, nextScale, rect.width, rect.height));
    };
    gridEl.addEventListener("wheel", handleWheel, { passive: false });
    return () => gridEl.removeEventListener("wheel", handleWheel);
  }, [shown.length, isScrollableMultiRow, clampPan, resetView]);

  if (shown.length < 2) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center gap-2.5 text-[14px] text-[var(--cds-text-muted)] bg-[var(--cds-surface-canvas)]">
        <p>需要至少 2 项素材才能并排对比</p>
        <p>
          在网格或胶片条按住 {MOD_KEY} / Shift 选择 2~4 张照片，再切换至并排对比
        </p>
      </div>
    );
  }

  return (
    <div className="flex-1 relative flex flex-col bg-[var(--cds-surface-canvas)] overflow-hidden">
      {/* Top Sync Zoom & Focus Controls */}
      <div className="flex flex-wrap items-center justify-center gap-2 px-3 pt-2.5 pb-1 z-20 shrink-0">
        <div className="liquid-glass-clear flex items-center gap-2 px-3.5 h-9 rounded-full text-[13px] max-w-full overflow-x-auto whitespace-nowrap">
          <span className="text-[var(--cds-text-secondary)]">
            同步对比 ({shown.length} 项{isScrollableMultiRow ? " · 下拉查看全部 · Ctrl+滚轮缩放" : ""})
          </span>
          <span className="font-mono text-[var(--cds-text-muted)] border-l border-[var(--cds-alpha-2)] pl-2 tabular-nums">
            {Math.round(scale * 100)}%
          </span>
          <button
            type="button"
            onClick={() => setScale((s) => Math.min(5, +(s * 1.4).toFixed(2)))}
            className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center cursor-pointer"
            title="同步放大"
          >
            <ZoomIn className="w-4 h-4" />
          </button>
          <button
            type="button"
            onClick={() =>
              scale > 1.2
                ? setScale((s) => Math.max(1, +(s / 1.4).toFixed(2)))
                : resetView()
            }
            className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center cursor-pointer"
            title="同步缩小"
          >
            <ZoomOut className="w-4 h-4" />
          </button>
          {(scale > 1.02 || hasAnyOffset) && (
            <button
              type="button"
              onClick={resetView}
              className="cds-press px-2.5 h-7 rounded-full bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[12.5px] flex items-center gap-1 cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" /> 复位
            </button>
          )}
          <button
            type="button"
            onClick={() => setAlignUnlock((v) => !v)}
            title="微调对齐模式：开启或按住 Alt 拖拽单张画面，快速对齐手持连拍的主体眼睛"
            className={`cds-press px-2.5 h-7 rounded-full text-[12.5px] flex items-center gap-1 cursor-pointer border-l border-[var(--cds-alpha-2)] ml-0.5 ${
              alignUnlock
                ? "bg-amber-500 text-stone-950 font-semibold"
                : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)]"
            }`}
          >
            <Move className="w-3.5 h-3.5" />
            {alignUnlock ? "独立对齐: 开" : "微调对齐 (Alt+拖拽)"}
          </button>
          {onAiPickBurst && shown.filter((i) => i.media_type === "image").length >= 2 && (
            <button
              type="button"
              disabled={aiBurstLoading}
              onClick={() =>
                onAiPickBurst(shown.filter((i) => i.media_type === "image"))
              }
              title="结合算法清晰度与视觉大模型，自动挑出连拍最佳表情/构图瞬间"
              className="cds-btn-squish px-3 h-7 rounded-full text-[12.5px] font-medium bg-[var(--cds-surface-2)] hover:bg-[var(--cds-fill-accent)] hover:text-white text-[var(--cds-text-primary)] flex items-center gap-1.5 cursor-pointer border-l border-[var(--cds-border)] ml-0.5 disabled:opacity-55 transition-colors"
            >
              {aiBurstLoading ? (
                <>
                  <span className="cds-status-dot" data-kind="running" />
                  <span className="cds-shimmer-text">AI 优选…</span>
                </>
              ) : (
                <>
                  <Bot className="w-3.5 h-3.5" />
                  <span>AI 优选</span>
                </>
              )}
            </button>
          )}
          {pickedId && onCommitComparePick && shown.length >= 2 && (
            <button
              type="button"
              onClick={() => {
                const rejectIds = shown
                  .filter((i) => i.id !== pickedId)
                  .map((i) => i.id);
                onCommitComparePick(pickedId, rejectIds);
              }}
              title="将当前选中照片设为保留，同组对比其余照片全部设为去除 (Enter)"
              className="cds-btn-squish px-3 h-7 rounded-full text-[12.5px] font-semibold bg-emerald-600 hover:bg-emerald-500 text-white flex items-center gap-1.5 cursor-pointer ml-0.5 shadow-xs"
            >
              <Check className="w-3.5 h-3.5" />
              <span>保留所选，其余去除 (Enter)</span>
            </button>
          )}
        </div>

        <FocusToolbarControls
          focusAssistOn={focusAssistOn}
          onToggleFocusAssist={onToggleFocusAssist}
          showFocusPeaking={showFocusPeaking}
          onTogglePeaking={onTogglePeaking}
          showAfBoxes={showAfBoxes}
          onToggleAfBoxes={onToggleAfBoxes}
          peakingColor={peakingColor}
          onChangeColor={onChangeColor}
          peakingSensitivity={peakingSensitivity}
          onCycleSensitivity={onCycleSensitivity}
          showExposureZebra={showExposureZebra}
          onToggleExposureZebra={onToggleExposureZebra}
          exposureBoost={exposureBoost}
          onCycleExposureBoost={onCycleExposureBoost}
        />
      </div>

      {/* AI Burst Pick Explanation Banner */}
      {aiBurstPick && shown.some((i) => i.id === aiBurstPick.best_id) && (
        <div
          className="mx-3 mt-1.5 px-3.5 py-2 rounded-xl bg-[var(--cds-surface-2)] flex items-center justify-between gap-2 text-[13px] shrink-0"
          style={{ boxShadow: "inset 0 0 0 1px var(--cds-clay)" }}
        >
          <span className="flex items-center gap-2 text-[var(--cds-text-primary)] truncate">
            <Sparkles className="w-4 h-4 text-[var(--cds-text-brand)] shrink-0" />
            <strong className="font-voice font-semibold text-[var(--cds-text-brand)] shrink-0">
              AI 优选推荐：
              {shown.find((i) => i.id === aiBurstPick.best_id)?.base_name}
            </strong>
            <span className="font-voice text-[var(--cds-text-secondary)] truncate text-[13px]">
              {aiBurstPick.reason}
            </span>
          </span>
        </div>
      )}

      {/* Synchronized Panels */}
      <div
        ref={gridRef}
        className={`flex-1 grid ${gridCols} gap-2 px-3 pb-3 pt-1.5 min-h-0 ${
          isScrollableMultiRow ? "overflow-y-auto cds-scroll-fade-y content-start" : ""
        }`}
      >
        {shown.map((item) => {
          const src = resolvePreviewSrc(item);
          const itemOffset = panelOffsets[item.id] ?? { x: 0, y: 0 };
          const isBest = bestSharpId === item.id;
          const isAiWinner = aiBurstPick?.best_id === item.id;
          const isPicked = pickedId === item.id;
          return (
            <div
              key={item.id}
              data-compare-panel
              onMouseDown={(e) => {
                if ((e.target as HTMLElement).closest("video, button")) return;
                if (e.button === 0) {
                  clickCandidateRef.current = {
                    id: item.id,
                    startX: e.clientX,
                    startY: e.clientY,
                  };
                }
                const isOffsetMode = alignUnlock || e.altKey;
                if (!isOffsetMode && scale <= 1.02) return;
                const rect = e.currentTarget.getBoundingClientRect();
                dragRef.current = {
                  active: true,
                  mode: isOffsetMode ? "offset" : "sync",
                  panelId: item.id,
                  startX: e.clientX,
                  startY: e.clientY,
                  origX: isOffsetMode ? itemOffset.x : pan.x,
                  origY: isOffsetMode ? itemOffset.y : pan.y,
                  panelW: rect.width,
                  panelH: rect.height,
                };
                setDragging(true);
              }}
              onMouseMove={(e) => {
                if (!dragRef.current.active) return;
                const nx = dragRef.current.origX + (e.clientX - dragRef.current.startX);
                const ny = dragRef.current.origY + (e.clientY - dragRef.current.startY);
                if (dragRef.current.mode === "offset" && dragRef.current.panelId) {
                  const pid = dragRef.current.panelId;
                  setPanelOffsets((prev) => ({
                    ...prev,
                    [pid]: {
                      x: Math.max(-400, Math.min(400, nx)),
                      y: Math.max(-400, Math.min(400, ny)),
                    },
                  }));
                } else {
                  setPan(
                    clampPan(
                      { x: nx, y: ny },
                      scale,
                      dragRef.current.panelW,
                      dragRef.current.panelH
                    )
                  );
                }
              }}
              onMouseUp={(e) => {
                dragRef.current.active = false;
                setDragging(false);
                const cand = clickCandidateRef.current;
                clickCandidateRef.current = null;
                if (
                  cand &&
                  cand.id === item.id &&
                  e.button === 0 &&
                  Math.hypot(e.clientX - cand.startX, e.clientY - cand.startY) < 5
                ) {
                  setPickedId(item.id);
                }
              }}
              onMouseLeave={() => {
                dragRef.current.active = false;
                setDragging(false);
                clickCandidateRef.current = null;
              }}
              onDoubleClick={(e) => {
                if ((e.target as HTMLElement).closest("video, button")) return;
                if (scale > 1.05) resetView();
                else setScale(2.4);
              }}
              style={{
                ...(isScrollableMultiRow ? { height: `${multiRowHeight}px` } : undefined),
                boxShadow: isPicked
                  ? "0 0 0 2.5px #10b981, 0 0 22px rgba(16, 185, 129, 0.28)"
                  : isAiWinner
                  ? "0 0 0 2px var(--cds-clay), 0 8px 24px hsl(from var(--cds-clay) h s l / 22%)"
                  : isBest
                  ? "0 0 0 1.5px rgba(245, 158, 11, 0.78)"
                  : "var(--cds-panel-shadow)",
              }}
              className={`relative rounded-xl overflow-hidden bg-[var(--cds-surface-canvas)] flex items-center justify-center ${
                alignUnlock
                  ? dragging
                    ? "cursor-grabbing"
                    : "cursor-move"
                  : scale > 1.02
                  ? dragging
                    ? "cursor-grabbing"
                    : "cursor-grab"
                  : "cursor-pointer"
              }`}
            >
              {/* Top-left filename + rating + color + format */}
              <div className="liquid-glass-clear absolute top-2.5 left-2.5 z-10 px-3 h-8.5 rounded-full flex items-center gap-2 text-[12.5px]">
                {getColorLabelMeta(item.color_label) && (
                  <span
                    className={`w-2.5 h-2.5 rounded-full ${getColorLabelMeta(item.color_label)!.bgClass} ring-1 ring-white/50 shrink-0`}
                  />
                )}
                <span className="font-medium text-[var(--cds-text-primary)] truncate max-w-[150px]">
                  {item.base_name}
                </span>
                {item.rating > 0 && (
                  <span className="font-mono text-[12px] font-semibold text-[var(--cds-status-warn)] tabular-nums">
                    ★{item.rating}
                  </span>
                )}
                {isBest && (
                  <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-amber-500 text-black text-[11.5px] font-semibold leading-none">
                    <Crown className="w-3 h-3" />
                    最清晰
                  </span>
                )}
                {isAiWinner && (
                  <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-[var(--cds-brand)] text-white text-[11.5px] font-semibold leading-none">
                    <Sparkles className="w-3 h-3" />
                    AI 推荐
                  </span>
                )}
                <span className="text-[11.5px] font-mono text-[var(--cds-text-muted)]">
                  {item.media_type === "video"
                    ? "VID"
                    : item.jpg_path && item.raw_path
                    ? "J+R"
                    : item.raw_path
                    ? "RAW"
                    : "JPG"}
                </span>
              </div>

              {/* Top-right Quick Keep/Reject */}
              <div className="liquid-glass-clear absolute top-2.5 right-2.5 z-10 px-2 h-8.5 rounded-full flex items-center gap-1">
                <button
                  type="button"
                  title="保留此张"
                  aria-label={`保留 ${item.base_name}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSetStatus(item.id, item.status === "keep" ? "pending" : "keep");
                  }}
                  className={`cds-press w-6.5 h-6.5 rounded-full flex items-center justify-center cursor-pointer transition-colors ${
                    item.status === "keep"
                      ? "bg-emerald-600 text-white"
                      : "hover:bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)]"
                  }`}
                >
                  <Check className="w-4 h-4" />
                </button>
                <button
                  type="button"
                  title="去除此张"
                  aria-label={`去除 ${item.base_name}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSetStatus(item.id, item.status === "reject" ? "pending" : "reject");
                  }}
                  className={`cds-press w-6.5 h-6.5 rounded-full flex items-center justify-center cursor-pointer transition-colors ${
                    item.status === "reject"
                      ? "bg-rose-600 text-white"
                      : "hover:bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)]"
                  }`}
                >
                  <X className="w-4 h-4" />
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenSingle(item.id);
                  }}
                  className="px-2.5 h-6.5 rounded-full text-[12.5px] font-medium text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
                >
                  精审
                </button>
              </div>

              {item.media_type === "video" ? (
                src && !videoErrorIds.has(item.id) ? (
                  <video
                    src={src}
                    controls
                    onError={() =>
                      setVideoErrorIds((prev) => {
                        if (prev.has(item.id)) return prev;
                        const next = new Set(prev);
                        next.add(item.id);
                        return next;
                      })
                    }
                    style={{
                      transform: buildCssTransform(item.rotation, item.flip_h, item.flip_v),
                    }}
                    className="max-h-full max-w-full object-contain"
                  />
                ) : (
                  <div className="flex flex-col items-center justify-center gap-2 px-4 text-center">
                    <p className="text-xs text-[var(--cds-text-muted)]">
                      当前对比视图不支持此视频编码（如 10-bit H.265 / ProRes）
                    </p>
                    {item.video_path && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          invoke("open_with_default_app", {
                            path: item.video_path,
                          }).catch(() => {});
                        }}
                        className="cds-press inline-flex items-center gap-1.5 px-3.5 h-8 rounded-lg text-[12.5px] bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)] cursor-pointer"
                      >
                        <ExternalLink className="w-3 h-3" />
                        用系统默认播放器打开
                      </button>
                    )}
                  </div>
                )
              ) : src ? (
                <FocusImageStage
                  src={src}
                  alt={item.base_name}
                  jpgPath={item.jpg_path}
                  rawPath={item.raw_path}
                  scale={scale}
                  pan={{ x: pan.x + itemOffset.x, y: pan.y + itemOffset.y }}
                  dragging={dragging}
                  rotation={normalizeRotation(item.rotation)}
                  flipH={Boolean(item.flip_h)}
                  flipV={Boolean(item.flip_v)}
                  showFocusPeaking={focusAssistOn && showFocusPeaking}
                  peakingColor={peakingColor}
                  peakingSensitivity={peakingSensitivity}
                  showAfBoxes={focusAssistOn && showAfBoxes}
                  showExposureZebra={showExposureZebra}
                  exposureBoost={exposureBoost}
                  wrapperClassName="relative w-full h-full flex items-center justify-center"
                  imgClassName="max-h-full max-w-full object-contain select-none"
                />
              ) : (
                <div className="flex flex-col items-center gap-2 text-[13.5px] text-[var(--cds-text-muted)]">
                  <Loader2 className="w-6 h-6 text-[var(--cds-text-accent)] animate-spin" />
                  <span>正在提取预览…</span>
                </div>
              )}

              {(itemOffset.x !== 0 || itemOffset.y !== 0) && (
                <button
                  type="button"
                  title="仅归零当前面板的独立对齐偏移"
                  onClick={(e) => {
                    e.stopPropagation();
                    setPanelOffsets((prev) => {
                      const next = { ...prev };
                      delete next[item.id];
                      return next;
                    });
                  }}
                  className="liquid-glass-clear cds-btn-squish absolute bottom-2.5 left-2.5 z-10 px-3 h-7.5 rounded-full text-[12px] font-medium text-[var(--cds-text-accent)] hover:bg-[var(--cds-alpha-2)] flex items-center gap-1 cursor-pointer"
                >
                  <RotateCcw className="w-3 h-3" />
                  已偏移 · 归零
                </button>
              )}

              {isPicked && (
                <span className="liquid-glass-clear absolute bottom-2.5 right-2.5 z-10 px-2.5 h-7 rounded-full text-[11.5px] font-semibold text-emerald-400 border border-emerald-500/40 flex items-center gap-1 shadow pointer-events-none">
                  <Check className="w-3.5 h-3.5" />
                  已选中 · 按 Enter 保留
                </span>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
