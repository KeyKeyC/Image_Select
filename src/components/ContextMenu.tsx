import { useEffect, useRef } from "react";
import {
  Check,
  Columns2,
  Copy,
  FolderSearch,
  Link2,
  Maximize2,
  RotateCcw,
  X,
} from "lucide-react";
import type { MediaItem, MediaStatus } from "../types";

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
  onOpenSingle,
  onCompare,
  onCopyFiles,
  onCopyPath,
  onRevealFile,
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const close = () => onClose();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);

  const left = Math.min(menu.x, window.innerWidth - 228);
  const top = Math.min(menu.y, window.innerHeight - 310);
  const isBatch = menu.targetIds.length > 1;
  const primaryPath =
    menu.item.jpg_path || menu.item.raw_path || menu.item.video_path || "";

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
      className={`w-full h-8 px-2.5 rounded-lg flex items-center justify-between text-xs hover:bg-[var(--cds-alpha-2)] cursor-pointer transition-colors ${toneClass}`}
    >
      <span className="flex items-center gap-2 truncate">
        {icon}
        <span className="truncate">{label}</span>
      </span>
      {shortcut && (
        <span className="text-[10px] text-[var(--cds-text-muted)] font-mono pl-3">
          {shortcut}
        </span>
      )}
    </button>
  );

  return (
    <div
      ref={menuRef}
      style={{ left: `${Math.max(8, left)}px`, top: `${Math.max(8, top)}px` }}
      onContextMenu={(e) => e.preventDefault()}
      className="liquid-glass fixed z-50 w-56 rounded-xl p-1.5 space-y-0.5 shadow-2xl"
    >
      <div className="px-2.5 py-1 text-[10px] font-medium text-[var(--cds-text-muted)] truncate">
        {isBatch
          ? `已选 ${menu.targetIds.length} 项素材`
          : menu.item.base_name}
      </div>

      {row(
        <Check className="w-3.5 h-3.5 text-emerald-500" />,
        isBatch ? `批量保留 (${menu.targetIds.length})` : "保留",
        "P",
        () => onSetStatus(menu.targetIds, "keep"),
        "text-emerald-500 font-medium"
      )}
      {row(
        <X className="w-3.5 h-3.5 text-rose-500" />,
        isBatch ? `批量去除 (${menu.targetIds.length})` : "去除",
        "X",
        () => onSetStatus(menu.targetIds, "reject"),
        "text-rose-500 font-medium"
      )}
      {row(
        <RotateCcw className="w-3.5 h-3.5 text-[var(--cds-text-muted)]" />,
        "重置为待审",
        "U",
        () => onSetStatus(menu.targetIds, "pending")
      )}

      <div className="my-1 border-t border-[var(--cds-alpha-2)]" />

      {!isBatch &&
        row(
          <Maximize2 className="w-3.5 h-3.5 text-[#c6613f]" />,
          "大图精审",
          "G",
          () => onOpenSingle(menu.item.id)
        )}
      {row(
        <Columns2 className="w-3.5 h-3.5 text-[#c6613f]" />,
        isBatch ? "并排对比所选" : "与下一张并排对比",
        "C",
        onCompare
      )}

      <div className="my-1 border-t border-[var(--cds-alpha-2)]" />

      {row(
        <Copy className="w-3.5 h-3.5" />,
        isBatch ? `复制 ${menu.targetItems.length} 个文件` : "复制文件",
        "Ctrl+C",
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
          typeof navigator !== "undefined" && /Mac/i.test(navigator.platform)
            ? "在访达 (Finder) 中显示"
            : "在资源管理器中显示",
          null,
          () => onRevealFile(primaryPath)
        )}
    </div>
  );
}
