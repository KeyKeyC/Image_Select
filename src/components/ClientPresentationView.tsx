import { useCallback, useEffect, useRef, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Heart, Loader2, LogOut, Pause, Play, Repeat, ZoomIn, ZoomOut } from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";
import { nextSlide } from "../utils/presentation";
import { buildCssTransform, normalizeRotation } from "../utils/transform";

interface ClientPresentationViewProps {
  items: MediaItem[];
  selectionOnly: boolean;
  saveFailed: boolean;
  activeIndex: number;
  activeItem: MediaItem | null;
  previewSrc: string | null;
  previewFailed: boolean;
  onRetryRaw: (path: string) => void;
  onShow: (index: number) => void;
  onTogglePick: (id: string, nextStatus: MediaStatus) => void;
  onExit: () => void;
}

const MIN_CLIENT_SCALE = 1;
const MAX_CLIENT_SCALE = 5;
const INTERVALS = [2, 3, 5, 8];

export function ClientPresentationView({
  items,
  selectionOnly,
  saveFailed,
  activeIndex,
  activeItem,
  previewSrc,
  previewFailed,
  onRetryRaw,
  onShow,
  onTogglePick,
  onExit,
}: ClientPresentationViewProps) {
  const [scale, setScale] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [seconds, setSeconds] = useState(5);
  const [loop, setLoop] = useState(false);
  const [ready, setReady] = useState<string | null>(null);
  const [broken, setBroken] = useState<string | null>(null);
  const surface = useRef<HTMLDivElement | null>(null);
  const show = useRef(onShow);
  show.current = onShow;

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const scaleRef = useRef<number>(scale);
  const panRef = useRef<{ x: number; y: number }>(pan);
  const canWheelZoomRef = useRef<boolean>(false);
  canWheelZoomRef.current = activeItem?.media_type === "image" && Boolean(previewSrc);
  const activeRotationRef = useRef<number | undefined>(activeItem?.rotation);
  activeRotationRef.current = activeItem?.rotation;
  const cleanupWindowDragRef = useRef<(() => void) | null>(null);
  const dragRef = useRef<{
    active: boolean;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
  }>({ active: false, startX: 0, startY: 0, origX: 0, origY: 0 });

  const resetZoom = useCallback(() => {
    cleanupWindowDragRef.current?.();
    scaleRef.current = 1;
    panRef.current = { x: 0, y: 0 };
    setScale(1);
    setPan({ x: 0, y: 0 });
    dragRef.current.active = false;
    setDragging(false);
  }, []);

  useEffect(() => {
    resetZoom();
  }, [activeItem?.id, resetZoom]);

  useEffect(() => {
    return () => {
      cleanupWindowDragRef.current?.();
    };
  }, []);

  const clampPanForScale = useCallback(
    (nextX: number, nextY: number, nextScale: number) => {
      if (!viewportRef.current || !imgRef.current || nextScale <= 1.02) {
        return { x: 0, y: 0 };
      }
      const vp = viewportRef.current.getBoundingClientRect();
      const normRot = normalizeRotation(activeRotationRef.current);
      const isSideways = normRot === 90 || normRot === 270;
      const rawW = imgRef.current.offsetWidth;
      const rawH = imgRef.current.offsetHeight;
      const baseW = isSideways ? rawH : rawW;
      const baseH = isSideways ? rawW : rawH;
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
        scaleRef.current = clampedScale;
        setScale(clampedScale);
        return;
      }
      const curScale = scaleRef.current;
      const curPan = panRef.current;
      const vp = viewportRef.current.getBoundingClientRect();
      const centerX = vp.left + vp.width / 2;
      const centerY = vp.top + vp.height / 2;
      const offsetX = clientX !== undefined ? clientX - centerX : 0;
      const offsetY = clientY !== undefined ? clientY - centerY : 0;
      const ratio = clampedScale / curScale;
      const rawX = offsetX - (offsetX - curPan.x) * ratio;
      const rawY = offsetY - (offsetY - curPan.y) * ratio;
      const nextPan = clampPanForScale(rawX, rawY, clampedScale);

      scaleRef.current = clampedScale;
      panRef.current = nextPan;
      setScale(clampedScale);
      setPan(nextPan);
    },
    [clampPanForScale, resetZoom]
  );

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const handleWheel = (e: WheelEvent) => {
      if (!canWheelZoomRef.current) return;
      e.preventDefault();
      setPlaying(false);
      const factor = Math.exp(-e.deltaY * 0.0024);
      applyAnchorZoom(scaleRef.current * factor, e.clientX, e.clientY);
    };
    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => el.removeEventListener("wheel", handleWheel);
  }, [applyAnchorZoom]);

  const isZoomed = scale > 1.02;
  const pickedCount = items.filter((i) => i.status === "keep").length;
  const isPicked = activeItem?.status === "keep";
  const imageFailed = !!previewSrc && broken === previewSrc;
  const canPlay = items.length > 1 && activeItem?.media_type === "image" && !previewFailed && !imageFailed;

  useEffect(() => {
    const previous = document.activeElement;
    surface.current?.focus({ preventScroll: true });
    const pause = () => setPlaying(false);
    const visibility = () => { if (document.hidden) pause(); };
    window.addEventListener("blur", pause);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      window.removeEventListener("blur", pause);
      document.removeEventListener("visibilitychange", visibility);
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    if (!playing) return;
    const next = nextSlide(activeIndex, items.length, loop);
    if (!canPlay || next === null || isZoomed) {
      setPlaying(false);
      return;
    }
    // Give even a slow RAW preview its entire viewing interval.
    if (!previewSrc || ready !== previewSrc || !imgRef.current?.naturalWidth) return;
    const timer = window.setTimeout(() => show.current(next), seconds * 1000);
    return () => window.clearTimeout(timer);
  }, [activeIndex, canPlay, isZoomed, items.length, loop, playing, previewSrc, ready, seconds]);

  function togglePlay() {
    if (!canPlay || playing) {
      setPlaying(false);
      return;
    }
    resetZoom();
    if (!loop && activeIndex === items.length - 1) onShow(0);
    setPlaying(true);
  }

  function navigate(delta: number) {
    setPlaying(false);
    onShow(activeIndex + delta);
  }

  function pick() {
    setPlaying(false);
    if (activeItem) onTogglePick(activeItem.id, isPicked ? "pending" : "keep");
  }

  function keyDown(e: KeyboardEvent) {
    if (e.isComposing || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "Escape" || e.key === "Tab") {
      if (!e.repeat) onExit();
    } else if (e.key === "ArrowRight") navigate(1);
    else if (e.key === "ArrowLeft") navigate(-1);
    else if (e.key === "1" || e.key.toLowerCase() === "p") {
      if (!e.repeat) pick();
    } else if (e.key === " " && activeItem?.media_type === "image") {
      if (!e.repeat) togglePlay();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  // A click on the final "next" button disables it, moving focus to the body.
  // Keep the presentation shortcuts active until the view actually closes.
  useEffect(() => {
    window.addEventListener("keydown", keyDown, true);
    return () => window.removeEventListener("keydown", keyDown, true);
  });

  return (
    <div ref={surface} tabIndex={-1} role="dialog" aria-modal="true" aria-label="客户选片演示"
      className="fixed inset-0 z-50 bg-[#0a0a09] text-white flex flex-col select-none outline-none">
      {saveFailed && <p role="alert" className="absolute bottom-24 left-1/2 -translate-x-1/2 z-20 rounded-xl bg-black/80 text-amber-200 text-sm px-4 py-2">
        修改尚未完整保存，请退出演示后重试。
      </p>}
      {/* Subtle Top-right Counter & Exit */}
      <div className="absolute top-4 right-5 z-20 flex items-center gap-2.5">
        <div className="px-4 h-9 rounded-full bg-[#1a1a19]/78 backdrop-blur-md shadow-[inset_0_0_0_1px_rgba(255,255,255,0.14)] text-[13.5px] text-white/90 flex items-center gap-2.5">
          <span>{selectionOnly ? "客户选片 · 仅选中" : "客户选片模式"}</span>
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
            onClick={() => { setPlaying(false); if (isZoomed) resetZoom(); else applyAnchorZoom(2.2); }}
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
        onMouseDown={(e) => {
          if (e.button !== 0 || activeItem?.media_type !== "image" || !isZoomed) return;
          dragRef.current = {
            active: true,
            startX: e.clientX,
            startY: e.clientY,
            origX: panRef.current.x,
            origY: panRef.current.y,
          };
          setDragging(true);

          cleanupWindowDragRef.current?.();
          const handleWindowMove = (ev: MouseEvent) => {
            if (!dragRef.current.active) return;
            const dx = ev.clientX - dragRef.current.startX;
            const dy = ev.clientY - dragRef.current.startY;
            const nextPan = clampPanForScale(
              dragRef.current.origX + dx,
              dragRef.current.origY + dy,
              scaleRef.current
            );
            panRef.current = nextPan;
            setPan(nextPan);
          };
          const stopDrag = () => {
            cleanupWindowDragRef.current?.();
            dragRef.current.active = false;
            setDragging(false);
          };
          window.addEventListener("mousemove", handleWindowMove);
          window.addEventListener("mouseup", stopDrag);
          window.addEventListener("blur", stopDrag);
          cleanupWindowDragRef.current = () => {
            window.removeEventListener("mousemove", handleWindowMove);
            window.removeEventListener("mouseup", stopDrag);
            window.removeEventListener("blur", stopDrag);
            cleanupWindowDragRef.current = null;
          };
        }}
        onDoubleClick={(e) => {
          if (activeItem?.media_type !== "image" || !previewSrc) return;
          setPlaying(false);
          if (isZoomed) resetZoom();
          else applyAnchorZoom(2.2, e.clientX, e.clientY);
        }}
      >
        {!activeItem ? (
          <p className="text-sm text-white/50">当前没有可展示的成片</p>
        ) : activeItem.media_type === "video" ? (
          previewSrc ? (
            (() => {
              const normRot = normalizeRotation(activeItem.rotation);
              const isSideways = normRot === 90 || normRot === 270;
              const mediaTransform = buildCssTransform(normRot, activeItem.flip_h, activeItem.flip_v);
              return (
                <div
                  style={isSideways ? { containerType: "size" } : undefined}
                  className="w-full h-full flex items-center justify-center"
                >
                  <video
                    key={activeItem.id}
                    src={previewSrc}
                    controls
                    style={{
                      transform: mediaTransform,
                      ...(isSideways
                        ? { maxWidth: "100cqh", maxHeight: "100cqw", width: "auto", height: "auto" }
                        : undefined),
                    }}
                    className="max-h-full max-w-full rounded-lg shadow-2xl outline-none"
                  />
                </div>
              );
            })()
          ) : (
            <p className="text-xs text-white/50">视频无法加载</p>
          )
        ) : imageFailed ? (
          <p className="text-sm text-white/65" role="status">当前照片无法显示，已暂停演示。请切换到下一张。</p>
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
                  key={previewSrc}
                  ref={imgRef}
                  src={previewSrc}
                  alt="客户预览"
                  draggable={false}
                  onLoad={() => { setReady(previewSrc); setBroken(null); }}
                  onError={() => { setPlaying(false); setReady(null); setBroken(previewSrc); }}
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
        ) : previewFailed && activeItem.raw_path ? (
          <button
            type="button"
            className="text-white/80 underline text-sm cursor-pointer"
            onClick={() => onRetryRaw(activeItem.raw_path!)}
          >
            预览加载失败，点击重试
          </button>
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
        <div className="pb-6 flex items-center justify-center z-20 gap-3">
          {items.length > 1 && (
            <div className="h-13 px-3 rounded-full bg-[#1a1a19]/80 shadow-[inset_0_0_0_1px_rgba(255,255,255,0.16)] flex items-center gap-1 text-[13px]">
              <button type="button" disabled={!canPlay} onClick={togglePlay}
                aria-label={playing ? "暂停幻灯片" : "播放幻灯片"}
                title="空格播放或暂停，遇到视频、选片或缩放时暂停"
                className="cds-press flex items-center gap-1.5 h-9 px-3 hover:bg-white/10 rounded-full disabled:opacity-40 cursor-pointer">
                {playing ? <Pause size={16} /> : <Play size={16} />}
                {playing ? "暂停" : "幻灯片"}
              </button>
              <button type="button" aria-label="切换播放间隔" title="切换间隔，支持 2、3、5、8 秒"
                onClick={() => setSeconds(INTERVALS[(INTERVALS.indexOf(seconds) + 1) % INTERVALS.length])}
                className="cds-press px-2.5 h-9 rounded-full hover:bg-white/10 cursor-pointer tabular-nums">{seconds} 秒</button>
              <button type="button" aria-label="循环播放" aria-pressed={loop} title={loop ? "已开启循环" : "播至最后一张停止"}
                onClick={() => setLoop(value => !value)}
                className="cds-press w-9 h-9 flex items-center justify-center rounded-full text-white/70 hover:bg-white/10 aria-pressed:text-emerald-300 aria-pressed:bg-emerald-500/15 cursor-pointer">
                <Repeat size={16} />
              </button>
            </div>
          )}
          <div className="h-13 px-3.5 rounded-full bg-[#1a1a19]/80 backdrop-blur-xl shadow-[inset_0_0_0_1px_rgba(255,255,255,0.16),0_12px_32px_rgba(0,0,0,0.65)] flex items-center gap-2.5">
            <button
              type="button"
              aria-label="上一张"
              onClick={() => navigate(-1)}
              disabled={activeIndex <= 0}
              className="cds-press w-9.5 h-9.5 rounded-full hover:bg-white/15 disabled:opacity-25 flex items-center justify-center cursor-pointer"
              title="上一张 (←)"
            >
              <ChevronLeft className="w-5 h-5" />
            </button>

            <button
              type="button"
              onClick={pick}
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
              onClick={() => navigate(1)}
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
