import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { IS_MAC, MOD_KEY } from "../utils/platform";
import {
  Check,
  Columns2,
  Copy,
  FlipHorizontal2,
  FlipVertical2,
  FolderSearch,
  Link2,
  Maximize2,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Star,
  Trash2,
  X,
} from "lucide-react";
import type { ColorLabel, MediaItem, MediaStatus, TransformAction } from "../types";
import { COLOR_LABELS } from "../utils/labels";
import { hasCustomTransform } from "../utils/transform";

export interface ContextMenuState {
  x: number;
  y: number;
  item: MediaItem;
  targetIds: string[];
  targetItems: MediaItem[];
}

interface ContextMenuProps {
  menu: ContextMenuState;
  onClose: () => void;
  onSetStatus: (ids: string[], status: MediaStatus) => void;
  onSetRating: (ids: string[], rating: number) => void;
  onSetColorLabel: (ids: string[], color: ColorLabel) => void;
  onTransformItems?: (ids: string[], action: TransformAction) => void;
  onTrashItems: (items: MediaItem[]) => void;
  onOpenSingle: (id: string) => void;
  onCompare: () => void;
  onCopyFiles: (items: MediaItem[]) => void;
  onCopyPath: (path: string) => void;
  onRevealFile: (path: string) => void;
}

