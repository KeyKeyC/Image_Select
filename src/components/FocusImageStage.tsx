import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Crosshair, Focus, Search, SunMedium, Zap } from "lucide-react";
import type { ExposureBoost, FocusOverlayData, MediaDetails } from "../types";
import { EXPOSURE_BOOST_FILTER } from "../utils/labels";
import { buildCssTransform, normalizeRotation } from "../utils/transform";

export type PeakingColor = "red" | "green" | "amber" | "cyan";
export type PeakingSensitivity = "low" | "medium" | "high";

interface PeakingMap {
  w: number;
  h: number;
  energy: Uint8Array;
}

interface ClippingMap {
  w: number;
  h: number;
  flags: Uint8Array;
}

const PEAKING_COLORS: Record<PeakingColor, [number, number, number]> = {
  red: [239, 68, 68],
  green: [34, 197, 94],
  amber: [245, 158, 11],
  cyan: [34, 211, 238],
};

const SENSITIVITY_THRESHOLD: Record<PeakingSensitivity, number> = {
  high: 28,
  medium: 46,
  low: 72,
};

const peakingCache = new Map<string, PeakingMap>();
const peakingInflight = new Map<string, Promise<PeakingMap>>();
const clippingCache = new Map<string, ClippingMap>();
const clippingInflight = new Map<string, Promise<ClippingMap>>();
const cropCache = new Map<string, string>();
const cropInflight = new Map<string, Promise<string>>();
const focusCache = new Map<string, FocusOverlayData | null>();
const pendingRevokeUrls = new Set<string>();
let focusOverlayEpoch = 0;
let lastIssuedCropUrl: string | null = null;

function isBlobUrlActive(url: string): boolean {
  if (url === lastIssuedCropUrl) return true;
  if (typeof document !== "undefined") {
    const imgs = document.querySelectorAll("img");
    for (let i = 0; i < imgs.length; i++) {
      if (imgs[i].src === url || imgs[i].currentSrc === url) {
        return true;
      }
    }
  }
  return false;
}

function safeRevokeBlobUrl(url: string): void {
  if (isBlobUrlActive(url)) {
    pendingRevokeUrls.add(url);
  } else {
    pendingRevokeUrls.delete(url);
    URL.revokeObjectURL(url);
  }
}

function flushPendingRevokes(): void {
  for (const url of Array.from(pendingRevokeUrls)) {
    if (!isBlobUrlActive(url)) {
      pendingRevokeUrls.delete(url);
      URL.revokeObjectURL(url);
    }
  }
}

export function clearFocusOverlayCaches(): void {
  focusOverlayEpoch += 1;
  lastIssuedCropUrl = null;
  peakingCache.clear();
  peakingInflight.clear();
  clippingCache.clear();
  clippingInflight.clear();
  cropInflight.clear();
  for (const url of cropCache.values()) {
    safeRevokeBlobUrl(url);
  }
  cropCache.clear();
  focusCache.clear();
  flushPendingRevokes();
}

export function getOrFetchFocusCropUrl(
  jpgPath: string | null,
  rawPath: string | null
): Promise<string> {
  flushPendingRevokes();
  const key = `${jpgPath || ""}|${rawPath || ""}`;
  const cached = cropCache.get(key);
  if (cached) {
    cropCache.delete(key);
    cropCache.set(key, cached);
    lastIssuedCropUrl = cached;
    return Promise.resolve(cached);
  }

  const pending = cropInflight.get(key);
  if (pending) return pending;

  const epoch = focusOverlayEpoch;
  const p = invoke<ArrayBuffer>("get_focus_crop_preview", {
    jpgPath,
    rawPath,
    normX: null,
    normY: null,
    cropSize: 280,
  })
    .then((buf) => {
      if (cropInflight.get(key) === p) {
        cropInflight.delete(key);
      }
      const url = URL.createObjectURL(new Blob([buf], { type: "image/jpeg" }));
      lastIssuedCropUrl = url;
      if (epoch === focusOverlayEpoch) {
        if (cropCache.has(key)) {
          const prev = cropCache.get(key);
          cropCache.delete(key);
          if (prev) safeRevokeBlobUrl(prev);
        }
        while (cropCache.size >= 24) {
          const fk = cropCache.keys().next().value;
          if (fk === undefined) break;
          const old = cropCache.get(fk);
          cropCache.delete(fk);
          if (old) safeRevokeBlobUrl(old);
        }
        cropCache.set(key, url);
      } else {
        pendingRevokeUrls.add(url);
      }
      flushPendingRevokes();
      return url;
    })
    .catch((err) => {
      if (cropInflight.get(key) === p) {
        cropInflight.delete(key);
      }
      throw err;
    });

  cropInflight.set(key, p);
  return p;
}

