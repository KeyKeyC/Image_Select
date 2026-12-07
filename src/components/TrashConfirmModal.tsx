import { useMemo } from "react";
import { AlertTriangle, Trash2 } from "lucide-react";
import type { MediaItem } from "../types";
import { IS_MAC } from "../utils/platform";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";

interface TrashConfirmModalProps {
  items: MediaItem[];
  trashing: boolean;
  onConfirm: () => void;
  onClose: () => void;
}

function listAssociatedFiles(items: MediaItem[]): string[] {
  const files: string[] = [];
  for (const item of items) {
    if (item.jpg_path) files.push(item.jpg_path);
    if (item.raw_path) files.push(item.raw_path);
    if (item.video_path) files.push(item.video_path);
  }
  return files;
}

export function TrashConfirmModal({
  items,
  trashing,
  onConfirm,
  onClose,
}: TrashConfirmModalProps) {
  const fileList = useMemo(() => listAssociatedFiles(items), [items]);
  const pairedCount = useMemo(
    () => items.filter((i) => i.jpg_path && i.raw_path).length,
    [items]
  );

  const trashName = IS_MAC ? "废纸篓 (Trash)" : "系统回收站";

  return (
    <CdsDialog
      size="sm"
      tone="danger"
      titleId="trash-modal-title"
      title={`移入${trashName}确认`}
      subtitle={`安全回收：不永久粉碎，可在${trashName}中随时还原`}
      icon={<AlertTriangle className="w-4 h-4" />}
      preventClose={trashing}
      closeLabel="取消移入回收站"
      onClose={onClose}
      bodyClassName="space-y-3.5"
      footer={
        <>
          <span className="text-[12.5px] text-[var(--cds-text-muted)]">
            请确认不再保留这些素材
          </span>
          <div className="flex items-center gap-2">
            <CdsButton
              variant="secondary"
              size="md"
              disabled={trashing}
              onClick={onClose}
            >
              取消 (Esc)
            </CdsButton>
            <CdsButton
              variant="danger"
              size="md"
              disabled={items.length === 0}
              isLoading={trashing}
              onClick={onConfirm}
              icon={<Trash2 className="w-4 h-4" />}
            >
              {trashing ? "正在移入…" : `确认移入${trashName}`}
            </CdsButton>
          </div>
        </>
      }
    >
      <div
        className="rounded-xl bg-[var(--cds-surface-1)] p-4 space-y-2.5 text-[13.5px]"
        style={{ boxShadow: "var(--cds-panel-shadow)" }}
      >
        <div className="flex items-center justify-between text-[var(--cds-text-primary)]">
          <span>将移出素材组数</span>
          <span className="font-mono font-semibold tabular-nums text-[var(--cds-status-reject)]">
            {items.length} 组
          </span>
        </div>
        <div className="flex items-center justify-between text-[var(--cds-text-secondary)]">
          <span>涉及原始磁盘文件</span>
          <span className="tabular-nums">
            至少 {fileList.length} 个（含同组配对及 .xmp 伴随文件）
          </span>
        </div>
        {pairedCount > 0 && (
          <p className="text-[12.5px] text-[var(--cds-status-warn)] leading-relaxed pt-2 border-t border-[var(--cds-alpha-2)]">
            其中 {pairedCount} 组为 JPG + RAW 配对拍摄，将一并将 JPG、RAW 与对应 .xmp 移入{trashName}。
          </p>
        )}
      </div>

      <div
        className="cds-scroll-fade-y max-h-40 overflow-y-auto rounded-xl bg-[var(--cds-surface-1)] p-3 space-y-1.5"
        style={{ boxShadow: "var(--cds-panel-shadow)" }}
      >
        {items.slice(0, 8).map((item) => (
          <div
            key={item.id}
            className="flex items-center justify-between text-[12.5px] text-[var(--cds-text-secondary)] gap-2 py-0.5"
          >
            <span className="truncate font-mono">{item.base_name}</span>
            <span className="text-[12px] text-[var(--cds-text-muted)] font-mono shrink-0">
              {item.media_type === "video"
                ? "VIDEO"
                : item.jpg_path && item.raw_path
                ? "JPG+RAW"
                : item.raw_path
                ? "RAW"
                : "JPG"}
            </span>
          </div>
        ))}
        {items.length > 8 && (
          <div className="text-[12.5px] text-[var(--cds-text-muted)] pt-1">
            …以及另外 {items.length - 8} 组素材
          </div>
        )}
      </div>
    </CdsDialog>
  );
}
