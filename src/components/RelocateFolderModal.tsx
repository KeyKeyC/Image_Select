import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, CheckCircle2, FolderOpen, FolderSearch, Trash2 } from "lucide-react";
import type {
  HistoryEntry,
  RelocateFolderResult,
  RelocateInspectResult,
  RelocateRequest,
} from "../types";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";

interface RelocateFolderModalProps {
  request: RelocateRequest;
  history: HistoryEntry[];
  onClose: () => void;
  onRelocatedPath: (oldPath: string, res: RelocateFolderResult) => void;
  onRemoveMissing: (oldPath: string, projectId: string | null) => void;
  onOpenRemainingValid?: (validPaths: string[], projectId: string | null) => void;
}

function normPath(p: string): string {
  return p.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
}

function folderBaseName(p: string): string {
  const cleaned = p.replace(/[\\/]+$/, "");
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

interface PendingEmptyConfirm {
  oldPath: string;
  pickedPath: string;
}

export function RelocateFolderModal({
  request,
  history,
  onClose,
  onRelocatedPath,
  onRemoveMissing,
  onOpenRemainingValid,
}: RelocateFolderModalProps) {
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [pickingPath, setPickingPath] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string>("");
  const [pendingEmpty, setPendingEmpty] = useState<PendingEmptyConfirm | null>(null);

  const missingPathsKey = request.missingPaths.join("\0");
  useEffect(() => {
    setErrorMsg("");
    setPendingEmpty((prev) =>
      prev && request.missingPaths.includes(prev.oldPath) ? prev : null
    );
  }, [missingPathsKey]);

  const historyMap = useMemo(() => {
    const map = new Map<string, HistoryEntry>();
    for (const h of history) {
      map.set(normPath(h.path), h);
    }
    return map;
  }, [history]);

  const executeRelocate = async (oldPath: string, newPath: string) => {
    setBusyPath(oldPath);
    setErrorMsg("");
    setPendingEmpty(null);
    try {
      const res = await invoke<RelocateFolderResult>("relocate_folder_path", {
        oldPath,
        newPath,
      });
      onRelocatedPath(oldPath, res);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setBusyPath(null);
    }
  };

  const handlePickReplacement = async (oldPath: string) => {
    setErrorMsg("");
    setPendingEmpty(null);
    setPickingPath(oldPath);
    try {
      const picked = await invoke<string | null>("pick_folder", {
        title: `重新选择「${folderBaseName(oldPath)}」移动后的文件夹`,
      });
      if (!picked) return;

      const inspect = await invoke<RelocateInspectResult>("inspect_relocate_target", {
        newPath: picked,
      });
      if (!inspect.exists) {
        setErrorMsg(`所选路径无效或不存在: ${picked}`);
        return;
      }
      if (!inspect.has_db && inspect.media_count === 0) {
        setPendingEmpty({ oldPath, pickedPath: picked });
        return;
      }
      await executeRelocate(oldPath, picked);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setPickingPath(null);
    }
  };

  const isLocked = busyPath !== null || pickingPath !== null;
  const isProject = request.mode === "project";
  const hasRemainingValid = isProject && request.validPaths.length > 0;

  return (
    <CdsDialog
      titleId="relocate-folder-dialog-title"
      title={isProject ? "项目中部分文件夹已移动" : "原文件夹路径已失效"}
      subtitle={
        isProject && request.projectName
          ? `项目「${request.projectName}」有 ${request.missingPaths.length} 个目录在原位置找不到，可重新指定新路径并自动迁移审片数据`
          : "原路径可能已被移动、重命名或位于未接入的外接盘，重新指向新位置即可无损继承历史进度与标签"
      }
      icon={<FolderSearch className="w-4.5 h-4.5 text-[var(--cds-status-warn)]" />}
      size="md"
      preventClose={isLocked}
      onClose={onClose}
      footer={
        <div className="w-full flex items-center justify-between gap-2">
          <div>
            {hasRemainingValid && onOpenRemainingValid && (
              <CdsButton
                variant="secondary"
                size="sm"
                disabled={isLocked}
                onClick={() => onOpenRemainingValid(request.validPaths, request.projectId)}
              >
                跳过缺失，先打开其余 {request.validPaths.length} 个目录
              </CdsButton>
            )}
          </div>
          <CdsButton
            variant="ghost"
            size="sm"
            disabled={isLocked}
            onClick={onClose}
          >
            关闭
          </CdsButton>
        </div>
      }
    >
      <div className="space-y-3">
        {errorMsg && (
          <div className="rounded-xl px-3.5 py-2.5 text-[13px] bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)] flex items-start gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
            <span className="break-all">{errorMsg}</span>
          </div>
        )}

        <div className="space-y-2.5">
          {request.missingPaths.map((missingPath) => {
            const hEntry = historyMap.get(normPath(missingPath));
            const base = folderBaseName(missingPath);
            const displayName = hEntry?.note?.trim() ? `${hEntry.note.trim()} [${base}]` : base;
            const isBusy = busyPath === missingPath;
            const showEmptyConfirm = pendingEmpty?.oldPath === missingPath;

            return (
              <div
                key={missingPath}
                style={{ borderWidth: "var(--cds-ring-hairline)" }}
                className="rounded-xl bg-surface-1 border border-[var(--cds-border)] p-3.5 space-y-2.5"
              >
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex items-center gap-2">
                      <AlertTriangle className="w-4 h-4 shrink-0 text-[var(--cds-status-warn)]" />
                      <span className="text-[14px] font-medium text-[var(--cds-text-primary)] truncate">
                        {displayName}
                      </span>
                      {hEntry && hEntry.total > 0 && (
                        <span className="font-mono text-[12px] tabular-nums px-2 py-0.5 rounded-full bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)] shrink-0">
                          已审 {hEntry.reviewed}/{hEntry.total} · ✓{hEntry.kept}
                        </span>
                      )}
                    </div>
                    <div className="font-mono text-[12px] text-[var(--cds-text-muted)] break-all">
                      原路径：{missingPath}
                    </div>
                  </div>
                </div>

                {showEmptyConfirm ? (
                  <div className="rounded-lg bg-[var(--cds-status-warn-bg)] px-3 py-2.5 space-y-2">
                    <div className="text-[12.5px] text-[var(--cds-text-primary)] leading-relaxed">
                      所选目录 <span className="font-mono break-all">{pendingEmpty.pickedPath}</span> 下未检测到图片/视频或审片库文件，确定仍要重定向到此处吗？
                    </div>
                    <div className="flex items-center justify-end gap-2">
                      <CdsButton
                        variant="ghost"
                        size="xs"
                        disabled={isLocked}
                        onClick={() => setPendingEmpty(null)}
                      >
                        取消
                      </CdsButton>
                      <CdsButton
                        variant="secondary"
                        size="xs"
                        disabled={isLocked}
                        onClick={() => handlePickReplacement(missingPath)}
                      >
                        重新选择
                      </CdsButton>
                      <CdsButton
                        variant="primary"
                        size="xs"
                        isLoading={isBusy}
                        disabled={isLocked}
                        icon={<CheckCircle2 className="w-3.5 h-3.5" />}
                        onClick={() => executeRelocate(missingPath, pendingEmpty.pickedPath)}
                      >
                        确认绑定
                      </CdsButton>
                    </div>
                  </div>
                ) : (
                  <div className="flex items-center justify-end gap-2">
                    <CdsButton
                      variant="ghost"
                      size="sm"
                      disabled={isLocked}
                      icon={<Trash2 className="w-3.5 h-3.5" />}
                      onClick={() => onRemoveMissing(missingPath, request.projectId)}
                    >
                      移除记录
                    </CdsButton>
                    <CdsButton
                      variant="primary"
                      size="sm"
                      isLoading={isBusy || pickingPath === missingPath}
                      disabled={isLocked}
                      icon={<FolderOpen className="w-3.5 h-3.5" />}
                      onClick={() => handlePickReplacement(missingPath)}
                    >
                      重新选择文件夹
                    </CdsButton>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </CdsDialog>
  );
}