function getOrFetchPeaking(
  jpgPath: string | null,
  rawPath: string | null
): Promise<PeakingMap> {
  const key = `${jpgPath || ""}|${rawPath || ""}`;
  const cached = peakingCache.get(key);
  if (cached) {
    peakingCache.delete(key);
    peakingCache.set(key, cached);
    return Promise.resolve(cached);
  }

  const pending = peakingInflight.get(key);
  if (pending) return pending;

  const epoch = focusOverlayEpoch;
  const p = invoke<ArrayBuffer>("get_focus_peaking_map", {
    jpgPath,
    rawPath,
  })
    .then((buf) => {
      if (buf.byteLength < 8) {
        throw new Error("Invalid peaking buffer");
      }
      const view = new DataView(buf);
      const w = view.getUint32(0, true);
      const h = view.getUint32(4, true);
      const energy = new Uint8Array(buf, 8);
      const map: PeakingMap = { w, h, energy };
      if (epoch === focusOverlayEpoch) {
        if (peakingCache.has(key)) {
          peakingCache.delete(key);
        } else if (peakingCache.size >= 16) {
          const firstKey = peakingCache.keys().next().value;
          if (firstKey !== undefined) peakingCache.delete(firstKey);
        }
        peakingCache.set(key, map);
      }
      if (peakingInflight.get(key) === p) {
        peakingInflight.delete(key);
      }
      return map;
    })
    .catch((err) => {
      if (peakingInflight.get(key) === p) {
        peakingInflight.delete(key);
      }
      throw err;
    });

  peakingInflight.set(key, p);
  return p;
}

function getOrFetchClipping(
  jpgPath: string | null,
  rawPath: string | null
): Promise<ClippingMap> {
  const key = `${jpgPath || ""}|${rawPath || ""}`;
  const cached = clippingCache.get(key);
  if (cached) {
    clippingCache.delete(key);
    clippingCache.set(key, cached);
    return Promise.resolve(cached);
  }

  const pending = clippingInflight.get(key);
  if (pending) return pending;

  const epoch = focusOverlayEpoch;
  const p = invoke<ArrayBuffer>("get_exposure_clipping_map", {
    jpgPath,
    rawPath,
  })
    .then((buf) => {
      if (buf.byteLength < 8) {
        throw new Error("Invalid clipping buffer");
      }
      const view = new DataView(buf);
      const w = view.getUint32(0, true);
      const h = view.getUint32(4, true);
      const flags = new Uint8Array(buf, 8);
      const map: ClippingMap = { w, h, flags };
      if (epoch === focusOverlayEpoch) {
        if (clippingCache.has(key)) {
          clippingCache.delete(key);
        } else if (clippingCache.size >= 16) {
          const firstKey = clippingCache.keys().next().value;
          if (firstKey !== undefined) clippingCache.delete(firstKey);
        }
        clippingCache.set(key, map);
      }
      if (clippingInflight.get(key) === p) {
        clippingInflight.delete(key);
      }
      return map;
    })
    .catch((err) => {
      if (clippingInflight.get(key) === p) {
        clippingInflight.delete(key);
      }
      throw err;
    });

  clippingInflight.set(key, p);
  return p;
}