export function ContextMenu({
  menu,
  onClose,
  onSetStatus,
  onSetRating,
  onSetColorLabel,
  onTransformItems,
  onTrashItems,
  onOpenSingle,
  onCompare,
  onCopyFiles,
  onCopyPath,
  onRevealFile,
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const isBatch = menu.targetIds.length > 1;
  const primaryPath =
    menu.item.jpg_path || menu.item.raw_path || menu.item.video_path || "";
  const [pos, setPos] = useState<{ left: number; top: number }>(() => ({
    left: Math.max(8, Math.min(menu.x, window.innerWidth - 268)),
    top: Math.max(8, Math.min(menu.y, window.innerHeight - 440)),
  }));

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const margin = 8;
    const w = el.offsetWidth || 256;
    const h = Math.min(
      el.offsetHeight || 440,
      Math.max(0, window.innerHeight - margin * 2)
    );
    const maxLeft = Math.max(margin, window.innerWidth - w - margin);
    const maxTop = Math.max(margin, window.innerHeight - h - margin);
    const nextLeft = Math.max(margin, Math.min(menu.x, maxLeft));
    const nextTop = Math.max(margin, Math.min(menu.y, maxTop));
    setPos((prev) =>
      prev.left === nextLeft && prev.top === nextTop
        ? prev
        : { left: nextLeft, top: nextTop }
    );
  }, [menu, isBatch, primaryPath, onTransformItems]);

  useEffect(() => {
    const close = () => onClose();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    const onMouseDown = (e: MouseEvent) => {
      if (
        menuRef.current &&
        e.target instanceof Node &&
        menuRef.current.contains(e.target)
      ) {
        return;
      }
      onClose();
    };
    const onOutsideContextMenu = (e: MouseEvent) => {
      if (
        menuRef.current &&
        e.target instanceof Node &&
        menuRef.current.contains(e.target)
      ) {
        return;
      }
      onClose();
    };
    const onWheel = (e: WheelEvent) => {
      const el = menuRef.current;
      if (
        el &&
        e.target instanceof Node &&
        el.contains(e.target) &&
        el.scrollHeight > el.clientHeight
      ) {
        return;
      }
      onClose();
    };
    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("contextmenu", onOutsideContextMenu, true);
    window.addEventListener("wheel", onWheel, { passive: true, capture: true });
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("contextmenu", onOutsideContextMenu, true);
      window.removeEventListener("wheel", onWheel, { capture: true });
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
    };
  }, [onClose]);

  const row = (
    icon: React.ReactNode,
    label: string,
    shortcut: string | null,
    onClick: () => void,
    toneClass = "text-[var(--cds-text-primary)]"
  ) => (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        onClick();
        onClose();
      }}
      className={`w-full h-9 px-3 rounded-lg flex items-center justify-between text-[13.5px] hover:bg-[var(--cds-alpha-2)] cursor-pointer transition-colors ${toneClass}`}
    >
      <span className="flex items-center gap-2.5 truncate">
        {icon}
        <span className="truncate">{label}</span>
      </span>
      {shortcut && (
        <span className="text-[12px] text-[var(--cds-text-muted)] font-mono pl-3">
          {shortcut}
        </span>
      )}
    </button>
  );

  return (
    <div
      ref={menuRef}
      data-cds="Menu"
      style={{ left: `${pos.left}px`, top: `${pos.top}px` }}
      onContextMenu={(e) => e.preventDefault()}
      className="cds-popover-surface cds-dialog-enter fixed z-50 w-64 max-h-[calc(100vh-16px)] overflow-y-auto cds-scroll-fade-y rounded-xl p-1.5 space-y-0.5"
    >
      <div className="px-3 py-1.5 text-[12px] font-medium text-[var(--cds-text-muted)] truncate">
        {isBatch
          ? `已选 ${menu.targetIds.length} 项素材`
          : menu.item.base_name}
      </div>

      {row(
        <Check className="w-3.5 h-3.5 text-[var(--cds-status-keep)]" />,
        isBatch ? `批量保留 (${menu.targetIds.length})` : "保留",
        "P",
        () => onSetStatus(menu.targetIds, "keep"),
        "text-[var(--cds-status-keep)] font-medium"
      )}
      {row(
        <X className="w-3.5 h-3.5 text-[var(--cds-status-reject)]" />,
        isBatch ? `批量去除 (${menu.targetIds.length})` : "去除",
        "X",
        () => onSetStatus(menu.targetIds, "reject"),
        "text-[var(--cds-status-reject)] font-medium"
      )}
      {row(
        <RotateCcw className="w-3.5 h-3.5 text-[var(--cds-text-muted)]" />,
        "重置为待审",
        "U",
        () => onSetStatus(menu.targetIds, "pending")
      )}

      {/* Quick Stars + Color Label Strip */}
      <div
        className="px-2 py-2 space-y-1.5 border-t border-[var(--cds-alpha-2)] mt-1"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-1">
          <div className="flex items-center">
            {[1, 2, 3, 4, 5].map((star) => (
              <button
                key={star}
                type="button"
                aria-label={`${star}星`}
                title={`${star}星`}
                onClick={() => {
                  onSetRating(
                    menu.targetIds,
                    !isBatch && menu.item.rating === star ? 0 : star
                  );
                  onClose();
                }}
                className="w-6 h-6 rounded-md flex items-center justify-center hover:bg-[var(--cds-alpha-2)] cursor-pointer"
              >
                <Star
                  className={`w-3.5 h-3.5 ${
                    !isBatch && menu.item.rating >= star
                      ? "fill-amber-400 text-amber-500"
                      : "text-[var(--cds-text-muted)]"
                  }`}
                />
              </button>
            ))}
          </div>
          {!isBatch && menu.item.rating > 0 && (
            <button
              type="button"
              onClick={() => {
                onSetRating(menu.targetIds, 0);
                onClose();
              }}
              className="text-[12px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] px-1.5 cursor-pointer"
            >
              清星
            </button>
          )}
        </div>

        <div className="flex items-center justify-between gap-1">
          <div className="flex items-center gap-0.5">
            {COLOR_LABELS.map((c) => {
              const active = !isBatch && menu.item.color_label === c.id;
              return (
                <button
                  key={c.id}
                  type="button"
                  aria-label={`${c.name}色标`}
                  title={`${c.name}色标`}
                  onClick={() => {
                    onSetColorLabel(menu.targetIds, active ? "" : c.id);
                    onClose();
                  }}
                  className="w-6 h-6 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-1)] cursor-pointer"
                >
                  <span
                    className={`w-3.5 h-3.5 rounded-full ${c.bgClass} transition-transform ${
                      active
                        ? "ring-2 ring-[var(--cds-text-primary)] ring-offset-1 ring-offset-[var(--cds-surface-popover)] scale-110"
                        : "opacity-75 hover:opacity-100"
                    }`}
                  />
                </button>
              );
            })}
          </div>
          {!isBatch && menu.item.color_label !== "" && (
            <button
              type="button"
              onClick={() => {
                onSetColorLabel(menu.targetIds, "");
                onClose();
              }}
              className="text-[12px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] px-1.5 cursor-pointer"
            >
              清色
            </button>
          )}
        </div>
      </div>

      <div className="my-1 border-t border-[var(--cds-alpha-2)]" />

      {onTransformItems && (
        <>
          <div className="px-3 py-1.5 flex items-center justify-between gap-2">
            <span className="text-[12px] text-[var(--cds-text-muted)]">旋转/翻转</span>
            <div className="flex items-center gap-0.5">
              <button
                type="button"
                title="逆时针旋转 90° (Shift+R)"
                onClick={() => {
                  onTransformItems(menu.targetIds, "ccw90");
                  onClose();
                }}
                className="w-6.5 h-6.5 rounded flex items-center justify-center text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              >
                <RotateCcw className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                title="顺时针旋转 90° (R)"
                onClick={() => {
                  onTransformItems(menu.targetIds, "cw90");
                  onClose();
                }}
                className="w-6.5 h-6.5 rounded flex items-center justify-center text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              >
                <RotateCw className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                title="旋转 180°"
                onClick={() => {
                  onTransformItems(menu.targetIds, "rot180");
                  onClose();
                }}
                className="h-6.5 px-1.5 rounded flex items-center justify-center text-[11px] font-mono text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              >
                180°
              </button>
              <button
                type="button"
                title="水平左右翻转"
                onClick={() => {
                  onTransformItems(menu.targetIds, "flipH");
                  onClose();
                }}
                className="w-6.5 h-6.5 rounded flex items-center justify-center text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              >
                <FlipHorizontal2 className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                title="垂直上下翻转"
                onClick={() => {
                  onTransformItems(menu.targetIds, "flipV");
                  onClose();
                }}
                className="w-6.5 h-6.5 rounded flex items-center justify-center text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              >
                <FlipVertical2 className="w-3.5 h-3.5" />
              </button>
              {menu.targetItems.some((m) => hasCustomTransform(m)) && (
                <button
                  type="button"
                  title="还原方向"
                  onClick={() => {
                    onTransformItems(menu.targetIds, "reset");
                    onClose();
                  }}
                  className="w-6.5 h-6.5 rounded flex items-center justify-center text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-2)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <RefreshCw className="w-3 h-3" />
                </button>
              )}
            </div>
          </div>
          <div className="my-1 border-t border-[var(--cds-alpha-2)]" />
        </>
      )}

      {!isBatch &&
        row(
          <Maximize2 className="w-3.5 h-3.5 text-[var(--cds-text-accent)]" />,
          "大图精审",
          "G",
          () => onOpenSingle(menu.item.id)
        )}
      {row(
        <Columns2 className="w-3.5 h-3.5 text-[var(--cds-text-accent)]" />,
        isBatch ? "并排对比所选" : "与下一张并排对比",
        "C",
        onCompare
      )}

      <div className="my-1 border-t border-[var(--cds-alpha-2)]" />

      {row(
        <Copy className="w-3.5 h-3.5" />,
        isBatch ? `复制 ${menu.targetItems.length} 个文件` : "复制文件",
        `${MOD_KEY}+C`,
        () => onCopyFiles(menu.targetItems)
      )}
      {!isBatch &&
        primaryPath &&
        row(
          <Link2 className="w-3.5 h-3.5" />,
          "复制文件路径",
          null,
          () => onCopyPath(primaryPath)
        )}
      {!isBatch &&
        primaryPath &&
        row(
          <FolderSearch className="w-3.5 h-3.5" />,
          IS_MAC ? "在访达 (Finder) 中显示" : "在资源管理器中显示",
          null,
          () => onRevealFile(primaryPath)
        )}

      <div className="my-1 border-t border-[var(--cds-alpha-2)]" />

      {row(
        <Trash2 className="w-3.5 h-3.5 text-[var(--cds-status-reject)]" />,
        isBatch
          ? `移入回收站 (${menu.targetItems.length} 组)…`
          : IS_MAC
          ? "移入废纸篓…"
          : "移入系统回收站…",
        null,
        () => onTrashItems(menu.targetItems),
        "text-[var(--cds-status-reject)] font-medium"
      )}
    </div>
  );
}
