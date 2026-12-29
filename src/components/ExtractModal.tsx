import { FolderOpen, FolderOutput } from "lucide-react";
import type { ExtractProgress, ExtractResult, FolderLayout } from "../types";
import type { ExtractScope, planExtraction } from "../utils/appLogic";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";

interface ExtractModalProps {
  keepCount: number;
  plan: ReturnType<typeof planExtraction>;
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
  resultTargetDir: string | null;
  onChooseDir: () => void;
  onExtract: () => void;
  onCancelExtract: () => void;
  onOpenExtractDir: () => void;
  onClose: () => void;
}

export function ExtractModal({
  keepCount,
  plan,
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
  resultTargetDir,
  onChooseDir,
  onExtract,
  onCancelExtract,
  onOpenExtractDir,
  onClose,
}: ExtractModalProps) {
  const activeCount = plan.targets.length;
  const move = extractMode === "move";
  const failed = Boolean(extractResult?.errors.length);

  const pct =
    progress && progress.total > 0
      ? Math.round((progress.current / progress.total) * 100)
      : 0;

  return (
    <CdsDialog
      size="sm"
      titleId="extract-modal-title"
      title={`提取文件（将提取 ${activeCount} 项）`}
      subtitle="按规则安全归档已挑素材，自动携带 .xmp 伴随文件"
      icon={<FolderOutput className="w-4 h-4" />}
      preventClose={extracting}
      closeLabel="关闭提取弹窗"
      onClose={onClose}
      bodyClassName="space-y-4 text-[13.5px]"
      footer={
        extracting ? (
          <div className="ml-auto">
            <CdsButton variant="danger" size="md" onClick={onCancelExtract}>
              取消提取
            </CdsButton>
          </div>
        ) : (
          <>
            <div>
              {extractResult && resultTargetDir && (
                <CdsButton
                  variant="secondary"
                  size="md"
                  onClick={onOpenExtractDir}
                  icon={<FolderOpen className="w-4 h-4 text-[var(--cds-text-accent)]" />}
                >
                  打开导出目录
                </CdsButton>
              )}
            </div>
            <div className="flex items-center gap-2">
              <CdsButton variant="secondary" size="md" onClick={onClose}>
                关闭
              </CdsButton>
              <CdsButton
                variant={move ? "danger" : "primary"}
                size="md"
                disabled={!extractDir.trim() || activeCount === 0}
                onClick={onExtract}
              >
                {move ? "移动 " + activeCount + " 项" : "开始提取"}
              </CdsButton>
            </div>
          </>
        )
      }
    >
      <div>
        <label className="block text-[12.5px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
          提取范围
        </label>
        <select
          aria-label="提取范围"
          disabled={extracting}
          value={extractScope}
          onChange={(e) => setExtractScope(e.target.value as ExtractScope)}
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
          className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
        >
          <option value="keep_all">全部已保留素材 ({keepCount} 项)</option>
          <option value="selected" disabled={!plan.selected}>仅当前选中 ({plan.selected} 项)</option>
          <option value="filtered_keep">
            当前筛选结果中的保留项 ({plan.filteredKept} 项)
          </option>
          <option value="filtered_all">
            当前筛选的全部结果（如按标签提取，{filteredCount} 项）
          </option>
        </select>
        {extractScope === "selected" && !plan.selected && !extractResult && (
          <p role="alert" className="mt-1 text-[var(--cds-status-reject)]">选中范围已变更，请重新选择素材。</p>
        )}
        {plan.skipped > 0 && <p className="mt-1 text-[var(--cds-text-muted)]">
          按当前 JPG / RAW 选项跳过 {plan.skipped} 项，视频不受此选项影响。
        </p>}
        {plan.rejected > 0 && <p className="mt-1 text-[var(--cds-status-reject)]">
          包含 {plan.rejected} 项已去除素材，请确认提取范围。
        </p>}
      </div>

      <div>
        <label className="block text-[12.5px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
          目标文件夹
        </label>
        <div className="flex gap-2">
          <input
            type="text"
            aria-label="目标文件夹"
            disabled={extracting}
            value={extractDir}
            onChange={(e) => setExtractDir(e.target.value)}
            placeholder="请选择或输入导出目录…"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
            className="flex-1 h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
          />
          <CdsButton
            variant="secondary"
            size="md"
            disabled={extracting}
            onClick={onChooseDir}
          >
            浏览…
          </CdsButton>
        </div>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div>
          <label className="block text-[12.5px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
            操作方式
          </label>
          <select
            aria-label="操作方式"
            disabled={extracting}
            value={extractMode}
            onChange={(e) =>
              setExtractMode(e.target.value as "copy" | "move")
            }
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
            className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
          >
            <option value="copy">复制（安全推荐）</option>
            <option value="move">移动（从原目录移走）</option>
          </select>
        </div>

        <div>
          <label className="block text-[12.5px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
            JPG + RAW 选项
          </label>
          <select
            aria-label="JPG + RAW 选项"
            disabled={extracting}
            value={rawOption}
            onChange={(e) =>
              setRawOption(
                e.target.value as "both" | "jpg_only" | "raw_only"
              )
            }
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
            className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
          >
            <option value="both">成对全部提取</option>
            <option value="jpg_only">仅提取 JPG</option>
            <option value="raw_only">仅提取 RAW</option>
          </select>
        </div>
      </div>

      <div>
        <label className="block text-[12.5px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
          导出目录组织方式（自动同步伴随 XMP）
        </label>
        <select
          disabled={extracting}
          value={folderLayout}
          onChange={(e) => setFolderLayout(e.target.value as FolderLayout)}
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
          className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
        >
          <option value="flat">平铺放入目标文件夹</option>
          <option value="by_type">按文件类型分组（JPG / RAW / Video）</option>
          <option value="by_tag">按标签分目录导出（以主标签建文件夹）</option>
          <option value="preserve_rel">保留原文件夹相对子目录结构</option>
        </select>
      </div>

      {extracting && (
        <div
          className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-2"
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
        >
          <div className="flex items-center justify-between text-[13px] text-[var(--cds-text-secondary)]">
            <span className="flex items-center gap-2 truncate">
              <span className="cds-status-dot" data-kind="running" />
              <span className="truncate cds-shimmer-text font-medium">
                {progress
                  ? `正在处理 ${progress.file_name}`
                  : "正在准备提取…"}
              </span>
            </span>
            {progress && (
              <span className="font-mono tabular-nums shrink-0 pl-2">
                {progress.current} / {progress.total} ({pct}%)
              </span>
            )}
          </div>
          <div className="w-full h-1.5 rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
            {progress ? (
              <div
                className="cds-progress-sweep h-full rounded-full bg-[var(--cds-fill-accent)] transition-all duration-150"
                style={{ width: `${pct}%` }}
              />
            ) : (
              <div className="w-1/3 h-full rounded-full bg-[var(--cds-fill-accent)] cds-progress-bar" />
            )}
          </div>
        </div>
      )}

      {extractResult && (
        <div
          className={`p-3.5 rounded-xl text-[13px] space-y-1 ${
            failed ? "bg-[var(--cds-status-reject-bg)]" : extractResult.cancelled
              ? "bg-[var(--cds-status-warn-bg)]"
              : "bg-[var(--cds-status-keep-bg)]"
          }`}
        >
          <p
            className={`font-medium ${
              failed ? "text-[var(--cds-status-reject)]" : extractResult.cancelled
                ? "text-[var(--cds-status-warn)]"
                : "text-[var(--cds-status-keep)]"
            }`}
          >
            {extractResult.cancelled ? "已取消提取（已完成部分）" : failed ? "提取遇到错误" : "提取完成"}　
            图片 {extractResult.extracted_images} 个 · RAW{" "}
            {extractResult.extracted_raws} 个 · 视频{" "}
            {extractResult.extracted_videos} 个
          </p>
          {extractResult.errors.length > 0 && (
            <p className="text-[var(--cds-status-reject)]">
              失败 {extractResult.errors.length} 项：{extractResult.errors[0]}
            </p>
          )}
        </div>
      )}
    </CdsDialog>
  );
}