function splitImgSizeClasses(imgClassName: string): {
  sizeClasses: string;
  restClasses: string;
} {
  const tokens = imgClassName.trim().split(/\s+/).filter(Boolean);
  const sizeTokens: string[] = [];
  const restTokens: string[] = [];
  for (const tok of tokens) {
    if (/^(?:[a-z0-9-]+:)*max-[wh]-/.test(tok)) {
      sizeTokens.push(tok);
    } else {
      restTokens.push(tok);
    }
  }
  return {
    sizeClasses: sizeTokens.length > 0 ? sizeTokens.join(" ") : "max-h-full max-w-full",
    restClasses: restTokens.join(" "),
  };
}

const SENSITIVITY_LABELS: Record<PeakingSensitivity, string> = {
  high: "高敏",
  medium: "标准",
  low: "严格",
};

const COLOR_DOTS: { id: PeakingColor; label: string; bg: string }[] = [
  { id: "red", label: "红峰值", bg: "bg-red-500" },
  { id: "green", label: "绿峰值", bg: "bg-emerald-500" },
  { id: "amber", label: "橙峰值", bg: "bg-amber-400" },
  { id: "cyan", label: "青峰值", bg: "bg-cyan-400" },
];

interface FocusToolbarControlsProps {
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
  sourceBadge?: string | null;
  showExposureZebra?: boolean;
  onToggleExposureZebra?: () => void;
  exposureBoost?: ExposureBoost;
  onCycleExposureBoost?: () => void;
  showLoupe?: boolean;
  onToggleLoupe?: () => void;
  showCloseupStrip?: boolean;
  onToggleCloseupStrip?: () => void;
}

