import { useEffect, useMemo, useRef, useState, type MouseEvent, type MutableRefObject } from "react";
import {
  Check,
  CheckSquare,
  Columns2,
  Crown,
  Layers,
  Loader2,
  Maximize2,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";
import type { GridDisplayEntry } from "../utils/burst";
import { getColorLabelMeta } from "../utils/labels";
import { MediaThumb } from "./MediaThumb";

interface GridViewProps {
  items: MediaItem[];
  displayEntries: GridDisplayEntry[];
  totalCount: number;
  burstGroupCount: number;
  burstStackingOn: boolean;
  onToggleBurstStacking: () => void;
  onToggleBurstExpand: (burstId: string) => void;
  onCompareBurst: (members: MediaItem[]) => void;
  onAnalyzeBurstSharpness: () => void;
  analyzingSharpness: boolean;
  hasSharpnessScores: boolean;
  gridColsRef?: MutableRefObject<number>;
  selectedId: string | null;
  selectedIds: string[];
  cardMinWidth: number;
  setCardMinWidth: (w: number) => void;
  onSelect: (id: string, e: MouseEvent) => void;
  onSelectAll: () => void;
  onInvertSelection: () => void;
  onOpenSingle: (id: string) => void;
  onSetStatus: (id: string, status: MediaStatus) => void;
  onContextMenu: (item: MediaItem, e: MouseEvent) => void;
}

const GAP = 16;
const PAD_X = 22;
const PAD_TOP = 14;
const PAD_BOTTOM = 88;
const FOOTER_HEIGHT = 64;
const OVERSCAN_ROWS = 2;

function formatSizeShort(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function GridView({
  items,
  displayEntries,
  totalCount,
  burstGroupCount,
  burstStackingOn,
  onToggleBurstStacking,
  onToggleBurstExpand,
  onCompareBurst,
  onAnalyzeBurstSharpness,
  analyzingSharpness,
  hasSharpnessScores,
  gridColsRef,
  selectedId,
  selectedIds,
  cardMinWidth,
  setCardMinWidth,
  onSelect,
  onSelectAll,
  onInvertSelection,
  onOpenSingle,
  onSetStatus,
  onContextMenu,
}: GridViewProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [viewport, setViewport] = useState<{ width: number; height: number }>({
    width: 900,
    height: 600,
  });
  const [scrollTop, setScrollTop] = useState<number>(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const update = () => {
      setViewport({ width: el.clientWidth, height: el.clientHeight });
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const layout = useMemo(() => {
    const innerWidth = Math.max(200, viewport.width - PAD_X * 2);
    const cols = Math.max(
      1,
      Math.floor((innerWidth + GAP) / (cardMinWidth + GAP))
    );
    const cardWidth = (innerWidth - GAP * (cols - 1)) / cols;
    const thumbHeight = Math.round(cardWidth * 0.75);
    const cardHeight = thumbHeight + FOOTER_HEIGHT;
    const rowStride = cardHeight + GAP;
    const totalRows = Math.ceil(displayEntries.length / cols);
    const totalHeight =
      PAD_TOP + Math.max(0, totalRows * rowStride - GAP) + PAD_BOTTOM;

    return { cols, cardWidth, cardHeight, rowStride, totalRows, totalHeight };
  }, [viewport.width, displayEntries.length, cardMinWidth]);

  useEffect(() => {
    if (gridColsRef) gridColsRef.current = layout.cols;
  }, [gridColsRef, layout.cols]);

  const startRow = Math.max(
    0,
    Math.floor((scrollTop - PAD_TOP) / layout.rowStride) - OVERSCAN_ROWS
  );
  const endRow = Math.min(
    layout.totalRows - 1,
    Math.ceil((scrollTop + viewport.height - PAD_TOP) / layout.rowStride) +
      OVERSCAN_ROWS
  );

  useEffect(() => {
    if (!selectedId || !containerRef.current) return;
    const idx = displayEntries.findIndex(
      (e) =>
        e.item.id === selectedId ||
        e.burstMembers.some((m) => m.id === selectedId)
    );
    if (idx < 0) return;
    const row = Math.floor(idx / layout.cols);
    const top = PAD_TOP + row * layout.rowStride;
    const bottom = top + layout.cardHeight;
    const el = containerRef.current;
    if (top < el.scrollTop + 8) {
      el.scrollTo({ top: Math.max(0, top - PAD_TOP), behavior: "smooth" });
    } else if (bottom > el.scrollTop + el.clientHeight - 16) {
      el.scrollTo({
        top: bottom - el.clientHeight + 24,
        behavior: "smooth",
      });
    }
  }, [selectedId, displayEntries, layout.cols, layout.rowStride, layout.cardHeight]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const visibleIndices = useMemo(() => {
    const indices: number[] = [];
    if (layout.totalRows === 0 || endRow < startRow) return indices;
    const startIdx = startRow * layout.cols;
    const endIdx = Math.min(displayEntries.length - 1, (endRow + 1) * layout.cols - 1);
    for (let i = startIdx; i <= endIdx; i++) {
      indices.push(i);
    }
    return indices;
  }, [startRow, endRow, layout.cols, layout.totalRows, displayEntries.length]);

  return (
    <div data-cds="Page" className="bg-surface-0 cds-sticky-scroller flex-1 flex flex-col min-h-0">
      {/* Compact Grid Context Bar */}
      <div
        style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
        className="sticky-edge-start bg-surface-1 h-11 shrink-0 px-5 border-b border-[var(--cds-border)] flex items-center justify-between text-[13px] text-[var(--cds-text-muted)] gap-2 overflow-x-auto"
      >
        <div className="flex items-center gap-3 shrink-0">
          <span className="tabular-nums">
            显示 <strong className="font-mono text-[var(--cds-text-primary)] font-medium">{items.length}</strong> / {totalCount} 项
            {burstStackingOn && displayEntries.length < items.length && (
              <span className="text-[var(--cds-text-muted)]">
                {" "}· 叠放为 {displayEntries.length} 组
              </span>
            )}
          </span>
          <div className="flex items-center gap-1.5 border-l border-[var(--cds-alpha-2)] pl-3">
            <button
              type="button"
              onClick={onSelectAll}
              className="cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              <CheckSquare className="w-3.5 h-3.5" /> 全选
            </button>
            <button
              type="button"
              onClick={onInvertSelection}
              className="cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
            >
              <Square className="w-3.5 h-3.5" /> 反选
            </button>

            {burstGroupCount > 0 && (
              <>
                <button
                  type="button"
                  onClick={onToggleBurstStacking}
                  title="自动将拍摄间隔 ≤ 2 秒的同机连拍归为折叠组"
                  className={`cds-btn-squish inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg text-[12.5px] cursor-pointer transition-colors ${
                    burstStackingOn
                      ? "bg-[var(--cds-fill-accent)] text-white font-medium"
                      : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                  }`}
                >
                  <Layers className="w-3.5 h-3.5" />
                  连拍叠放 ({burstGroupCount}组)
                </button>
                <button
                  type="button"
                  disabled={analyzingSharpness}
                  onClick={onAnalyzeBurstSharpness}
                  title="扫描连拍组对焦区域微反差，自动标出每组最清晰样张"
                  className={`cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg text-[12.5px] cursor-pointer transition-colors disabled:opacity-50 ${
                    hasSharpnessScores
                      ? "bg-amber-500 text-stone-950 font-semibold shadow-xs"
                      : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                  }`}
                >
                  {analyzingSharpness ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <Sparkles className="w-3.5 h-3.5" />
                  )}
                  {analyzingSharpness
                    ? "锐度评测中…"
                    : hasSharpnessScores
                    ? "已评最佳锐度"
                    : "锐度推荐"}
                </button>
              </>
            )}
          </div>
        </div>

        <div className="flex items-center gap-2 shrink-0 text-[12.5px]">
          <span>缩略图</span>
          <input
            type="range"
            aria-label="网格缩略图大小"
            min={136}
            max={260}
            step={4}
            value={cardMinWidth}
            onChange={(e) => setCardMinWidth(Number(e.target.value))}
            className="w-24 accent-[var(--cds-fill-accent)] cursor-pointer"
          />
        </div>
      </div>

      {/* Virtualized Scroll Grid */}
      <div
        ref={containerRef}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
        className="cds-scroll-fade-y flex-1 overflow-y-auto"
      >
        <div
          className="relative w-full"
          style={{ height: `${layout.totalHeight}px` }}
        >
          {visibleIndices.map((idx) => {
            const entry = displayEntries[idx];
            const item = entry.item;
            const row = Math.floor(idx / layout.cols);
            const col = idx % layout.cols;
            const top = PAD_TOP + row * layout.rowStride;
            const left = PAD_X + col * (layout.cardWidth + GAP);

            const isPrimary =
              item.id === selectedId ||
              (entry.burstCollapsed &&
                entry.burstMembers.some((m) => m.id === selectedId));
            const isMultiSelected =
              selectedSet.has(item.id) ||
              (entry.burstCollapsed &&
                entry.burstMembers.some((m) => selectedSet.has(m.id)));
            const isBurst = Boolean(entry.burstId && entry.burstTotal >= 2);
            const isBestSharp = entry.bestSharpnessId === item.id;

            return (
              <div
                key={item.id}
                style={{
                  position: "absolute",
                  top: `${top}px`,
                  left: `${left}px`,
                  width: `${layout.cardWidth}px`,
                  height: `${layout.cardHeight}px`,
                }}
              >
                {entry.burstCollapsed && (
                  <>
                    <div
                      aria-hidden="true"
                      style={{
                        transform: "translate(5px, 5px)",
                        boxShadow: "var(--cds-panel-shadow)",
                      }}
                      className="absolute inset-0 rounded-xl bg-[var(--cds-surface-3)] opacity-60 pointer-events-none"
                    />
                    <div
                      aria-hidden="true"
                      style={{
                        transform: "translate(2.5px, 2.5px)",
                        boxShadow: "var(--cds-panel-shadow)",
                      }}
                      className="absolute inset-0 rounded-xl bg-[var(--cds-surface-3)] opacity-85 pointer-events-none"
                    />
                  </>
                )}
                <div
                  data-cds="Card"
                  onClick={(e) => onSelect(item.id, e)}
                  onDoubleClick={() => onOpenSingle(item.id)}
                  onContextMenu={(e) => onContextMenu(item, e)}
                  style={{
                    boxShadow:
                      isPrimary || isMultiSelected
                        ? undefined
                        : "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border), var(--cds-panel-shadow)",
                  }}
                  className={`group relative w-full h-full rounded-xl overflow-hidden cursor-pointer bg-surface-2 flex flex-col cds-card-interactive ${
                    isPrimary
                      ? "cds-selected-ring"
                      : isMultiSelected
                      ? "cds-multi-ring"
                      : item.status === "reject"
                      ? "opacity-55 hover:opacity-85"
                      : ""
                  }`}
                >
                {/* Thumbnail */}
                <div className="flex-1 w-full relative overflow-hidden bg-[var(--cds-surface-canvas)]">
                  <MediaThumb
                    item={item}
                    className="transition-transform duration-300 ease-out group-hover:scale-[1.03]"
                  />

                  <span className="absolute top-2 left-2 px-2 py-0.5 rounded-md bg-black/70 backdrop-blur-md text-[11.5px] font-mono text-white tracking-tight">
                    {item.media_type === "video"
                      ? "VID"
                      : item.jpg_path && item.raw_path
                      ? "JPG+RAW"
                      : item.raw_path
                      ? "RAW"
                      : "JPG"}
                  </span>

                  {isBurst && entry.burstId && (
                    <div className="absolute top-9.5 left-2 flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          onToggleBurstExpand(entry.burstId!);
                        }}
                        title={
                          entry.burstCollapsed
                            ? "展开连拍叠放查看全部帧"
                            : "折叠此组连拍"
                        }
                        className="px-2 h-6 rounded-md bg-[var(--cds-gray-850)]/88 hover:bg-[var(--cds-gray-900)] text-[11.5px] font-medium text-white flex items-center gap-1 shadow-sm cursor-pointer"
                      >
                        <Layers className="w-3 h-3" />
                        {entry.burstCollapsed
                          ? `连拍 · ${entry.burstTotal}张`
                          : `连拍 ${entry.burstIndex + 1}/${entry.burstTotal}`}
                      </button>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          onCompareBurst(entry.burstMembers);
                        }}
                        title="一键将此组连拍送入并排对比"
                        className="px-2 h-6 rounded-md bg-black/72 hover:bg-black/90 text-[11.5px] text-white flex items-center gap-1 shadow-sm cursor-pointer"
                      >
                        <Columns2 className="w-3 h-3" />
                        对比
                      </button>
                    </div>
                  )}

                  {isBestSharp && (
                    <span
                      title="该组连拍对焦区域锐度最佳"
                      className="absolute bottom-9 right-2 px-2 py-0.5 rounded-md bg-amber-500 text-black text-[11.5px] font-semibold flex items-center gap-1 shadow-sm pointer-events-none"
                    >
                      <Crown className="w-3.5 h-3.5" />
                      最佳锐度
                    </span>
                  )}

                  {item.status !== "pending" && (
                    <span
                      className={`absolute top-2 right-2 w-5.5 h-5.5 rounded-full flex items-center justify-center text-white shadow-sm ${
                        item.status === "keep" ? "bg-emerald-600" : "bg-rose-600"
                      }`}
                    >
                      {item.status === "keep" ? (
                        <Check className="w-3 h-3" />
                      ) : (
                        <X className="w-3 h-3" />
                      )}
                    </span>
                  )}

                  <div className="absolute inset-x-0 bottom-0 p-2 bg-gradient-to-t from-black/78 via-black/38 to-transparent opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity duration-150 flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        title="保留 (P)"
                        aria-label={`保留 ${item.base_name}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          onSetStatus(item.id, "keep");
                        }}
                        className="cds-press w-7 h-7 rounded-full bg-emerald-600 hover:bg-emerald-500 text-white flex items-center justify-center cursor-pointer shadow-sm"
                      >
                        <Check className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        title="去除 (X)"
                        aria-label={`去除 ${item.base_name}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          onSetStatus(item.id, "reject");
                        }}
                        className="cds-press w-7 h-7 rounded-full bg-rose-600 hover:bg-rose-500 text-white flex items-center justify-center cursor-pointer shadow-sm"
                      >
                        <X className="w-3.5 h-3.5" />
                      </button>
                    </div>
                    <button
                      type="button"
                      title="进入大图精审"
                      aria-label={`进入大图精审 ${item.base_name}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onOpenSingle(item.id);
                      }}
                      className="cds-press w-7 h-7 rounded-full bg-black/55 hover:bg-black/75 backdrop-blur-sm shadow-[inset_0_0_0_1px_rgba(255,255,255,0.18)] text-white flex items-center justify-center cursor-pointer"
                    >
                      <Maximize2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>

                {/* Card Footer */}
                <div className="h-[64px] shrink-0 px-3 py-1.5 flex flex-col justify-center gap-1">
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex items-center gap-1.5 min-w-0">
                      {getColorLabelMeta(item.color_label) && (
                        <span
                          title={`色标: ${getColorLabelMeta(item.color_label)!.name}`}
                          className={`w-2.5 h-2.5 rounded-full shrink-0 ${getColorLabelMeta(item.color_label)!.bgClass} ring-1 ring-white/40`}
                        />
                      )}
                      <span className="text-[13px] font-medium text-[var(--cds-text-primary)] truncate">
                        {item.base_name}
                      </span>
                    </div>
                    <div className="flex items-center gap-1.5 shrink-0">
                      {item.rating > 0 && (
                        <span className="font-mono text-[12px] font-semibold text-[var(--cds-status-warn)] tabular-nums">
                          ★{item.rating}
                        </span>
                      )}
                      <span className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">
                        {formatSizeShort(item.file_size)}
                      </span>
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5 h-5 overflow-hidden">
                    {item.tags.slice(0, 3).map((tag) => (
                      <span
                        key={tag}
                        className="px-1.5 py-0.5 rounded bg-[var(--cds-alpha-1)] text-[11.5px] text-[var(--cds-text-secondary)] truncate"
                      >
                        #{tag}
                      </span>
                    ))}
                  </div>
                </div>
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
