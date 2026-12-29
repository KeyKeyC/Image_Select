import { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { Film, Image as ImageIcon, Loader2, Play } from "lucide-react";
import type { MediaItem } from "../types";
import { buildCssTransform, normalizeRotation } from "../utils/transform";

// Global in-memory LRU cache: sourcePath -> asset URL
const MAX_THUMB_CACHE = 4000;
const thumbUrlCache = new Map<string, string>();
const inflightMap = new Map<string, Promise<string>>();
let thumbCacheEpoch = Date.now();

function thumbAssetUrl(path: string, epoch = thumbCacheEpoch): string {
  return `${convertFileSrc(path)}?rev=${epoch}`;
}

export function clearThumbUrlCache(): void {
  thumbCacheEpoch += 1;
  thumbUrlCache.clear();
  inflightMap.clear();
  hoverPreviewUrlCache.clear();
  hoverPreviewInflight.clear();
}

export function seedThumbUrlCache(entries: [string, string][]): void {
  for (const [sourcePath, thumbFilePath] of entries) {
    if (!sourcePath || !thumbFilePath) continue;
    setBoundedThumbCache(sourcePath, thumbAssetUrl(thumbFilePath));
  }
}

export function seedHoverPreviewCache(entries: [string, string][]): void {
  for (const [videoPath, previewFilePath] of entries) {
    if (!videoPath || !previewFilePath) continue;
    setBoundedHoverPreviewCache(videoPath, thumbAssetUrl(previewFilePath));
  }
}

function setBoundedThumbCache(key: string, url: string): void {
  if (thumbUrlCache.has(key)) {
    thumbUrlCache.delete(key);
  }
  thumbUrlCache.set(key, url);
  while (thumbUrlCache.size > MAX_THUMB_CACHE) {
    const oldestKey = thumbUrlCache.keys().next().value;
    if (oldestKey === undefined) break;
    thumbUrlCache.delete(oldestKey);
  }
}

function fetchThumbUrl(
  sourcePath: string,
  isRaw: boolean,
  isVideo: boolean
): Promise<string> {
  const cached = thumbUrlCache.get(sourcePath);
  if (cached) {
    thumbUrlCache.delete(sourcePath);
    thumbUrlCache.set(sourcePath, cached);
    return Promise.resolve(cached);
  }

  const existing = inflightMap.get(sourcePath);
  if (existing) return existing;

  const epoch = thumbCacheEpoch;
  const promise = invoke<string>("get_thumbnail", {
    path: sourcePath,
    isRaw,
    isVideo,
  })
    .then((thumbPath) => {
      const url = thumbAssetUrl(thumbPath, epoch);
      if (epoch === thumbCacheEpoch) {
        setBoundedThumbCache(sourcePath, url);
      }
      if (inflightMap.get(sourcePath) === promise) {
        inflightMap.delete(sourcePath);
      }
      return url;
    })
    .catch((err) => {
      if (inflightMap.get(sourcePath) === promise) {
        inflightMap.delete(sourcePath);
      }
      throw err;
    });

  inflightMap.set(sourcePath, promise);
  return promise;
}

const MAX_HOVER_PREVIEW_CACHE = 1000;
const hoverPreviewUrlCache = new Map<string, string>();
const hoverPreviewInflight = new Map<string, Promise<string>>();

function setBoundedHoverPreviewCache(key: string, url: string): void {
  if (hoverPreviewUrlCache.has(key)) {
    hoverPreviewUrlCache.delete(key);
  } else if (hoverPreviewUrlCache.size >= MAX_HOVER_PREVIEW_CACHE) {
    const oldestKey = hoverPreviewUrlCache.keys().next().value;
    if (oldestKey !== undefined) {
      hoverPreviewUrlCache.delete(oldestKey);
    }
  }
  hoverPreviewUrlCache.set(key, url);
}

function fetchHoverPreviewUrl(videoPath: string): Promise<string> {
  const cached = hoverPreviewUrlCache.get(videoPath);
  if (cached) {
    hoverPreviewUrlCache.delete(videoPath);
    hoverPreviewUrlCache.set(videoPath, cached);
    return Promise.resolve(cached);
  }
  const existing = hoverPreviewInflight.get(videoPath);
  if (existing) return existing;

  const epoch = thumbCacheEpoch;
  const promise = invoke<string>("get_video_hover_preview", { path: videoPath })
    .then((previewFilePath) => {
      const url = thumbAssetUrl(previewFilePath, epoch);
      if (epoch === thumbCacheEpoch) {
        setBoundedHoverPreviewCache(videoPath, url);
      }
      if (hoverPreviewInflight.get(videoPath) === promise) {
        hoverPreviewInflight.delete(videoPath);
      }
      return url;
    })
    .catch((err) => {
      if (hoverPreviewInflight.get(videoPath) === promise) {
        hoverPreviewInflight.delete(videoPath);
      }
      throw err;
    });

  hoverPreviewInflight.set(videoPath, promise);
  return promise;
}

interface MediaThumbProps {
  item: MediaItem;
  className?: string;
}

export function MediaThumb({ item, className = "" }: MediaThumbProps) {
  const isVideo = item.media_type === "video";
  const sourcePath = isVideo
    ? item.video_path
    : item.jpg_path || item.raw_path;
  const isRaw = !isVideo && !item.jpg_path && Boolean(item.raw_path);

  const [src, setSrc] = useState<string | null>(() =>
    sourcePath ? thumbUrlCache.get(sourcePath) ?? null : null
  );
  const [failed, setFailed] = useState<boolean>(false);
  const [visible, setVisible] = useState<boolean>(false);
  const [hovered, setHovered] = useState<boolean>(false);
  const [hoverVideoUrl, setHoverVideoUrl] = useState<string | null>(null);
  const [hoverVideoLoading, setHoverVideoLoading] = useState<boolean>(false);
  const [hoverVideoFailed, setHoverVideoFailed] = useState<boolean>(false);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const hoveredRef = useRef<boolean>(false);
  const hoverReqIdRef = useRef<number>(0);
  const thumbRetriedRef = useRef(false);
  const sourcePathRef = useRef<string | null>(sourcePath);
  sourcePathRef.current = sourcePath;

  const normRot = normalizeRotation(item.rotation);
  const isRotatedSideways = normRot === 90 || normRot === 270;
  const mediaCssTransform = buildCssTransform(normRot, item.flip_h, item.flip_v);

  useEffect(() => {
    setSrc(sourcePath ? thumbUrlCache.get(sourcePath) ?? null : null);
    setFailed(false);
    thumbRetriedRef.current = false;
    hoverReqIdRef.current += 1;
    hoveredRef.current = false;
    setHovered(false);
    setHoverVideoUrl(null);
    setHoverVideoLoading(false);
    setHoverVideoFailed(false);
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, [sourcePath]);

  useEffect(() => {
    return () => {
      hoverReqIdRef.current += 1;
      hoveredRef.current = false;
      if (hoverTimerRef.current !== null) {
        window.clearTimeout(hoverTimerRef.current);
        hoverTimerRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    if (!sourcePath || src || failed) return;
    const el = containerRef.current;
    if (!el) return;

    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: "320px" }
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [sourcePath, src, failed]);

  useEffect(() => {
    if (!visible || !sourcePath || src || failed) return;
    let cancelled = false;

    fetchThumbUrl(sourcePath, isRaw, isVideo)
      .then((url) => {
        if (!cancelled) setSrc(url);
      })
      .catch(() => {
        if (!cancelled) {
          if (!isRaw && !isVideo) {
            setSrc(thumbAssetUrl(sourcePath));
          } else {
            setFailed(true);
          }
        }
      });

    return () => {
      cancelled = true;
    };
  }, [visible, sourcePath, isRaw, isVideo, src, failed]);

  const showHoverVideo = Boolean(isVideo && hovered && hoverVideoUrl && !hoverVideoFailed);

  return (
    <div
      ref={containerRef}
      onMouseEnter={() => {
        if (!isVideo || !sourcePath) return;
        hoveredRef.current = true;
        setHovered(true);
        setHoverVideoFailed(false);
        const cached = hoverPreviewUrlCache.get(sourcePath);
        if (cached) {
          hoverReqIdRef.current += 1;
          setHoverVideoLoading(false);
          setHoverVideoUrl(cached);
          return;
        }
        if (hoverTimerRef.current !== null) {
          window.clearTimeout(hoverTimerRef.current);
        }
        const reqId = ++hoverReqIdRef.current;
        const reqPath = sourcePath;
        hoverTimerRef.current = window.setTimeout(() => {
          hoverTimerRef.current = null;
          if (
            !hoveredRef.current ||
            hoverReqIdRef.current !== reqId ||
            sourcePathRef.current !== reqPath
          ) {
            return;
          }
          setHoverVideoFailed(false);
          setHoverVideoLoading(true);
          fetchHoverPreviewUrl(reqPath)
            .then((url) => {
              if (
                hoveredRef.current &&
                hoverReqIdRef.current === reqId &&
                sourcePathRef.current === reqPath
              ) {
                setHoverVideoUrl(url);
              }
            })
            .catch(() => {
              if (
                hoveredRef.current &&
                hoverReqIdRef.current === reqId &&
                sourcePathRef.current === reqPath
              ) {
                setHoverVideoFailed(true);
              }
            })
            .finally(() => {
              if (
                hoverReqIdRef.current === reqId &&
                sourcePathRef.current === reqPath
              ) {
                setHoverVideoLoading(false);
              }
            });
        }, 220);
      }}
      onMouseLeave={() => {
        if (!isVideo) return;
        hoverReqIdRef.current += 1;
        hoveredRef.current = false;
        setHovered(false);
        setHoverVideoFailed(false);
        setHoverVideoLoading(false);
        if (hoverTimerRef.current !== null) {
          window.clearTimeout(hoverTimerRef.current);
          hoverTimerRef.current = null;
        }
      }}
      className={`relative w-full h-full flex items-center justify-center bg-[var(--cds-surface-canvas)] ${className}`}
    >
      <div
        className="relative w-full h-full flex items-center justify-center overflow-hidden"
        style={isRotatedSideways ? { containerType: "size" } : undefined}
      >
        {src ? (
          <>
            <img
              src={src}
              alt={item.base_name}
              decoding="async"
              onError={() => {
                if (!sourcePath || sourcePath !== sourcePathRef.current) return;
                if (thumbUrlCache.get(sourcePath) === src) thumbUrlCache.delete(sourcePath);
                // A cache file can disappear after prewarming. Ask the backend
                // to regenerate it once, then fall back to the source if usable.
                const original = !isRaw && !isVideo ? thumbAssetUrl(sourcePath) : null;
                if (!thumbRetriedRef.current && src !== original) {
                  thumbRetriedRef.current = true;
                  setSrc(null);
                } else if (original && src !== original) {
                  setSrc(original);
                } else {
                  setFailed(true);
                  setSrc(null);
                }
              }}
              draggable={false}
              style={{
                transform: mediaCssTransform,
                ...(isRotatedSideways
                  ? { maxWidth: "100cqh", maxHeight: "100cqw", width: "auto", height: "auto" }
                  : undefined),
              }}
              className={`${
                isRotatedSideways ? "object-contain" : "w-full h-full object-cover"
              } ${showHoverVideo ? "opacity-0" : ""}`}
            />
            {isVideo && !showHoverVideo && (
              <span className="absolute inset-0 flex items-center justify-center pointer-events-none">
                <span className="w-7 h-7 rounded-full bg-black/55 backdrop-blur-sm border border-white/20 flex items-center justify-center text-white shadow">
                  {hoverVideoLoading ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin text-white" />
                  ) : (
                    <Play className="w-3.5 h-3.5 fill-white ml-0.5" />
                  )}
                </span>
              </span>
            )}
          </>
        ) : isVideo ? (
          <div className="flex flex-col items-center justify-center gap-1 text-[var(--cds-text-muted)]">
            {visible && !failed ? (
              <Loader2 className="w-4 h-4 text-[var(--cds-text-accent)] animate-spin" />
            ) : (
              <Film className="w-6 h-6 text-[var(--cds-text-secondary)]" />
            )}
            <span className="text-[12px] font-mono">VIDEO</span>
          </div>
        ) : visible && !failed ? (
          <Loader2 className="w-4 h-4 text-[var(--cds-text-accent)] animate-spin" />
        ) : (
          <ImageIcon className="w-5 h-5 text-[var(--cds-text-muted)]" />
        )}
        {showHoverVideo && hoverVideoUrl && (
          <video
            src={hoverVideoUrl}
            poster={src ?? undefined}
            autoPlay
            muted
            loop
            playsInline
            preload="auto"
            onError={() => {
              if (sourcePath && hoverPreviewUrlCache.get(sourcePath) === hoverVideoUrl) {
                hoverPreviewUrlCache.delete(sourcePath);
              }
              setHoverVideoUrl(null);
              setHoverVideoFailed(true);
            }}
            style={{
              transform: mediaCssTransform,
              ...(isRotatedSideways
                ? { maxWidth: "100cqh", maxHeight: "100cqw", width: "auto", height: "auto" }
                : undefined),
            }}
            className={`absolute inset-0 m-auto pointer-events-none ${
              isRotatedSideways ? "object-contain" : "w-full h-full object-cover"
            }`}
          />
        )}
      </div>
    </div>
  );
}