export function FocusToolbarControls({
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
  sourceBadge,
  showExposureZebra = false,
  onToggleExposureZebra,
  exposureBoost = 0,
  onCycleExposureBoost,
  showLoupe = false,
  onToggleLoupe,
  showCloseupStrip = false,
  onToggleCloseupStrip,
}: FocusToolbarControlsProps) {
  return (
    <div className="liquid-glass-clear flex flex-wrap items-center justify-center gap-1 px-2 py-1 min-h-9 max-w-full rounded-2xl text-[13px] shrink-0">
      <button
        type="button"
        onClick={onToggleFocusAssist}
        title="开关合焦检测（峰值对焦 + 相机对焦点） (F)"
        className={`cds-btn-squish h-7 px-2.5 rounded-full flex items-center gap-1.5 cursor-pointer transition-colors ${
          focusAssistOn
            ? "bg-[var(--cds-fill-accent)] text-white font-medium"
            : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)]"
        }`}
      >
        <Crosshair className="w-3.5 h-3.5" />
        <span>合焦 (F)</span>
      </button>

      {onToggleLoupe && (
        <button
          type="button"
          onClick={onToggleLoupe}
          title="跟随鼠标放大镜 (L)"
          className={`cds-press h-7 px-2.5 rounded-full flex items-center gap-1.5 text-[12.5px] cursor-pointer transition-colors ${
            showLoupe
              ? "bg-emerald-600 text-white font-medium shadow-xs"
              : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)]"
          }`}
        >
          <Search className="w-3.5 h-3.5" />
          <span>放大镜 (L)</span>
        </button>
      )}

      {onToggleCloseupStrip && (
        <button
          type="button"
          onClick={onToggleCloseupStrip}
          title="固定在右下角的 1:1 焦点特写小窗 (K)"
          className={`cds-press h-7 px-2.5 rounded-full flex items-center gap-1.5 text-[12.5px] cursor-pointer transition-colors ${
            showCloseupStrip
              ? "bg-violet-600 text-white font-medium shadow-xs"
              : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)]"
          }`}
        >
          <Focus className="w-3.5 h-3.5" />
          <span>1:1特写 (K)</span>
        </button>
      )}

      {onToggleExposureZebra && (
        <button
          type="button"
          onClick={onToggleExposureZebra}
          title="高光过曝(红斜纹) / 死黑欠曝(青斜纹)警示 (J)"
          className={`cds-press h-7 px-2.5 rounded-full flex items-center gap-1.5 text-[12.5px] cursor-pointer transition-colors ${
            showExposureZebra
              ? "bg-amber-500 text-stone-950 font-semibold shadow-xs"
              : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)]"
          }`}
        >
          <Zap className="w-3.5 h-3.5" />
          <span>斑马纹 (J)</span>
        </button>
      )}

      {onCycleExposureBoost && (
        <button
          type="button"
          onClick={onCycleExposureBoost}
          title="临时提亮暗部以检查暗部细节（仅预览有效，不修改原图） (E)"
          className={`cds-press h-7 px-2.5 rounded-full flex items-center gap-1.5 text-[12.5px] tabular-nums cursor-pointer transition-colors ${
            exposureBoost > 0
              ? "bg-sky-600 text-white font-medium shadow-xs"
              : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)]"
          }`}
        >
          <SunMedium className="w-3.5 h-3.5" />
          <span>{exposureBoost > 0 ? `+${exposureBoost} EV` : "提亮 (E)"}</span>
        </button>
      )}

      {focusAssistOn && (
        <>
          <button
            type="button"
            onClick={onTogglePeaking}
            title="高亮锐利边缘轮廓（适用所有 JPG/RAW）"
            className={`cds-press h-7 px-2.5 rounded-full text-[12.5px] cursor-pointer ${
              showFocusPeaking
                ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)] font-medium"
                : "text-[var(--cds-text-muted)] hover:text-[var(--cds-text-secondary)]"
            }`}
          >
            峰值
          </button>

          <button
            type="button"
            onClick={onToggleAfBoxes}
            title="显示 EXIF / 相机私有对焦点框"
            className={`cds-press h-7 px-2.5 rounded-full text-[12.5px] cursor-pointer ${
              showAfBoxes
                ? "bg-emerald-600 text-white font-medium"
                : "text-[var(--cds-text-muted)] hover:text-[var(--cds-text-secondary)]"
            }`}
          >
            AF框
          </button>

          {showFocusPeaking && (
            <>
              <div className="flex items-center gap-0.5 px-1 border-l border-[var(--cds-alpha-2)]">
                {COLOR_DOTS.map((c) => (
                  <button
                    key={c.id}
                    type="button"
                    aria-label={c.label}
                    title={c.label}
                    onClick={() => onChangeColor(c.id)}
                    className="w-5.5 h-5.5 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-1)] cursor-pointer transition-transform"
                  >
                    <span
                      className={`w-3 h-3 rounded-full ${c.bg} transition-transform ${
                        peakingColor === c.id
                          ? "ring-2 ring-white scale-110"
                          : "opacity-60 hover:opacity-95"
                      }`}
                    />
                  </button>
                ))}
              </div>
              <button
                type="button"
                onClick={onCycleSensitivity}
                title="点击切换峰值灵敏度"
                className="cds-press h-7 px-2.5 rounded-full bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12px] text-[var(--cds-text-secondary)] cursor-pointer"
              >
                {SENSITIVITY_LABELS[peakingSensitivity]}
              </button>
            </>
          )}

          {showAfBoxes && sourceBadge && (
            <span className="text-[12px] text-[var(--cds-status-keep)] font-medium pl-1.5 pr-1.5 border-l border-[var(--cds-alpha-2)] truncate max-w-[120px]">
              {sourceBadge}
            </span>
          )}
        </>
      )}
    </div>
  );
}

