import { useCallback, useEffect, useRef, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Heart, Loader2, LogOut, ZoomIn, ZoomOut } from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";
import { buildCssTransform, normalizeRotation } from "../utils/transform";

interface ClientPresentationViewProps {
  items: MediaItem[];
  activeIndex: number;
  activeItem: MediaItem | null;
  previewSrc: string | null;
  onPrev: () => void;
  onNext: () => void;
  onTogglePick: (id: string, nextStatus: MediaStatus) => void;
  onExit: () => void;
}

const MIN_CLIENT_SCALE = 1;
const MAX_CLIENT_SCALE = 5;

export function ClientPresentationView({
  items,
  activeIndex,
  activeItem,
  previewSrc,
  onPrev,
  onNext,
  onTogglePick,
  onExit,
}: ClientPresentationViewProps) {
  const [scale, setScale] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const dragRef = useRef<{
    active: boolean;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
  }>({ active: false, startX: 0, startY: 0, origX: 0, origY: 0 });

  const resetZoom = useCallback(() => {
    setScale(1);
    setPan({ x: 0, y: 0 });
    dragRef.current.active = false;
    setDragging(false);
  }, []);

  useEffect(() => {
    resetZoom();
  }, [activeItem?.id, resetZoom]);

  const clampPanForScale = useCallback(
    (nextX: number, nextY: number, nextScale: number) => {
      if (!viewportRef.current || !imgRef.current || nextScale <= 1.02) {
        return { x: 0, y: 0 };
      }
      const vp = viewportRef.current.getBoundingClientRect();
      const baseW = imgRef.current.offsetWidth;
      const baseH = imgRef.current.offsetHeight;
      const maxTx = Math.max(0, (baseW * nextScale - vp.width) / 2);
      const maxTy = Math.max(0, (baseH * nextScale - vp.height) / 2);
      return {
        x: Math.max(-maxTx, Math.min(maxTx, nextX)),
        y: Math.max(-maxTy, Math.min(maxTy, nextY)),
      };
    },
    []
  );

  const applyAnchorZoom = useCallback(
    (targetScale: number, clientX?: number, clientY?: number) => {
      const clampedScale = Math.min(
        MAX_CLIENT_SCALE,
        Math.max(MIN_CLIENT_SCALE, targetScale)
      );
      if (clampedScale <= 1.02) {
        resetZoom();
        return;
      }
      if (!viewportRef.current) {
        setScale(clampedScale);
        return;
      }
      const vp = viewportRef.current.getBoundingClientRect();
      const centerX = vp.left + vp.width / 2;
      const centerY = vp.top + vp.height / 2;
      const offsetX = clientX !== undefined ? clientX - centerX : 0;
      const offsetY = clientY !== undefined ? clientY - centerY : 0;
      const ratio = clampedScale / scale;
      const rawX = offsetX - (offsetX - pan.x) * ratio;
      const rawY = offsetY - (offsetY - pan.y) * ratio;

      setScale(clampedScale);
      setPan(clampPanForScale(rawX, rawY, clampedScale));
    },
    [scale, pan, clampPanForScale, resetZoom]
  );

  const isZoomed = scale > 1.04;
  const pickedCount = items.filter((i) => i.status === "keep").length;
  const isPicked = activeItem?.status === "keep";

  return (
    <div className="fixed inset-0 z-50 bg-[#0a0a09] text-white flex flex-col select-none">
      {/* Subtle Top-right Counter & Exit */}
      <div className="absolute top-4 right-5 z-20 flex items-center gap-2.5">
        <div className="px-4 h-9 rounded-full bg-[#1a1a19]/78 backdrop-blur-md shadow-[inset_0_0_0_1px_rgba(255,255,255,0.14)] text-[13.5px] text-white/90 flex items-center gap-2.5">
          <span>客户选片模式</span>
          <span className="text-white/40">|</span>
          <span className="font-mono tabular-nums">
            {items.length > 0 ? `${activeIndex + 1} / ${items.length}` : "0 / 0"}
          </span>
          <span className="text-emerald-400 font-medium tabular-nums">
            已挑 {pickedCount} 张
          </span>
        </div>
        {activeItem?.media_type === "image" && (
          <button
            type="button"
            onClick={() => (isZoomed ? resetZoom() : applyAnchorZoom(2.2))}
            title="双击或滚轮也可缩放细节，放大后可拖拽平移"
            className="cds-press h-9 px-3.5 rounded-full bg-[#1a1a19]/78 hover:bg-[#2c2c2a]/90 backdrop-blur-md shadow-[inset_0_0_0_1px_rgba(255,255,255,0.14)] text-[13.5px] text-white flex items-center gap-1.5 cursor-pointer tabular-nums"
          >
            {isZoomed ? <ZoomOut className="w-4 h-4" /> : <ZoomIn className="w-4 h-4" />}
            {isZoomed ? `适应屏幕 (${Math.round(scale * 100)}%)` : "查看细节"}
          </button>
        )}
        <button
          type="button"
          onClick={onExit}
          className="cds-press h-9 px-3.5 rounded-full bg-[#1a1a19]/78 hover:bg-[#2c2c2a]/90 backdrop-blur-md shadow-[inset_0_0_0_1px_rgba(255,255,255,0.14)] text-[13.5px] text-white flex items-center gap-1.5 cursor-pointer"
        >
          <LogOut className="w-4 h-4" />
          退出 (Tab / Esc)
        </button>
      </div>

      {/* Main Clean Image Canvas (Zero filenames, zero file paths, zero clutter) */}
      <div
        ref={viewportRef}
        className={`flex-1 relative flex items-center justify-center p-6 sm:p-10 min-h-0 overflow-hidden ${
          activeItem?.media_type === "image"
            ? isZoomed
              ? dragging
                ? "cursor-grabbing"
                : "cursor-grab"
              : "cursor-zoom-in"
            : ""
        }`}
        onWheel={(e) => {
          if (activeItem?.media_type !== "image" || !previewSrc) return;
          e.preventDefault();
          const factor = Math.exp(-e.deltaY * 0.0024);
          applyAnchorZoom(scale * factor, e.clientX, e.clientY);
        }}
        onMouseDown={(e) => {
          if (activeItem?.media_type !== "image" || !isZoomed) return;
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
          const dx = e.clientX - dragRef.current.startX;
          const dy = e.clientY - dragRef.current.startY;
          setPan(
            clampPanForScale(
              dragRef.current.origX + dx,
              dragRef.current.origY + dy,
              scale
            )
          );
        }}
        onMouseUp={() => {
          dragRef.current.active = false;
          setDragging(false);
        }}
        onMouseLeave={() => {
          dragRef.current.active = false;
          setDragging(false);
        }}
        onDoubleClick={(e) => {
          if (activeItem?.media_type !== "image" || !previewSrc) return;
          if (isZoomed) resetZoom();
          else applyAnchorZoom(2.2, e.clientX, e.clientY);
        }}
      >
        {!activeItem ? (
          <p className="text-sm text-white/50">当前没有可展示的成片</p>
        ) : activeItem.media_type === "video" ? (
          previewSrc ? (
            <video
              key={activeItem.id}
              src={previewSrc}
              controls
              style={{
                transform: buildCssTransform(activeItem.rotation, activeItem.flip_h, activeItem.flip_v),
              }}
              className="max-h-full max-w-full rounded-lg shadow-2xl outline-none"
            />
          ) : (
            <p className="text-xs text-white/50">视频无法加载</p>
          )
        ) : previewSrc ? (
          (() => {
            const normRot = normalizeRotation(activeItem.rotation);
            const isSideways = normRot === 90 || normRot === 270;
            const mediaTransform = buildCssTransform(normRot, activeItem.flip_h, activeItem.flip_v);
            return (
              <div
                style={{
                  transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${scale})`,
                  transition: dragging
                    ? "none"
                    : "transform 160ms cubic-bezier(0.16, 1, 0.3, 1)",
                  ...(isSideways ? { containerType: "size" } : undefined),
                }}
                className="w-full h-full flex items-center justify-center pointer-events-none"
              >
                <img
                  ref={imgRef}
                  src={previewSrc}
                  alt="客户预览"
                  draggable={false}
                  style={{
                    transform: mediaTransform,
                    ...(isSideways
                      ? { maxWidth: "100cqh", maxHeight: "100cqw", width: "auto", height: "auto" }
                      : undefined),
                  }}
                  className="max-h-full max-w-full object-contain rounded-sm shadow-2xl pointer-events-none"
                />
              </div>
            );
          })()
        ) : (
          <div className="flex flex-col items-center gap-2 text-white/60 text-xs">
            <Loader2 className="w-6 h-6 text-[var(--cds-text-accent)] animate-spin" />
            <span>正在加载成片预览…</span>
          </div>
        )}

        {isZoomed && (
          <div className="absolute bottom-3 right-5 px-3.5 h-7.5 rounded-full bg-[#1a1a19]/80 backdrop-blur-md shadow-[inset_0_0_0_1px_rgba(255,255,255,0.12)] text-[12.5px] text-white/85 flex items-center pointer-events-none">
            拖拽平移 · 滚轮缩放 · 双击还原
          </div>
        )}
      </div>

      {/* Clean Floating Client Pick Dock */}
      {activeItem && (
        <div className="pb-6 flex items-center justify-center z-20">
          <div className="h-13 px-3.5 rounded-full bg-[#1a1a19]/80 backdrop-blur-xl shadow-[inset_0_0_0_1px_rgba(255,255,255,0.16),0_12px_32px_rgba(0,0,0,0.65)] flex items-center gap-2.5">
            <button
              type="button"
              aria-label="上一张"
              onClick={onPrev}
              disabled={activeIndex <= 0}
              className="cds-press w-9.5 h-9.5 rounded-full hover:bg-white/15 disabled:opacity-25 flex items-center justify-center cursor-pointer"
              title="上一张 (←)"
            >
              <ChevronLeft className="w-5 h-5" />
            </button>

            <button
              type="button"
              onClick={() =>
                onTogglePick(activeItem.id, isPicked ? "pending" : "keep")
              }
              className={`cds-press h-9.5 px-6 rounded-full text-[14px] font-medium flex items-center gap-2 cursor-pointer transition-colors ${
                isPicked
                  ? "bg-emerald-600 hover:bg-emerald-500 text-white shadow-lg"
                  : "bg-white/14 hover:bg-emerald-600 text-white"
              }`}
            >
              {isPicked ? (
                <>
                  <Check className="w-4 h-4" />
                  <span>已选中这张 (P)</span>
                </>
              ) : (
                <>
                  <Heart className="w-4 h-4" />
                  <span>我喜欢这张 (P)</span>
                </>
              )}
            </button>

            <button
              type="button"
              aria-label="下一张"
              onClick={onNext}
              disabled={activeIndex >= items.length - 1}
              className="cds-press w-9 h-9 rounded-full hover:bg-white/15 disabled:opacity-25 flex items-center justify-center cursor-pointer"
              title="下一张 (→)"
            >
              <ChevronRight className="w-5 h-5" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
