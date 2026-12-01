import { Loader2, X } from "lucide-react";
import type { ExtractProgress, ExtractResult, FolderLayout } from "../types";

export type ExtractScope = "keep_all" | "filtered_keep" | "filtered_all";

interface ExtractModalProps {
  keepCount: number;
  filteredKeepCount: number;
  filteredCount: number;
  extractScope: ExtractScope;
  setExtractScope: (s: ExtractScope) => void;
  extractDir: string;
  setExtractDir: (dir: string) => void;
  extractMode: "copy" | "move";
  setExtractMode: (mode: "copy" | "move") => void;
  rawOption: "both" | "jpg_only" | "raw_only";
  setRawOption: (opt: "both" | "jpg_only" | "raw_only") => void;
  folderLayout: FolderLayout;
  setFolderLayout: (val: FolderLayout) => void;
  extracting: boolean;
  progress: ExtractProgress | null;
  extractResult: ExtractResult | null;
  onChooseDir: () => void;
  onExtract: () => void;
  onCancelExtract: () => void;
  onClose: () => void;
}

export function ExtractModal({
  keepCount,
  filteredKeepCount,
  filteredCount,
  extractScope,
  setExtractScope,
  extractDir,
  setExtractDir,
  extractMode,
  setExtractMode,
  rawOption,
  setRawOption,
  folderLayout,
  setFolderLayout,
  extracting,
  progress,
  extractResult,
  onChooseDir,
  onExtract,
  onCancelExtract,
  onClose,
}: ExtractModalProps) {
  const activeCount =
    extractScope === "keep_all"
      ? keepCount
      : extractScope === "filtered_keep"
      ? filteredKeepCount
      : filteredCount;

  const pct =
    progress && progress.total > 0
      ? Math.round((progress.current / progress.total) * 100)
      : 0;

  return (
    <div
      className="fixed inset-0 z-50 bg-black/50 backdrop-blur-sm flex items-center justify-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="extract-modal-title"
    >
      <div className="liquid-glass w-full max-w-md rounded-2xl p-5 space-y-4">
        <div className="flex items-center justify-between">
          <h2
            id="extract-modal-title"
            className="text-base font-semibold text-[var(--cds-text-primary)]"
          >
            提取文件（将提取 {activeCount} 项）
          </h2>
          <button
            type="button"
            aria-label="关闭提取弹窗"
            disabled={extracting}
            onClick={onClose}
            className="cds-press w-7 h-7 rounded-full flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] disabled:opacity-35 cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="space-y-3.5 text-sm">
          <div>
            <label className="block text-xs text-[var(--cds-text-secondary)] mb-1.5">
              提取范围
            </label>
            <select
              disabled={extracting}
              value={extractScope}
              onChange={(e) => setExtractScope(e.target.value as ExtractScope)}
              className="w-full h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-2.5 text-xs text-[var(--cds-text-primary)] outline-none focus:border-[#c6613f]"
            >
              <option value="keep_all">全部已保留素材 ({keepCount} 项)</option>
              <option value="filtered_keep">
                当前筛选结果中的保留项 ({filteredKeepCount} 项)
              </option>
              <option value="filtered_all">
                当前筛选的全部结果（如按标签提取，{filteredCount} 项）
              </option>
            </select>
          </div>

          <div>
            <label className="block text-xs text-[var(--cds-text-secondary)] mb-1.5">
              目标文件夹
            </label>
            <div className="flex gap-2">
              <input
                type="text"
                disabled={extracting}
                value={extractDir}
                onChange={(e) => setExtractDir(e.target.value)}
                className="flex-1 h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-3 text-xs text-[var(--cds-text-primary)] outline-none focus:border-[#c6613f]"
              />
              <button
                type="button"
                disabled={extracting}
                onClick={onChooseDir}
                className="cds-press h-8 px-3 rounded-lg bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] border border-[var(--cds-alpha-2)] text-xs text-[var(--cds-text-primary)] cursor-pointer"
              >
                浏览…
              </button>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-xs text-[var(--cds-text-secondary)] mb-1.5">
                操作方式
              </label>
              <select
                disabled={extracting}
                value={extractMode}
                onChange={(e) =>
                  setExtractMode(e.target.value as "copy" | "move")
                }
                className="w-full h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-2.5 text-xs text-[var(--cds-text-primary)] outline-none focus:border-[#c6613f]"
              >
                <option value="copy">复制（安全推荐）</option>
                <option value="move">移动（从原目录移走）</option>
              </select>
            </div>

            <div>
              <label className="block text-xs text-[var(--cds-text-secondary)] mb-1.5">
                JPG + RAW 选项
              </label>
              <select
                disabled={extracting}
                value={rawOption}
                onChange={(e) =>
                  setRawOption(
                    e.target.value as "both" | "jpg_only" | "raw_only"
                  )
                }
                className="w-full h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-2.5 text-xs text-[var(--cds-text-primary)] outline-none focus:border-[#c6613f]"
              >
                <option value="both">成对全部提取</option>
                <option value="jpg_only">仅提取 JPG</option>
                <option value="raw_only">仅提取 RAW</option>
              </select>
            </div>
          </div>

          <div>
            <label className="block text-xs text-[var(--cds-text-secondary)] mb-1.5">
              导出目录组织方式（自动同步伴随 XMP）
            </label>
            <select
              disabled={extracting}
              value={folderLayout}
              onChange={(e) => setFolderLayout(e.target.value as FolderLayout)}
              className="w-full h-8 bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)] rounded-lg px-2.5 text-xs text-[var(--cds-text-primary)] outline-none focus:border-[#c6613f]"
            >
              <option value="flat">平铺放入目标文件夹</option>
              <option value="by_type">按文件类型分组（JPG / RAW / Video）</option>
              <option value="by_tag">按标签分目录导出（以主标签建文件夹）</option>
              <option value="preserve_rel">保留原文件夹相对子目录结构</option>
            </select>
          </div>
        </div>

        {extracting && (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-xs text-[var(--cds-text-secondary)]">
              <span className="flex items-center gap-2 truncate">
                <Loader2 className="w-3.5 h-3.5 text-[#c6613f] animate-spin shrink-0" />
                <span className="truncate">
                  {progress
                    ? `正在处理 ${progress.file_name}`
                    : "正在准备提取…"}
                </span>
              </span>
              {progress && (
                <span className="tabular-nums shrink-0 pl-2">
                  {progress.current} / {progress.total} ({pct}%)
                </span>
              )}
            </div>
            <div className="w-full h-1.5 rounded-full bg-[var(--cds-alpha-1)] overflow-hidden">
              {progress ? (
                <div
                  className="h-full rounded-full bg-[#c6613f] transition-all duration-150"
                  style={{ width: `${pct}%` }}
                />
              ) : (
                <div className="w-1/3 h-full rounded-full bg-[#c6613f] cds-progress-bar" />
              )}
            </div>
          </div>
        )}

        {extractResult && (
          <div className="p-3 rounded-xl bg-[var(--cds-alpha-1)] border border-[var(--cds-alpha-2)] text-xs space-y-1">
            <p
              className={`font-medium ${
                extractResult.cancelled ? "text-amber-500" : "text-emerald-500"
              }`}
            >
              {extractResult.cancelled ? "已取消提取（已完成部分）" : "提取完成"}：
              图片 {extractResult.extracted_images} 个 · RAW{" "}
              {extractResult.extracted_raws} 个 · 视频{" "}
              {extractResult.extracted_videos} 个
            </p>
            {extractResult.errors.length > 0 && (
              <p className="text-rose-500">
                失败 {extractResult.errors.length} 项：{extractResult.errors[0]}
              </p>
            )}
          </div>
        )}

        <div className="flex justify-end gap-2 pt-1">
          {extracting ? (
            <button
              type="button"
              onClick={onCancelExtract}
              className="cds-press h-8 px-4 rounded-lg bg-rose-600 hover:bg-rose-500 text-xs font-medium text-white cursor-pointer"
            >
              取消提取
            </button>
          ) : (
            <>
              <button
                type="button"
                onClick={onClose}
                className="cds-press h-8 px-4 rounded-lg bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-xs text-[var(--cds-text-secondary)] cursor-pointer"
              >
                关闭
              </button>
              <button
                type="button"
                disabled={!extractDir || activeCount === 0}
                onClick={onExtract}
                className="cds-press h-8 px-4 rounded-lg bg-[#c6613f] hover:bg-[#d97757] disabled:opacity-45 text-xs font-medium text-white cursor-pointer"
              >
                开始提取
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
