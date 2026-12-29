import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type MutableRefObject,
} from "react";
import {
  ArrowDown,
  ArrowUp,
  BookOpen,
  Check,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Columns2,
  Crown,
  GitCompare,
  Layers,
  Loader2,
  Maximize2,
  ScanSearch,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import type { GroupByKey, MediaItem, MediaStatus, SortDir, SortKey } from "../types";
import type { GridDisplayEntry } from "../utils/burst";
import { getColorLabelMeta } from "../utils/labels";
import { GROUP_BY_LABELS, SORT_KEY_LABELS, groupGridEntries } from "../utils/viewPrefs";
import { MediaThumb } from "./MediaThumb";

interface GridViewProps {
  items: MediaItem[];
  displayEntries: GridDisplayEntry[];
  totalCount: number;
  burstGroupCount: number;
  burstStackingOn: boolean;
  onToggleBurstStacking: () => void;
  onlyShowBursts: boolean;
  onToggleOnlyShowBursts: () => void;
  sortKey: SortKey;
  sortDir: SortDir;
  groupBy: GroupByKey;
  onChangeSortKey: (k: SortKey) => void;
  onToggleSortDir: () => void;
  onChangeGroupBy: (g: GroupByKey) => void;
  onToggleBurstExpand: (burstId: string) => void;
  onCompareBurst: (members: MediaItem[]) => void;
  onFindMatches: () => void;
  onOpenProof: () => void;
  onOpenDuel: () => void;
  onAnalyzeBurstSharpness: () => void;
  sharpnessProgress: string;
  hasSharpnessScores: boolean;
  gridColsRef?: MutableRefObject<number>;
  selectedId: string | null;
  selectedIds: string[];
  cardMinWidth: number;
  setCardMinWidth: (w: number) => void;
  onSelect: (id: string, e: MouseEvent) => void;
  onSelectAll: () => void;
  onInvertSelection: () => void;
  onSelectIds?: (ids: string[]) => void;
  onOpenSingle: (id: string) => void;
  onSetStatus: (id: string, status: MediaStatus) => void;
  onContextMenu: (item: MediaItem, e: MouseEvent) => void;
  scrollResetKey?: number;
  jumpTrigger?: number;
}

const GAP = 16;
const PAD_X = 22;
const PAD_TOP = 14;
const PAD_BOTTOM = 88;
const FOOTER_HEIGHT = 64;
const OVERSCAN_ROWS = 2;
const GROUP_HEADER_H = 38;
const GROUP_MARGIN_BOTTOM = 10;
const GROUP_SECTION_GAP = 14;

function formatSizeShort(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

interface GridGroupHeaderLayout {
  key: string;
  label: string;
  count: number;
  itemIds: string[];
  top: number;
  height: number;
  collapsed: boolean;
}

interface PositionedGridCard {
  entry: GridDisplayEntry;
  left: number;
  top: number;
}

function computeGridLayout(
  viewportWidth: number,
  displayEntries: GridDisplayEntry[],
  groupBy: GroupByKey,
  sortDir: SortDir,
  collapsedGroups: Record<string, boolean>,
  cardMinWidth: number,
) {
  const innerWidth = Math.max(200, viewportWidth - PAD_X * 2);
  const cols = Math.max(1, Math.floor((innerWidth + GAP) / (cardMinWidth + GAP)));
  const cardWidth = (innerWidth - GAP * (cols - 1)) / cols;
  const thumbHeight = Math.round(cardWidth * 0.75);
  const cardHeight = thumbHeight + FOOTER_HEIGHT;
  const rowStride = cardHeight + GAP;

  const cards: PositionedGridCard[] = [];
  const headers: GridGroupHeaderLayout[] = [];
  const cardTopByItemId = new Map<string, number>();

  if (groupBy === "none") {
    for (let i = 0; i < displayEntries.length; i++) {
      const entry = displayEntries[i];
      const row = Math.floor(i / cols);
      const col = i % cols;
      const top = PAD_TOP + row * rowStride;
      const left = PAD_X + col * (cardWidth + GAP);
      cards.push({ entry, left, top });
      cardTopByItemId.set(entry.item.id, top);
      for (const m of entry.burstMembers) {
        if (!cardTopByItemId.has(m.id)) {
          cardTopByItemId.set(m.id, top);
        }
      }
    }
    const totalRows = Math.ceil(displayEntries.length / cols);
    const totalHeight = PAD_TOP + Math.max(0, totalRows * rowStride - GAP) + PAD_BOTTOM;
    return { cols, cardWidth, cardHeight, rowStride, totalHeight, cards, headers, cardTopByItemId };
  }

  const sections = groupGridEntries(displayEntries, groupBy, sortDir);
  let cursorY = PAD_TOP;
  for (const sec of sections) {
    const collapsed = Boolean(collapsedGroups[sec.key]);
    headers.push({
      key: sec.key,
      label: sec.label,
      count: sec.entries.length,
      itemIds: sec.itemIds,
      top: cursorY,
      height: GROUP_HEADER_H,
      collapsed,
    });
    cursorY += GROUP_HEADER_H;

    if (!collapsed && sec.entries.length > 0) {
      cursorY += GROUP_MARGIN_BOTTOM;
      for (let i = 0; i < sec.entries.length; i++) {
        const entry = sec.entries[i];
        const row = Math.floor(i / cols);
        const col = i % cols;
        const top = cursorY + row * rowStride;
        const left = PAD_X + col * (cardWidth + GAP);
        cards.push({ entry, left, top });
        cardTopByItemId.set(entry.item.id, top);
        for (const m of entry.burstMembers) {
          if (!cardTopByItemId.has(m.id)) {
            cardTopByItemId.set(m.id, top);
          }
        }
      }
      const rows = Math.ceil(sec.entries.length / cols);
      cursorY += Math.max(0, rows * rowStride - GAP);
    }

    cursorY += GROUP_SECTION_GAP;
  }

  const totalHeight = Math.max(
    PAD_TOP + PAD_BOTTOM,
    sections.length > 0 ? cursorY - GROUP_SECTION_GAP + PAD_BOTTOM : PAD_TOP + PAD_BOTTOM,
  );
  return { cols, cardWidth, cardHeight, rowStride, totalHeight, cards, headers, cardTopByItemId };
}

export function GridView({
  items,
  displayEntries,
  totalCount,
  burstGroupCount,
  burstStackingOn,
  onToggleBurstStacking,
  onlyShowBursts,
  onToggleOnlyShowBursts,
  sortKey,
  sortDir,
  groupBy,
  onChangeSortKey,
  onToggleSortDir,
  onChangeGroupBy,
  onToggleBurstExpand,
  onCompareBurst,
  onFindMatches,
  onOpenProof,
  onOpenDuel,
  onAnalyzeBurstSharpness,
  sharpnessProgress,
  hasSharpnessScores,
  gridColsRef,
  selectedId,
  selectedIds,
  cardMinWidth,
  setCardMinWidth,
  onSelect,
  onSelectAll,
  onInvertSelection,
  onSelectIds,
  onOpenSingle,
  onSetStatus,
  onContextMenu,
  scrollResetKey,
  jumpTrigger = 0,
}: GridViewProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [viewport, setViewport] = useState<{ width: number; height: number }>({
    width: 900,
    height: 600,
  });
  const [hasMeasured, setHasMeasured] = useState<boolean>(false);
  const [scrollTop, setScrollTop] = useState<number>(0);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});

  useEffect(() => {
    setCollapsedGroups({});
  }, [groupBy]);

  const layout = useMemo(
    () =>
      computeGridLayout(
        viewport.width,
        displayEntries,
        groupBy,
        sortDir,
        collapsedGroups,
        cardMinWidth,
      ),
    [viewport.width, displayEntries, groupBy, sortDir, collapsedGroups, cardMinWidth],
  );

  useEffect(() => {
    if (gridColsRef) gridColsRef.current = layout.cols;
  }, [gridColsRef, layout.cols]);

  const displayEntriesRef = useRef(displayEntries);
  displayEntriesRef.current = displayEntries;
  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const cardMinWidthRef = useRef(cardMinWidth);
  cardMinWidthRef.current = cardMinWidth;
  const groupByRef = useRef(groupBy);
  groupByRef.current = groupBy;
  const sortDirRef = useRef(sortDir);
  sortDirRef.current = sortDir;
  const collapsedGroupsRef = useRef(collapsedGroups);
  collapsedGroupsRef.current = collapsedGroups;
  const prevJumpRef = useRef<number>(jumpTrigger);
  const prevResetKeyRef = useRef<number | undefined>(scrollResetKey);
  const prevSelectedIdRef = useRef<string | null>(selectedId);
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;
  const didMountAlignRef = useRef<boolean>(false);
  const pendingInitialScrollRef = useRef<number | null>(null);
  const needsDeferredInitialAlignRef = useRef<boolean>(false);

  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const w = el.clientWidth;
    const h = el.clientHeight;
    if (w > 0 && h > 0) {
      setViewport((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
      setHasMeasured(true);

      const curLayout = computeGridLayout(
        w,
        displayEntriesRef.current,
        groupByRef.current,
        sortDirRef.current,
        collapsedGroupsRef.current,
        cardMinWidthRef.current,
      );
      let initialTop = 0;
      if (selectedId) {
        const top = curLayout.cardTopByItemId.get(selectedId);
        if (top !== undefined && top > 0) {
          const rawCenter = top - Math.max(PAD_TOP, (h - curLayout.cardHeight) / 2);
          const maxScroll = Math.max(0, curLayout.totalHeight - h);
          initialTop = Math.max(0, Math.min(maxScroll, rawCenter));
        }
      }
      pendingInitialScrollRef.current = initialTop;
      needsDeferredInitialAlignRef.current = false;
      el.scrollTop = initialTop;
      setScrollTop(initialTop);
    } else {
      pendingInitialScrollRef.current = null;
      needsDeferredInitialAlignRef.current = true;
    }
    prevSelectedIdRef.current = selectedId;
    didMountAlignRef.current = true;

    const ro = new ResizeObserver(() => {
      const nw = el.clientWidth;
      const nh = el.clientHeight;
      if (nw > 0 && nh > 0) {
        setViewport((prev) => (prev.width === nw && prev.height === nh ? prev : { width: nw, height: nh }));
        setHasMeasured(true);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const measuredW = el.clientWidth;
    const measuredH = el.clientHeight;

    if (needsDeferredInitialAlignRef.current) {
      if (
        !hasMeasured ||
        measuredW <= 0 ||
        measuredH <= 0 ||
        viewport.width !== measuredW ||
        viewport.height !== measuredH
      ) {
        return;
      }
      let initialTop = 0;
      const sid = selectedIdRef.current;
      if (sid) {
        const top = layout.cardTopByItemId.get(sid);
        if (top !== undefined && top > 0) {
          const rawCenter = top - Math.max(PAD_TOP, (viewport.height - layout.cardHeight) / 2);
          const maxScroll = Math.max(0, layout.totalHeight - viewport.height);
          initialTop = Math.max(0, Math.min(maxScroll, rawCenter));
        }
      }
      el.scrollTop = initialTop;
      setScrollTop((prev) => (prev === initialTop ? prev : initialTop));
      needsDeferredInitialAlignRef.current = false;
      return;
    }

    if (pendingInitialScrollRef.current !== null) {
      if (
        measuredW <= 0 ||
        measuredH <= 0 ||
        viewport.width !== measuredW ||
        viewport.height !== measuredH
      ) {
        return;
      }
      const maxScroll = Math.max(0, layout.totalHeight - viewport.height);
      const clamped = Math.max(0, Math.min(maxScroll, pendingInitialScrollRef.current));
      el.scrollTop = clamped;
      setScrollTop((prev) => (prev === clamped ? prev : clamped));
      pendingInitialScrollRef.current = null;
      return;
    }

    if (measuredW <= 0 || measuredH <= 0) return;
    const maxScroll = Math.max(0, layout.totalHeight - measuredH);
    if (el.scrollTop > maxScroll) {
      el.scrollTop = maxScroll;
    }
    const clamped = Math.max(0, Math.min(maxScroll, el.scrollTop));
    setScrollTop((prev) => (prev === clamped ? prev : clamped));
  }, [layout.totalHeight, viewport.width, viewport.height, hasMeasured]);

  useEffect(() => {
    if (scrollResetKey === undefined || scrollResetKey === prevResetKeyRef.current) return;
    prevResetKeyRef.current = scrollResetKey;
    const el = containerRef.current;
    if (!el) return;
    pendingInitialScrollRef.current = null;
    needsDeferredInitialAlignRef.current = false;
    el.scrollTop = 0;
    setScrollTop(0);
  }, [scrollResetKey]);

  useLayoutEffect(() => {
    const isExplicitJump = jumpTrigger !== prevJumpRef.current;
    prevJumpRef.current = jumpTrigger;
    if (!didMountAlignRef.current) return;
    const prevSel = prevSelectedIdRef.current;
    prevSelectedIdRef.current = selectedId;
    if (!selectedId || !containerRef.current) return;
    if (!isExplicitJump && selectedId === prevSel) return;

    const curLayout = layoutRef.current;
    const top = curLayout.cardTopByItemId.get(selectedId);
    if (top === undefined) return;
    const bottom = top + curLayout.cardHeight;
    const el = containerRef.current;
    let targetTop: number | null = null;
    if (isExplicitJump) {
      targetTop = Math.max(
        0,
        top - Math.max(PAD_TOP, (el.clientHeight - curLayout.cardHeight) / 2),
      );
    } else if (top < el.scrollTop + 8) {
      targetTop = Math.max(0, top - PAD_TOP);
    } else if (bottom > el.scrollTop + el.clientHeight - 16) {
      targetTop = bottom - el.clientHeight + 24;
    }
    if (targetTop !== null) {
      const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
      const clamped = Math.max(0, Math.min(maxScroll, targetTop));
      el.scrollTop = clamped;
      setScrollTop(clamped);
    }
  }, [selectedId, jumpTrigger]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const { visibleCards, visibleHeaders } = useMemo(() => {
    const overscan = OVERSCAN_ROWS * layout.rowStride;
    const minY = scrollTop - overscan;
    const maxY = scrollTop + viewport.height + overscan;

    const vCards: PositionedGridCard[] = [];
    const cards = layout.cards;
    // Binary search first card that could intersect [minY, maxY]
    let lo = 0;
    let hi = cards.length;
    const topThreshold = minY - layout.cardHeight;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (cards[mid].top < topThreshold) lo = mid + 1;
      else hi = mid;
    }
    for (let i = lo; i < cards.length; i++) {
      const c = cards[i];
      if (c.top > maxY) break;
      if (c.top + layout.cardHeight >= minY) {
        vCards.push(c);
      }
    }

    const vHeaders = layout.headers.filter(
      (h) => h.top + h.height >= minY && h.top <= maxY,
    );
    return { visibleCards: vCards, visibleHeaders: vHeaders };
  }, [layout, scrollTop, viewport.height]);

  return (
    <div data-cds="Page" className="bg-surface-0 cds-sticky-scroller flex-1 flex flex-col min-h-0">
      {/* Compact Grid Context Bar */}
      <div
        style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
        className="sticky-edge-start bg-surface-1 min-h-[44px] py-1.5 shrink-0 px-4 border-b border-[var(--cds-border)] flex flex-wrap items-center justify-between text-[13px] text-[var(--cds-text-muted)] gap-x-3 gap-y-1.5"
      >
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 min-w-0">
          <span className="tabular-nums whitespace-nowrap">
            显示 <strong className="font-mono text-[var(--cds-text-primary)] font-medium">{items.length}</strong> / {totalCount} 项
            {burstStackingOn && displayEntries.length < items.length && (
              <span className="text-[var(--cds-text-muted)]">
                {" "}· 叠放为 {displayEntries.length} 组
              </span>
            )}
          </span>
          <div className="flex flex-wrap items-center gap-1.5 border-l border-[var(--cds-alpha-2)] pl-3">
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
            <button
              type="button"
              onClick={onFindMatches}
              disabled={!displayEntries.length}
              title="本地精确查重或以当前照片找相似图 (D)"
              className="cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer disabled:opacity-50"
            >
              <ScanSearch className="w-3.5 h-3.5" /> 查重与相似图
            </button>
            <button
              type="button"
              onClick={onOpenProof}
              disabled={!displayEntries.length}
              title="导出离线选片册、编号联系表或核对客户回单 (B)"
              className="cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer disabled:opacity-50"
            >
              <BookOpen className="w-3.5 h-3.5" /> 选片册与回单
            </button>
            <button type="button" onClick={onOpenDuel} disabled={selectedIds.length < 2}
              title="多选照片后逐轮二选一，支持滑动、叠加与差异对比 (V)"
              className="cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer disabled:opacity-50 disabled:cursor-default">
              <GitCompare size={15} /> 逐轮优选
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
                {burstStackingOn && (
                  <button
                    type="button"
                    onClick={onToggleOnlyShowBursts}
                    title="只显示多张连拍叠放组，隐藏单张照片"
                    className={`cds-press inline-flex items-center gap-1.5 px-2.5 h-7.5 rounded-lg text-[12.5px] cursor-pointer transition-colors ${
                      onlyShowBursts
                        ? "bg-sky-600 text-white font-medium shadow-xs"
                        : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                    }`}
                  >
                    仅显示连拍叠放
                  </button>
                )}
                <button
                  type="button"
                  onClick={onAnalyzeBurstSharpness}
                  title={sharpnessProgress ? "停止后保留已完成的评分" : "评测当前筛选中的连拍，整组完成后标出最清晰样张"}
                  className={`cds-press inline-flex items-center gap-1.5 px-3 h-7.5 rounded-lg text-[12.5px] cursor-pointer transition-colors disabled:opacity-50 ${
                    hasSharpnessScores
                      ? "bg-amber-500 text-stone-950 font-semibold shadow-xs"
                      : "bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[var(--cds-text-secondary)]"
                  }`}
                >
                  {sharpnessProgress ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <Sparkles className="w-3.5 h-3.5" />
                  )}
                  {sharpnessProgress
                    ? `停止评测 · ${sharpnessProgress}`
                    : hasSharpnessScores
                    ? "已评最佳锐度"
                    : "锐度推荐"}
                </button>
              </>
            )}

            <div className="flex flex-wrap items-center gap-1.5 border-l border-[var(--cds-alpha-2)] pl-3">
              <div
                className="flex items-center h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] px-1.5 gap-1"
                title="当前文件夹排列方式（记忆到当前目录）"
              >
                <span className="text-[11.5px] text-[var(--cds-text-muted)] pl-1">排列</span>
                <select
                  aria-label="当前文件夹排列方式"
                  value={sortKey}
                  onChange={(e) => onChangeSortKey(e.target.value as SortKey)}
                  className="bg-transparent text-[12px] text-[var(--cds-text-primary)] outline-none cursor-pointer pr-1 h-7"
                >
                  {(Object.keys(SORT_KEY_LABELS) as SortKey[]).map((k) => (
                    <option key={k} value={k}>
                      {SORT_KEY_LABELS[k]}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  onClick={onToggleSortDir}
                  title={
                    sortDir === "asc"
                      ? "当前正序（升序），点击切换为倒序"
                      : "当前倒序（降序），点击切换为正序"
                  }
                  className="inline-flex items-center gap-0.5 px-1.5 h-6 rounded-md hover:bg-[var(--cds-alpha-2)] text-[11.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                >
                  {sortDir === "asc" ? (
                    <ArrowUp className="w-3 h-3" />
                  ) : (
                    <ArrowDown className="w-3 h-3" />
                  )}
                  <span>{sortDir === "asc" ? "正序" : "倒序"}</span>
                </button>
              </div>

              <div
                className="flex items-center h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] px-1.5 gap-1"
                title="当前文件夹分组方式（参考 Windows 资源管理器分组，记忆到当前目录）"
              >
                <span className="text-[11.5px] text-[var(--cds-text-muted)] pl-1">分组</span>
                <select
                  aria-label="当前文件夹分组方式"
                  value={groupBy}
                  onChange={(e) => onChangeGroupBy(e.target.value as GroupByKey)}
                  className="bg-transparent text-[12px] text-[var(--cds-text-primary)] outline-none cursor-pointer pr-1 h-7"
                >
                  {(Object.keys(GROUP_BY_LABELS) as GroupByKey[]).map((g) => (
                    <option key={g} value={g}>
                      {GROUP_BY_LABELS[g]}
                    </option>
                  ))}
                </select>
              </div>
            </div>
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
        {displayEntries.length === 0 ? (
          <div className="h-full flex flex-col items-center justify-center gap-2 text-[13.5px] text-[var(--cds-text-muted)] px-6 text-center">
            {burstStackingOn && onlyShowBursts && items.length > 0 ? (
              <>
                <p>当前筛选条件下没有符合的连拍叠放组</p>
                <button
                  type="button"
                  onClick={onToggleOnlyShowBursts}
                  className="cds-press px-3 h-7.5 rounded-lg bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] text-[12.5px] text-[var(--cds-text-primary)] cursor-pointer"
                >
                  关闭「仅显示连拍叠放」查看全部素材
                </button>
              </>
            ) : (
              <p>当前目录下没有匹配的素材</p>
            )}
          </div>
        ) : (
        <div
          className="relative w-full"
          style={{ height: `${layout.totalHeight}px` }}
        >
          {visibleHeaders.map((header) => (
            <div
              key={header.key}
              style={{
                position: "absolute",
                top: `${header.top}px`,
                left: `${PAD_X}px`,
                right: `${PAD_X}px`,
                height: `${header.height}px`,
                borderBottomWidth: "var(--cds-ring-hairline)",
              }}
              className="flex items-center justify-between border-b border-[var(--cds-border)] pr-1 select-none"
            >
              <button
                type="button"
                onClick={() =>
                  setCollapsedGroups((prev) => ({
                    ...prev,
                    [header.key]: !prev[header.key],
                  }))
                }
                className="flex items-center gap-2 text-left min-w-0 cursor-pointer group"
              >
                {header.collapsed ? (
                  <ChevronRight className="w-4 h-4 text-[var(--cds-text-muted)] group-hover:text-[var(--cds-text-primary)] shrink-0" />
                ) : (
                  <ChevronDown className="w-4 h-4 text-[var(--cds-text-muted)] group-hover:text-[var(--cds-text-primary)] shrink-0" />
                )}
                <span className="text-[13.5px] font-semibold text-[var(--cds-text-primary)] truncate">
                  {header.label}
                </span>
                <span className="px-2 py-0.5 rounded-full bg-[var(--cds-fill-secondary)] font-mono text-[11.5px] text-[var(--cds-text-muted)] tabular-nums shrink-0">
                  {header.count}
                </span>
              </button>
              {onSelectIds && header.itemIds.length > 0 && (
                <button
                  type="button"
                  onClick={() => onSelectIds(header.itemIds)}
                  className="px-2.5 h-6.5 rounded-md text-[12px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] cursor-pointer shrink-0"
                >
                  全选本组
                </button>
              )}
            </div>
          ))}

          {visibleCards.map(({ entry, left, top }) => {
            const item = entry.item;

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
        )}
      </div>
    </div>
  );
}
