import { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { Film, Image as ImageIcon, Loader2, Play } from "lucide-react";
import type { MediaItem } from "../types";

// Global in-memory LRU cache: sourcePath -> asset URL
const MAX_THUMB_CACHE = 1200;
const thumbUrlCache = new Map<string, string>();
const inflightMap = new Map<string, Promise<string>>();

export function clearThumbUrlCache(): void {
  thumbUrlCache.clear();
  inflightMap.clear();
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

  const promise = invoke<string>("get_thumbnail", {
    path: sourcePath,
    isRaw,
    isVideo,
  })
    .then((thumbPath) => {
      const url = convertFileSrc(thumbPath);
      setBoundedThumbCache(sourcePath, url);
      inflightMap.delete(sourcePath);
      return url;
    })
    .catch((err) => {
      inflightMap.delete(sourcePath);
      throw err;
    });

  inflightMap.set(sourcePath, promise);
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
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setSrc(sourcePath ? thumbUrlCache.get(sourcePath) ?? null : null);
    setFailed(false);
  }, [sourcePath]);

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
            setSrc(convertFileSrc(sourcePath));
          } else {
            setFailed(true);
          }
        }
      });

    return () => {
      cancelled = true;
    };
  }, [visible, sourcePath, isRaw, isVideo, src, failed]);

  return (
    <div
      ref={containerRef}
      className={`relative w-full h-full flex items-center justify-center bg-[var(--cds-surface-canvas)] ${className}`}
    >
      {src ? (
        <>
          <img
            src={src}
            alt={item.base_name}
            decoding="async"
            draggable={false}
            className="w-full h-full object-cover"
          />
          {isVideo && (
            <span className="absolute inset-0 flex items-center justify-center pointer-events-none">
              <span className="w-7 h-7 rounded-full bg-black/55 backdrop-blur-sm border border-white/20 flex items-center justify-center text-white shadow">
                <Play className="w-3.5 h-3.5 fill-white ml-0.5" />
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
    </div>
  );
}
