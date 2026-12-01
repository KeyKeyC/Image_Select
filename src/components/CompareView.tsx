import { useRef, useState } from "react";
import { Check, Loader2, RotateCcw, X, ZoomIn, ZoomOut } from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";

interface CompareViewProps {
  items: MediaItem[];
  resolvePreviewSrc: (item: MediaItem) => string | null;
  onSetStatus: (id: string, status: MediaStatus) => void;
  onOpenSingle: (id: string) => void;
}

export function CompareView({
  items,
  resolvePreviewSrc,
  onSetStatus,
  onOpenSingle,
}: CompareViewProps) {
  const [scale, setScale] = useState<number>(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState<boolean>(false);
  const dragRef = useRef<{
    active: boolean;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
  }>({ active: false, startX: 0, startY: 0, origX: 0, origY: 0 });

  const shown = items.slice(0, 4);
  const gridCols = shown.length <= 2 ? "grid-cols-2" : "grid-cols-2 grid-rows-2";

  const resetView = () => {
    setScale(1);
    setPan({ x: 0, y: 0 });
  };

  if (shown.length < 2) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center gap-2 text-xs text-[var(--cds-text-muted)] bg-[var(--cds-surface-canvas)]">
        <p>需要至少 2 项素材才能并排对比</p>
        <p>在网格或胶片条按住 Ctrl / Shift 选择 2~4 张照片，再切换至并排对比</p>
      </div>
    );
  }

  return (
    <div className="flex-1 relative flex flex-col bg-[var(--cds-surface-canvas)] overflow-hidden">
      {/* Top Sync Zoom Controls */}
      <div className="liquid-glass-clear absolute top-3 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2 px-3 h-8 rounded-full text-xs">
        <span className="text-[var(--cds-text-secondary)]">
          同步对比 ({shown.length} 项)
        </span>
        <span className="text-[var(--cds-text-muted)] border-l border-[var(--cds-alpha-2)] pl-2 tabular-nums">
          {Math.round(scale * 100)}%
        </span>
        <button
          type="button"
          onClick={() => setScale((s) => Math.min(5, +(s * 1.4).toFixed(2)))}
          className="cds-press w-6 h-6 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center cursor-pointer"
          title="同步放大"
        >
          <ZoomIn className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          onClick={() =>
            scale > 1.2
              ? setScale((s) => Math.max(1, +(s / 1.4).toFixed(2)))
              : resetView()
          }
          className="cds-press w-6 h-6 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center cursor-pointer"
          title="同步缩小"
        >
          <ZoomOut className="w-3.5 h-3.5" />
        </button>
        {scale > 1.02 && (
          <button
            type="button"
            onClick={resetView}
            className="cds-press px-2 h-6 rounded-full bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[11px] flex items-center gap-1 cursor-pointer"
          >
            <RotateCcw className="w-3 h-3" /> 复位
          </button>
        )}
      </div>

      {/* Synchronized Panels */}
      <div className={`flex-1 grid ${gridCols} gap-2 p-3 pt-12 min-h-0`}>
        {shown.map((item) => {
          const src = resolvePreviewSrc(item);
          return (
            <div
              key={item.id}
              onWheel={(e) => {
                e.preventDefault();
                const next = Math.min(
                  5,
                  Math.max(1, scale * Math.exp(-e.deltaY * 0.0025))
                );
                if (next <= 1.02) {
                  resetView();
                } else {
                  setScale(next);
                }
              }}
              onMouseDown={(e) => {
                if (scale <= 1.02) return;
                dragRef.current = {
                  active: true,
                  startX: e.clientX,
                  startY: e.clientY,
                  origX: pan.x,
                  origY: pan.y,
                };
                setDragging(true);
              }}
              onMouseMove={(e) => {
                if (!dragRef.current.active) return;
                setPan({
                  x: dragRef.current.origX + (e.clientX - dragRef.current.startX),
                  y: dragRef.current.origY + (e.clientY - dragRef.current.startY),
                });
              }}
              onMouseUp={() => {
                dragRef.current.active = false;
                setDragging(false);
              }}
              onMouseLeave={() => {
                dragRef.current.active = false;
                setDragging(false);
              }}
              onDoubleClick={() => {
                if (scale > 1.05) resetView();
                else setScale(2.4);
              }}
              className={`relative rounded-xl overflow-hidden bg-black/40 border border-[var(--cds-alpha-2)] flex items-center justify-center ${
                scale > 1.02
                  ? dragging
                    ? "cursor-grabbing"
                    : "cursor-grab"
                  : "cursor-zoom-in"
              }`}
            >
              {/* Top-left filename + status */}
              <div className="liquid-glass-clear absolute top-2.5 left-2.5 z-10 px-2.5 h-7 rounded-full flex items-center gap-1.5 text-[11px]">
                <span className="font-medium text-[var(--cds-text-primary)] truncate max-w-[140px]">
                  {item.base_name}
                </span>
                <span className="text-[10px] font-mono text-[var(--cds-text-muted)]">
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
              <div className="liquid-glass-clear absolute top-2.5 right-2.5 z-10 px-1.5 h-7 rounded-full flex items-center gap-1">
                <button
                  type="button"
                  title="保留此张"
                  onClick={(e) => {
                    e.stopPropagation();
                    onSetStatus(item.id, item.status === "keep" ? "pending" : "keep");
                  }}
                  className={`cds-press w-5 h-5 rounded-full flex items-center justify-center cursor-pointer ${
                    item.status === "keep"
                      ? "bg-emerald-600 text-white"
                      : "hover:bg-emerald-600/25 text-emerald-500"
                  }`}
                >
                  <Check className="w-3 h-3" />
                </button>
                <button
                  type="button"
                  title="去除此张"
                  onClick={(e) => {
                    e.stopPropagation();
                    onSetStatus(item.id, item.status === "reject" ? "pending" : "reject");
                  }}
                  className={`cds-press w-5 h-5 rounded-full flex items-center justify-center cursor-pointer ${
                    item.status === "reject"
                      ? "bg-rose-600 text-white"
                      : "hover:bg-rose-600/25 text-rose-500"
                  }`}
                >
                  <X className="w-3 h-3" />
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenSingle(item.id);
                  }}
                  className="px-1.5 text-[10px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                >
                  精审
                </button>
              </div>

              {item.media_type === "video" ? (
                src ? (
                  <video
                    src={src}
                    controls
                    className="max-h-full max-w-full object-contain"
                  />
                ) : (
                  <div className="text-xs text-[var(--cds-text-muted)]">
                    无法加载视频
                  </div>
                )
              ) : src ? (
                <img
                  src={src}
                  alt={item.base_name}
                  draggable={false}
                  style={{
                    transform: `translate(${pan.x}px, ${pan.y}px) scale(${scale})`,
                    transition: dragging
                      ? "none"
                      : "transform 150ms var(--cds-ease-swift)",
                  }}
                  className="max-h-full max-w-full object-contain select-none"
                />
              ) : (
                <div className="flex flex-col items-center gap-1.5 text-xs text-[var(--cds-text-muted)]">
                  <Loader2 className="w-5 h-5 text-[#c6613f] animate-spin" />
                  <span>正在提取预览…</span>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
