import { useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { Check, X } from "lucide-react";
import type { MediaItem } from "../types";
import { getColorLabelMeta } from "../utils/labels";
import { MediaThumb } from "./MediaThumb";

interface FilmstripProps {
  items: MediaItem[];
  activeId: string | null;
  activeIndex: number;
  selectedIds: string[];
  onSelectItem: (id: string, e: MouseEvent) => void;
  onContextMenu: (item: MediaItem, e: MouseEvent) => void;
}

const ITEM_WIDTH = 108;
const ITEM_GAP = 12;
const STRIDE = ITEM_WIDTH + ITEM_GAP;
const PAD_X = 16;
const OVERSCAN = 6;

export function Filmstrip({
  items,
  activeId,
  activeIndex,
  selectedIds,
  onSelectItem,
  onContextMenu,
}: FilmstripProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState<number>(800);
  const [hasMeasured, setHasMeasured] = useState<boolean>(false);
  const [scrollLeft, setScrollLeft] = useState<number>(0);

  const totalWidth = Math.max(
    width,
    PAD_X * 2 + Math.max(0, items.length * STRIDE - ITEM_GAP)
  );

  const didMountAlignRef = useRef<boolean>(false);
  const pendingInitialScrollLeftRef = useRef<number | null>(null);
  const needsDeferredInitialAlignRef = useRef<boolean>(false);
  const prevActiveIdRef = useRef<string | null>(activeId);
  const prevActiveIndexRef = useRef<number>(activeIndex);
  const activeIndexRef = useRef<number>(activeIndex);
  activeIndexRef.current = activeIndex;
  const itemsLengthRef = useRef<number>(items.length);
  itemsLengthRef.current = items.length;

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const realW = el.clientWidth;
    if (realW > 0) {
      setWidth((prev) => (prev === realW ? prev : realW));
      setHasMeasured(true);

      const totW = Math.max(
        realW,
        PAD_X * 2 + Math.max(0, itemsLengthRef.current * STRIDE - ITEM_GAP)
      );
      let initialLeft = 0;
      if (activeIndex >= 0) {
        const rawLeft = PAD_X + activeIndex * STRIDE - realW / 2 + ITEM_WIDTH / 2;
        initialLeft = Math.max(0, Math.min(Math.max(0, totW - realW), rawLeft));
      }
      pendingInitialScrollLeftRef.current = initialLeft;
      needsDeferredInitialAlignRef.current = false;
      el.scrollLeft = initialLeft;
      setScrollLeft(initialLeft);
    } else {
      pendingInitialScrollLeftRef.current = null;
      needsDeferredInitialAlignRef.current = true;
    }
    prevActiveIdRef.current = activeId;
    prevActiveIndexRef.current = activeIndex;
    didMountAlignRef.current = true;

    const ro = new ResizeObserver(() => {
      const nw = el.clientWidth;
      if (nw > 0) {
        setWidth((prev) => (prev === nw ? prev : nw));
        setHasMeasured(true);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measuredW = el.clientWidth;

    if (needsDeferredInitialAlignRef.current) {
      if (!hasMeasured || measuredW <= 0 || width !== measuredW) return;
      const maxLeft = Math.max(0, totalWidth - width);
      let initialLeft = 0;
      if (activeIndexRef.current >= 0) {
        const rawLeft = PAD_X + activeIndexRef.current * STRIDE - width / 2 + ITEM_WIDTH / 2;
        initialLeft = Math.max(0, Math.min(maxLeft, rawLeft));
      }
      el.scrollLeft = initialLeft;
      setScrollLeft((prev) => (prev === initialLeft ? prev : initialLeft));
      needsDeferredInitialAlignRef.current = false;
      return;
    }

    if (pendingInitialScrollLeftRef.current !== null) {
      if (measuredW <= 0 || width !== measuredW) return;
      const maxLeft = Math.max(0, totalWidth - width);
      const clamped = Math.max(0, Math.min(maxLeft, pendingInitialScrollLeftRef.current));
      el.scrollLeft = clamped;
      setScrollLeft((prev) => (prev === clamped ? prev : clamped));
      pendingInitialScrollLeftRef.current = null;
      return;
    }

    if (measuredW <= 0) return;
    const maxLeft = Math.max(0, totalWidth - measuredW);
    if (el.scrollLeft > maxLeft) {
      el.scrollLeft = maxLeft;
    }
    const clamped = Math.max(0, Math.min(maxLeft, el.scrollLeft));
    setScrollLeft((prev) => (prev === clamped ? prev : clamped));
  }, [width, totalWidth, hasMeasured]);

  // Snap active item to center when changing selection after mount
  useLayoutEffect(() => {
    if (!didMountAlignRef.current) return;
    if (
      activeId === prevActiveIdRef.current &&
      activeIndex === prevActiveIndexRef.current
    ) {
      return;
    }
    prevActiveIdRef.current = activeId;
    prevActiveIndexRef.current = activeIndex;

    const el = scrollRef.current;
    if (!el || activeIndex < 0) return;
    const maxLeft = Math.max(0, el.scrollWidth - el.clientWidth);
    const targetLeft = Math.max(
      0,
      Math.min(
        maxLeft,
        PAD_X + activeIndex * STRIDE - el.clientWidth / 2 + ITEM_WIDTH / 2
      )
    );
    el.scrollLeft = targetLeft;
    setScrollLeft(targetLeft);
  }, [activeIndex, activeId]);

  const startIdx = Math.max(
    0,
    Math.floor((scrollLeft - PAD_X) / STRIDE) - OVERSCAN
  );
  const endIdx = Math.min(
    items.length - 1,
    Math.ceil((scrollLeft + width - PAD_X) / STRIDE) + OVERSCAN
  );

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const visibleIndices = useMemo(() => {
    const res: number[] = [];
    for (let i = startIdx; i <= endIdx; i++) res.push(i);
    return res;
  }, [startIdx, endIdx]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const handleWheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth) return;
      if (Math.abs(e.deltaX) >= Math.abs(e.deltaY) || e.deltaY === 0) {
        return;
      }
      e.preventDefault();

      const dy =
        e.deltaMode === 1
          ? e.deltaY * 32
          : e.deltaMode === 2
          ? e.deltaY * el.clientWidth
          : e.deltaY;

      el.scrollLeft += dy * 1.4;
    };
    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => el.removeEventListener("wheel", handleWheel);
  }, []);

  return (
    <footer
      data-cds="PreviewCard"
      data-tour="filmstrip"
      style={{ borderTopWidth: "var(--cds-ring-hairline)" }}
      className="bg-surface-1 h-[104px] shrink-0 border-t border-[var(--cds-border)] px-2 py-1.5"
    >
      <div
        ref={scrollRef}
        onScroll={(e) => setScrollLeft(e.currentTarget.scrollLeft)}
        className="cds-scroll-fade-x relative h-full overflow-x-auto overflow-y-hidden"
      >
        <div
          className="relative h-full flex items-center"
          style={{ width: `${totalWidth}px` }}
        >
          {visibleIndices.map((idx) => {
            const item = items[idx];
            const isActive = item.id === activeId;
            const isMultiSelected = selectedSet.has(item.id);
            const ringClass = isActive
              ? "cds-selected-ring scale-[1.03]"
              : isMultiSelected
              ? "cds-multi-ring"
              : item.status === "reject"
              ? "opacity-45 hover:opacity-80"
              : "";

            return (
              <button
                key={item.id}
                type="button"
                onClick={(e) => onSelectItem(item.id, e)}
                onContextMenu={(e) => onContextMenu(item, e)}
                style={{
                  position: "absolute",
                  left: `${PAD_X + idx * STRIDE}px`,
                  width: `${ITEM_WIDTH}px`,
                  boxShadow:
                    isActive || isMultiSelected
                      ? undefined
                      : "var(--cds-panel-shadow)",
                }}
                className={`cds-press h-[74px] rounded-xl overflow-hidden bg-[var(--cds-surface-2)] flex flex-col items-center justify-center cursor-pointer ${ringClass}`}
              >
                <MediaThumb item={item} />

                <span className="absolute top-1.5 left-1.5 px-1.5 py-0.5 rounded bg-black/72 text-[11px] leading-tight text-white font-mono">
                  {item.media_type === "video"
                    ? "VID"
                    : item.jpg_path && item.raw_path
                    ? "J+R"
                    : item.raw_path
                    ? "RAW"
                    : "JPG"}
                </span>

                {(item.rating > 0 || item.color_label) && (
                  <div className="absolute bottom-1.5 left-1.5 flex items-center gap-1 px-1.5 py-0.5 rounded bg-black/72">
                    {getColorLabelMeta(item.color_label) && (
                      <span
                        className={`w-2.5 h-2.5 rounded-full ${getColorLabelMeta(item.color_label)!.bgClass}`}
                      />
                    )}
                    {item.rating > 0 && (
                      <span className="font-mono text-[11.5px] leading-tight text-amber-300 font-medium tabular-nums">
                        ★{item.rating}
                      </span>
                    )}
                  </div>
                )}

                {item.status !== "pending" && (
                  <span
                    className={`absolute bottom-1 right-1 w-4.5 h-4.5 rounded-full flex items-center justify-center text-white shadow ${
                      item.status === "keep" ? "bg-emerald-600" : "bg-rose-600"
                    }`}
                  >
                    {item.status === "keep" ? (
                      <Check className="w-2.5 h-2.5" />
                    ) : (
                      <X className="w-2.5 h-2.5" />
                    )}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      </div>
    </footer>
  );
}
