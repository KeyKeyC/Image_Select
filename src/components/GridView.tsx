import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { Check, CheckSquare, Maximize2, Square, X } from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";
import { MediaThumb } from "./MediaThumb";

interface GridViewProps {
  items: MediaItem[];
  totalCount: number;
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

const GAP = 14;
const PAD_X = 20;
const PAD_TOP = 12;
const PAD_BOTTOM = 84;
const FOOTER_HEIGHT = 56;
const OVERSCAN_ROWS = 2;

function formatSizeShort(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function GridView({
  items,
  totalCount,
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
    const totalRows = Math.ceil(items.length / cols);
    const totalHeight =
      PAD_TOP + Math.max(0, totalRows * rowStride - GAP) + PAD_BOTTOM;

    return { cols, cardWidth, cardHeight, rowStride, totalRows, totalHeight };
  }, [viewport.width, items.length, cardMinWidth]);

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
    const idx = items.findIndex((i) => i.id === selectedId);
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
  }, [selectedId, items, layout.cols, layout.rowStride, layout.cardHeight]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const visibleIndices = useMemo(() => {
    const indices: number[] = [];
    if (layout.totalRows === 0 || endRow < startRow) return indices;
    const startIdx = startRow * layout.cols;
    const endIdx = Math.min(items.length - 1, (endRow + 1) * layout.cols - 1);
    for (let i = startIdx; i <= endIdx; i++) {
      indices.push(i);
    }
    return indices;
  }, [startRow, endRow, layout.cols, layout.totalRows, items.length]);

  return (
    <div className="flex-1 flex flex-col min-h-0 bg-[var(--cds-surface-1)]">
      {/* Compact Grid Context Bar */}
      <div className="h-9 shrink-0 px-5 border-b border-[var(--cds-alpha-1)] flex items-center justify-between text-[11px] text-[var(--cds-text-muted)]">
        <div className="flex items-center gap-3">
          <span className="tabular-nums">
            显示 <strong className="text-[var(--cds-text-primary)] font-medium">{items.length}</strong> / {totalCount} 项
          </span>
          <div className="flex items-center gap-1.5 border-l border-[var(--cds-alpha-2)] pl-3">
            <button
              type="button"
              onClick={onSelectAll}
              className="cds-press inline-flex items-center gap-1 px-2 h-6 rounded-md bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] cursor-pointer"
            >
              <CheckSquare className="w-3 h-3" /> 全选
            </button>
            <button
              type="button"
              onClick={onInvertSelection}
              className="cds-press inline-flex items-center gap-1 px-2 h-6 rounded-md bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] cursor-pointer"
            >
              <Square className="w-3 h-3" /> 反选
            </button>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <span>缩略图大小</span>
          <input
            type="range"
            aria-label="网格缩略图大小"
            min={136}
            max={260}
            step={4}
            value={cardMinWidth}
            onChange={(e) => setCardMinWidth(Number(e.target.value))}
            className="w-24 accent-[#c6613f] cursor-pointer"
          />
        </div>
      </div>

      {/* Virtualized Scroll Grid */}
      <div
        ref={containerRef}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
        className="flex-1 overflow-y-auto"
      >
        <div
          className="relative w-full"
          style={{ height: `${layout.totalHeight}px` }}
        >
          {visibleIndices.map((idx) => {
            const item = items[idx];
            const row = Math.floor(idx / layout.cols);
            const col = idx % layout.cols;
            const top = PAD_TOP + row * layout.rowStride;
            const left = PAD_X + col * (layout.cardWidth + GAP);

            const isPrimary = item.id === selectedId;
            const isMultiSelected = selectedSet.has(item.id);

            return (
              <div
                key={item.id}
                onClick={(e) => onSelect(item.id, e)}
                onDoubleClick={() => onOpenSingle(item.id)}
                onContextMenu={(e) => onContextMenu(item, e)}
                style={{
                  position: "absolute",
                  top: `${top}px`,
                  left: `${left}px`,
                  width: `${layout.cardWidth}px`,
                  height: `${layout.cardHeight}px`,
                  boxShadow:
                    isPrimary || isMultiSelected
                      ? undefined
                      : "var(--cds-panel-shadow)",
                }}
                className={`group rounded-xl overflow-hidden transition-shadow duration-150 cursor-pointer bg-[var(--cds-surface-2)] flex flex-col ${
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

                  <span className="absolute top-2 left-2 px-1.5 py-0.5 rounded-md bg-black/60 backdrop-blur-md text-[10px] font-mono text-white/95 tracking-tight">
                    {item.media_type === "video"
                      ? "VID"
                      : item.jpg_path && item.raw_path
                      ? "JPG+RAW"
                      : item.raw_path
                      ? "RAW"
                      : "JPG"}
                  </span>

                  {item.status !== "pending" && (
                    <span
                      className={`absolute top-2 right-2 w-5 h-5 rounded-full flex items-center justify-center text-white shadow-sm ${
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

                  <div className="absolute inset-x-0 bottom-0 p-2 bg-gradient-to-t from-black/75 via-black/35 to-transparent opacity-0 group-hover:opacity-100 transition-opacity duration-150 flex items-center justify-between">
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        title="保留 (P)"
                        onClick={(e) => {
                          e.stopPropagation();
                          onSetStatus(item.id, "keep");
                        }}
                        className="cds-press w-6 h-6 rounded-full bg-emerald-600/90 hover:bg-emerald-500 text-white flex items-center justify-center cursor-pointer shadow-sm"
                      >
                        <Check className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        title="去除 (X)"
                        onClick={(e) => {
                          e.stopPropagation();
                          onSetStatus(item.id, "reject");
                        }}
                        className="cds-press w-6 h-6 rounded-full bg-rose-600/90 hover:bg-rose-500 text-white flex items-center justify-center cursor-pointer shadow-sm"
                      >
                        <X className="w-3.5 h-3.5" />
                      </button>
                    </div>
                    <button
                      type="button"
                      title="进入大图精审"
                      onClick={(e) => {
                        e.stopPropagation();
                        onOpenSingle(item.id);
                      }}
                      className="cds-press w-6 h-6 rounded-full bg-white/20 hover:bg-white/35 backdrop-blur-sm text-white flex items-center justify-center cursor-pointer"
                    >
                      <Maximize2 className="w-3 h-3" />
                    </button>
                  </div>
                </div>

                {/* Card Footer */}
                <div className="h-[56px] shrink-0 px-2.5 py-1.5 flex flex-col justify-center gap-1">
                  <div className="flex items-center justify-between gap-1.5">
                    <span className="text-xs font-medium text-[var(--cds-text-primary)] truncate">
                      {item.base_name}
                    </span>
                    <span className="text-[10px] text-[var(--cds-text-muted)] tabular-nums shrink-0">
                      {formatSizeShort(item.file_size)}
                    </span>
                  </div>
                  <div className="flex items-center gap-1 h-4 overflow-hidden">
                    {item.tags.slice(0, 3).map((tag) => (
                      <span
                        key={tag}
                        className="px-1.5 rounded-md bg-[var(--cds-alpha-1)] text-[10px] text-[var(--cds-text-secondary)] truncate"
                      >
                        #{tag}
                      </span>
                    ))}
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