interface FocusImageStageProps {
  src: string;
  alt: string;
  jpgPath: string | null;
  rawPath: string | null;
  scale: number;
  pan: { x: number; y: number };
  dragging: boolean;
  rotation?: number;
  flipH?: boolean;
  flipV?: boolean;
  showFocusPeaking: boolean;
  peakingColor: PeakingColor;
  peakingSensitivity: PeakingSensitivity;
  showAfBoxes: boolean;
  showExposureZebra?: boolean;
  exposureBoost?: ExposureBoost;
  showLoupe?: boolean;
  preloadedFocus?: FocusOverlayData | null;
  imgRefExternal?: RefObject<HTMLImageElement | null>;
  wrapperClassName?: string;
  imgClassName?: string;
  onLoad?: () => void;
  onError?: () => void;
  onFocusMetaResolved?: (focus: FocusOverlayData | null) => void;
}

export function FocusImageStage({
  src,
  alt,
  jpgPath,
  rawPath,
  scale,
  pan,
  dragging,
  rotation = 0,
  flipH = false,
  flipV = false,
  showFocusPeaking,
  peakingColor,
  peakingSensitivity,
  showAfBoxes,
  showExposureZebra = false,
  exposureBoost = 0,
  showLoupe = false,
  preloadedFocus,
  imgRefExternal,
  wrapperClassName = "relative w-full h-full flex items-center justify-center",
  imgClassName = "max-h-full max-w-full object-contain select-none",
  onLoad,
  onError,
  onFocusMetaResolved,
}: FocusImageStageProps) {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const localImgRef = useRef<HTMLImageElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const zebraCanvasRef = useRef<HTMLCanvasElement | null>(null);

  const [overlayRect, setOverlayRect] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);
  const [peakingMap, setPeakingMap] = useState<PeakingMap | null>(null);
  const [clippingMap, setClippingMap] = useState<ClippingMap | null>(null);
  const [fetchedFocus, setFetchedFocus] = useState<FocusOverlayData | null>(null);
  const [loupeState, setLoupeState] = useState<{
    viewX: number;
    viewY: number;
    normX: number;
    normY: number;
  } | null>(null);

  const setImgNode = useCallback(
    (node: HTMLImageElement | null) => {
      localImgRef.current = node;
      if (imgRefExternal) {
        (imgRefExternal as { current: HTMLImageElement | null }).current = node;
      }
    },
    [imgRefExternal]
  );

  const normRot = normalizeRotation(rotation);
  const isSideways = normRot === 90 || normRot === 270;
  const mediaTransform = buildCssTransform(normRot, flipH, flipV);
  const { sizeClasses: sidewaysSizeClasses, restClasses: sidewaysImgClasses } = useMemo(
    () => splitImgSizeClasses(imgClassName),
    [imgClassName]
  );

  const measureImageBox = useCallback(() => {
    const img = localImgRef.current;
    if (!img || !img.complete || img.naturalWidth === 0 || img.offsetWidth === 0) {
      setOverlayRect(null);
      return;
    }
    const bw = img.offsetWidth;
    const bh = img.offsetHeight;
    const nw = img.naturalWidth;
    const nh = img.naturalHeight;
    const fit = Math.min(bw / nw, bh / nh);
    const rw = nw * fit;
    const rh = nh * fit;
    const left = img.offsetLeft + (bw - rw) / 2;
    const top = img.offsetTop + (bh - rh) / 2;
    setOverlayRect({ left, top, width: rw, height: rh });
  }, []);

  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => measureImageBox());
    ro.observe(el);
    return () => ro.disconnect();
  }, [measureImageBox, src]);

  useLayoutEffect(() => {
    measureImageBox();
  }, [normRot, flipH, flipV, src, imgClassName, measureImageBox]);

  // Fetch peaking energy map only when Focus Peaking is toggled ON
  useEffect(() => {
    if (!showFocusPeaking || (!jpgPath && !rawPath)) {
      setPeakingMap(null);
      return;
    }
    let cancelled = false;
    getOrFetchPeaking(jpgPath, rawPath)
      .then((map) => {
        if (!cancelled) setPeakingMap(map);
      })
      .catch(() => {
        if (!cancelled) setPeakingMap(null);
      });
    return () => {
      cancelled = true;
    };
  }, [showFocusPeaking, jpgPath, rawPath]);

  // Fetch exposure clipping flags only when Zebra is toggled ON
  useEffect(() => {
    if (!showExposureZebra || (!jpgPath && !rawPath)) {
      setClippingMap(null);
      return;
    }
    let cancelled = false;
    getOrFetchClipping(jpgPath, rawPath)
      .then((map) => {
        if (!cancelled) setClippingMap(map);
      })
      .catch(() => {
        if (!cancelled) setClippingMap(null);
      });
    return () => {
      cancelled = true;
    };
  }, [showExposureZebra, jpgPath, rawPath]);

  // Resolve AF boxes from preloaded Inspector details or cache/IPC
  const focusData =
    preloadedFocus !== undefined ? preloadedFocus : fetchedFocus;

  useEffect(() => {
    if (!showAfBoxes || preloadedFocus !== undefined || (!jpgPath && !rawPath)) {
      return;
    }
    const cacheKey = `${jpgPath || ""}|${rawPath || ""}`;
    if (focusCache.has(cacheKey)) {
      const hit = focusCache.get(cacheKey) ?? null;
      focusCache.delete(cacheKey);
      focusCache.set(cacheKey, hit);
      setFetchedFocus(hit);
      onFocusMetaResolved?.(hit);
      return;
    }
    let cancelled = false;
    const epoch = focusOverlayEpoch;
    invoke<MediaDetails>("get_media_details", {
      jpgPath,
      rawPath,
      videoPath: null,
    })
      .then((d) => {
        if (cancelled) return;
        const fx = d.focus ?? null;
        if (epoch === focusOverlayEpoch) {
          if (focusCache.has(cacheKey)) {
            focusCache.delete(cacheKey);
          } else if (focusCache.size >= 64) {
            const fk = focusCache.keys().next().value;
            if (fk !== undefined) focusCache.delete(fk);
          }
          focusCache.set(cacheKey, fx);
        }
        setFetchedFocus(fx);
        onFocusMetaResolved?.(fx);
      })
      .catch(() => {
        if (!cancelled) setFetchedFocus(null);
      });
    return () => {
      cancelled = true;
    };
  }, [showAfBoxes, preloadedFocus, jpgPath, rawPath, onFocusMetaResolved]);

  // Paint thresholded Focus Peaking overlay onto canvas whenever map/color/sensitivity/rect changes
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !showFocusPeaking || !peakingMap || !overlayRect) return;
    const { w, h, energy } = peakingMap;
    if (w <= 0 || h <= 0 || energy.length < w * h) return;

    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const imgData = ctx.createImageData(w, h);
    const dst = imgData.data;
    const [cr, cg, cb] = PEAKING_COLORS[peakingColor];
    const thr = SENSITIVITY_THRESHOLD[peakingSensitivity];
    const len = w * h;

    for (let i = 0; i < len; i++) {
      const v = energy[i];
      if (v >= thr) {
        const p = i * 4;
        dst[p] = cr;
        dst[p + 1] = cg;
        dst[p + 2] = cb;
        dst[p + 3] = Math.min(245, 95 + (v - thr) * 3);
      }
    }
    ctx.putImageData(imgData, 0, 0);
  }, [showFocusPeaking, peakingMap, peakingColor, peakingSensitivity, overlayRect]);

  // Paint hatched Exposure Clipping Zebra overlay (Red = highlight >= 251, Cyan = shadow <= 4)
  useEffect(() => {
    const canvas = zebraCanvasRef.current;
    if (!canvas || !showExposureZebra || !clippingMap || !overlayRect) return;
    const { w, h, flags } = clippingMap;
    if (w <= 0 || h <= 0 || flags.length < w * h) return;

    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const imgData = ctx.createImageData(w, h);
    const dst = imgData.data;
    for (let y = 0; y < h; y++) {
      const rowOff = y * w;
      for (let x = 0; x < w; x++) {
        const flag = flags[rowOff + x];
        if (flag === 0) continue;
        const hatch = ((x + y) & 7) < 4;
        if (!hatch) continue;
        const p = (rowOff + x) * 4;
        if (flag === 1) {
          dst[p] = 255;
          dst[p + 1] = 59;
          dst[p + 2] = 48;
          dst[p + 3] = 205;
        } else if (flag === 2) {
          dst[p] = 56;
          dst[p + 1] = 189;
          dst[p + 2] = 248;
          dst[p + 3] = 190;
        }
      }
    }
    ctx.putImageData(imgData, 0, 0);
  }, [showExposureZebra, clippingMap, overlayRect]);

  const activeFocusData = focusData;
  const exposureFilter = EXPOSURE_BOOST_FILTER[exposureBoost];

  const handleStageMouseMove = (e: ReactMouseEvent<HTMLDivElement>) => {
    if (!showLoupe || !stageRef.current || !localImgRef.current) {
      if (loupeState) setLoupeState(null);
      return;
    }
    const stageRect = stageRef.current.getBoundingClientRect();
    const imgRect = localImgRef.current.getBoundingClientRect();
    if (
      imgRect.width <= 0 ||
      imgRect.height <= 0 ||
      e.clientX < imgRect.left ||
      e.clientX > imgRect.right ||
      e.clientY < imgRect.top ||
      e.clientY > imgRect.bottom
    ) {
      setLoupeState(null);
      return;
    }
    const u = (e.clientX - imgRect.left) / imgRect.width - 0.5;
    const v = (e.clientY - imgRect.top) / imgRect.height - 0.5;
    let x1 = u;
    let y1 = v;
    if (normRot === 90) {
      x1 = v;
      y1 = -u;
    } else if (normRot === 180) {
      x1 = -u;
      y1 = -v;
    } else if (normRot === 270) {
      x1 = -v;
      y1 = u;
    }
    const fx = flipH ? -1 : 1;
    const fy = flipV ? -1 : 1;
    setLoupeState({
      viewX: e.clientX - stageRect.left,
      viewY: e.clientY - stageRect.top,
      normX: Math.max(0, Math.min(1, x1 * fx + 0.5)),
      normY: Math.max(0, Math.min(1, y1 * fy + 0.5)),
    });
  };

  const natW = localImgRef.current?.naturalWidth || 1600;
  const natH = localImgRef.current?.naturalHeight || 1200;
  const loupeSize = 184;
  const zoomBaseW = Math.max(natW, (overlayRect?.width ?? 600) * 3.0);
  const zoomBaseH = (zoomBaseW / Math.max(1, natW)) * natH;

  return (
    <div
      ref={stageRef}
      onMouseMove={handleStageMouseMove}
      onMouseLeave={() => setLoupeState(null)}
      style={{
        transform: `translate(${pan.x}px, ${pan.y}px) scale(${scale})`,
        transition: dragging ? "none" : "transform 160ms var(--cds-ease-swift)",
      }}
      className={wrapperClassName}
    >
      <div
        className={`w-full h-full flex items-center justify-center ${
          isSideways ? sidewaysSizeClasses : ""
        }`}
        style={isSideways ? { containerType: "size" } : undefined}
      >
        <div
          className="relative w-full h-full flex items-center justify-center"
          style={mediaTransform ? { transform: mediaTransform } : undefined}
        >
          <img
            ref={setImgNode}
            src={src}
            alt={alt}
            draggable={false}
            style={{
              ...(exposureFilter ? { filter: exposureFilter } : undefined),
              ...(isSideways
                ? { maxWidth: "100cqh", maxHeight: "100cqw", width: "auto", height: "auto" }
                : undefined),
            }}
            onLoad={() => {
              measureImageBox();
              onLoad?.();
            }}
            onError={onError}
            className={isSideways ? sidewaysImgClasses : imgClassName}
          />

          {overlayRect && (showFocusPeaking || showAfBoxes || showExposureZebra) && (
          <div
            aria-hidden="true"
            style={{
              position: "absolute",
              left: `${overlayRect.left}px`,
              top: `${overlayRect.top}px`,
              width: `${overlayRect.width}px`,
              height: `${overlayRect.height}px`,
              pointerEvents: "none",
            }}
          >
            {showExposureZebra && (
              <canvas
                ref={zebraCanvasRef}
                className="absolute inset-0 w-full h-full block"
              />
            )}

            {showFocusPeaking && (
              <canvas
                ref={canvasRef}
                className="w-full h-full block"
              />
            )}

            {showAfBoxes &&
              activeFocusData &&
              activeFocusData.boxes.length > 0 && (
                <svg
                  viewBox="0 0 1000 1000"
                  preserveAspectRatio="none"
                  className="absolute inset-0 w-full h-full overflow-visible"
                >
                  {activeFocusData.boxes.map((box, idx) => {
                    const bx = box.x * 1000;
                    const by = box.y * 1000;
                    const bw = Math.max(12, box.w * 1000);
                    const bh = Math.max(12, box.h * 1000);
                    const isFace = box.kind === "face";
                    const stroke = isFace
                      ? "#f59e0b"
                      : box.in_focus
                      ? "#22c55e"
                      : "rgba(255,255,255,0.65)";
                    const fill = isFace
                      ? "rgba(245,158,11,0.08)"
                      : box.in_focus
                      ? "rgba(34,197,94,0.10)"
                      : "transparent";
                    const tick = Math.min(bw, bh) * 0.28;
                    return (
                      <g key={idx}>
                        <rect
                          x={bx}
                          y={by}
                          width={bw}
                          height={bh}
                          fill={fill}
                          stroke={stroke}
                          strokeWidth={box.in_focus ? 2 : 1.25}
                          strokeDasharray={box.in_focus ? undefined : "4 3"}
                          vectorEffect="non-scaling-stroke"
                        />
                        {box.in_focus && (
                          <path
                            d={`M${bx},${by + tick} L${bx},${by} L${bx + tick},${by} M${bx + bw - tick},${by} L${bx + bw},${by} L${bx + bw},${by + tick} M${bx},${by + bh - tick} L${bx},${by + bh} L${bx + tick},${by + bh} M${bx + bw - tick},${by + bh} L${bx + bw},${by + bh} L${bx + bw},${by + bh - tick}`}
                            fill="none"
                            stroke={stroke}
                            strokeWidth={3}
                            vectorEffect="non-scaling-stroke"
                          />
                        )}
                      </g>
                    );
                  })}
                </svg>
              )}
          </div>
        )}
        </div>
      </div>

      {showLoupe && loupeState && scale <= 1.02 && (
        <div
          aria-hidden="true"
          style={{
            position: "absolute",
            left: `${loupeState.viewX - loupeSize / 2}px`,
            top: `${loupeState.viewY - loupeSize / 2}px`,
            width: `${loupeSize}px`,
            height: `${loupeSize}px`,
            pointerEvents: "none",
          }}
          className="z-20 rounded-full overflow-hidden border-2 border-white/85 shadow-2xl ring-2 ring-black/60"
        >
          <div
            style={{
              width: "100%",
              height: "100%",
              backgroundImage: `url("${src}")`,
              backgroundRepeat: "no-repeat",
              backgroundSize: `${zoomBaseW}px ${zoomBaseH}px`,
              backgroundPosition: `${loupeSize / 2 - loupeState.normX * zoomBaseW}px ${
                loupeSize / 2 - loupeState.normY * zoomBaseH
              }px`,
              filter: exposureFilter,
              transform: mediaTransform,
            }}
          />
          <div className="absolute inset-0 flex items-center justify-center pointer-events-none">
            <div className="w-2.5 h-2.5 border border-emerald-400/80 rounded-full" />
          </div>
          <span className="absolute bottom-1.5 left-1/2 -translate-x-1/2 px-1.5 py-0.2 rounded bg-black/75 text-[10.5px] text-white/90 font-mono">
            LOUPE
          </span>
        </div>
      )}
    </div>
  );
}
