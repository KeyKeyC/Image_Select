import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  CheckCircle2,
  FolderOpen,
  HardDrive,
  HardDriveDownload,
  RefreshCw,
  ShieldCheck,
  UploadCloud,
} from "lucide-react";
import type {
  CardDriveInfo,
  IngestPrefs,
  IngestProgress,
  IngestResult,
  IngestScanSummary,
} from "../types";
import { canOpenAfterIngest } from "../utils/reviewSaves";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";

export type IngestLayout =
  | "date_project"
  | "year_date"
  | "by_exif_date"
  | "by_type"
  | "preserve_rel";

interface IngestModalProps {
  prefs: IngestPrefs;
  onUpdatePrefs: (next: IngestPrefs) => void;
  onOpenFolderAfterIngest: (dir: string, projectName?: string) => void;
  onShowToast: (msg: string) => void;
  onClose: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function normPath(p: string): string {
  return p.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
}

function getTodayYmd(): string {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export function IngestModal({
  prefs,
  onUpdatePrefs,
  onOpenFolderAfterIngest,
  onShowToast,
  onClose,
}: IngestModalProps) {
  const [drives, setDrives] = useState<CardDriveInfo[]>([]);
  const [loadingDrives, setLoadingDrives] = useState(false);
  const [sourceDir, setSourceDir] = useState("");
  const [scanSummary, setScanSummary] = useState<IngestScanSummary | null>(null);
  const [scanningSource, setScanningSource] = useState(false);
  const [scanError, setScanError] = useState("");
  const [scanAttempt, setScanAttempt] = useState(0);

  const [projectName, setProjectName] = useState("");
  const [targetDir, setTargetDir] = useState(prefs.target_dir || "");
  const [backupDir, setBackupDir] = useState(prefs.backup_dir || "");
  const [enableBackup, setEnableBackup] = useState(prefs.enable_backup);
  const [layout, setLayout] = useState<IngestLayout>(
    (prefs.layout as IngestLayout) || "date_project"
  );
  const [incrementalSkip, setIncrementalSkip] = useState(
    prefs.incremental_skip
  );
  const [verifyAfterCopy, setVerifyAfterCopy] = useState(
    prefs.verify_after_copy
  );
  const [openAfterIngest, setOpenAfterIngest] = useState(
    prefs.open_after_ingest
  );
  const [renameTemplate, setRenameTemplate] = useState(
    prefs.rename_template || "keep_original"
  );
  const [creator, setCreator] = useState(prefs.creator || "");
  const [rights, setRights] = useState(prefs.rights || "");
  const [headline, setHeadline] = useState(prefs.headline || "");

  const [ingesting, setIngesting] = useState(false);
  const [progress, setProgress] = useState<IngestProgress | null>(null);
  const [result, setResult] = useState<IngestResult | null>(null);
  const [ejecting, setEjecting] = useState(false);

  const savePrefsSnapshot = (overrides?: Partial<IngestPrefs>) => {
    onUpdatePrefs({
      target_dir: targetDir,
      backup_dir: backupDir,
      enable_backup: enableBackup,
      layout,
      incremental_skip: incrementalSkip,
      verify_after_copy: verifyAfterCopy,
      open_after_ingest: openAfterIngest,
      rename_template: renameTemplate,
      creator,
      rights,
      headline,
      ...overrides,
    });
  };

  const refreshDrives = async (sourceDirOverride?: string) => {
    setLoadingDrives(true);
    const currentSource =
      typeof sourceDirOverride === "string" ? sourceDirOverride : sourceDir;
    try {
      const list = await invoke<CardDriveInfo[]>("list_card_drives");
      setDrives(list);
      if (list.length > 0 && !currentSource) {
        const preferred = list.find((d) => d.has_dcim) || list[0];
        setSourceDir(preferred.path);
      }
    } catch (err) {
      onShowToast(String(err));
    } finally {
      setLoadingDrives(false);
    }
  };

  useEffect(() => {
    refreshDrives();
  }, []);

  useEffect(() => {
    setScanError("");
    if (!sourceDir) {
      setScanSummary(null);
      setScanningSource(false);
      return;
    }
    let cancelled = false;
    setScanSummary(null);
    setScanningSource(true);
    invoke<IngestScanSummary>("scan_ingest_source", { sourceDir })
      .then((s) => {
        if (!cancelled) setScanSummary(s);
      })
      .catch((err) => {
        if (!cancelled) setScanError(String(err));
      })
      .finally(() => {
        if (!cancelled) setScanningSource(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sourceDir, scanAttempt]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    listen<IngestProgress>("ingest-progress", (e) => {
      if (!disposed) {
        setProgress(e.payload);
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const pickDir = async (title: string, onPick: (dir: string) => void) => {
    const picked = await invoke<string | null>("pick_folder", { title });
    if (picked) onPick(picked);
  };

  const ingestTaskRef = useRef<{ taskId: string; cancelled: boolean } | null>(null);
  const ingestTaskSeqRef = useRef<number>(0);

  const handleStartIngest = async () => {
    if (!sourceDir || !targetDir || scanningSource || !scanSummary?.total_files) return;
    savePrefsSnapshot();
    const taskId = `ingest-${++ingestTaskSeqRef.current}-${Date.now()}`;
    const task = { taskId, cancelled: false };
    ingestTaskRef.current = task;
    setIngesting(true);
    setProgress(null);
    setResult(null);

    try {
      const res = await invoke<IngestResult>("start_card_ingest", {
        req: {
          source_dir: sourceDir,
          target_dir: targetDir,
          project_name: projectName.trim(),
          layout,
          incremental_skip: incrementalSkip,
          verify_after_copy: verifyAfterCopy,
          backup_dir: backupDir,
          enable_backup: enableBackup,
          today_ymd: getTodayYmd(),
          tz_offset_minutes: -new Date().getTimezoneOffset(),
          rename_template: renameTemplate,
          creator: creator.trim(),
          rights: rights.trim(),
          headline: headline.trim(),
        },
        taskId,
      });
      setResult(res);
      if (openAfterIngest && canOpenAfterIngest(res)) {
        onOpenFolderAfterIngest(res.primary_dest_dir, projectName.trim());
        onClose();
      }
    } catch (err) {
      setResult({
        copied_files: 0,
        skipped_files: 0,
        verified_files: 0,
        backup_copied_files: 0,
        copied_bytes: 0,
        primary_dest_dir: "",
        dest_dirs: [],
        cancelled: false,
        errors: [String(err)],
      });
    } finally {
      if (ingestTaskRef.current?.taskId === taskId) {
        ingestTaskRef.current = null;
      }
      setIngesting(false);
    }
  };

  const handleCancel = () => {
    const cur = ingestTaskRef.current;
    if (!cur) return;
    cur.cancelled = true;
    invoke("cancel_card_ingest", { taskId: cur.taskId }).catch(() => {});
  };

  const handleEject = async () => {
    if (!sourceDir) return;
    setEjecting(true);
    try {
      await invoke("eject_card_drive", { path: sourceDir });
      onShowToast("存储卡已安全弹出，可放心拔出");
      setSourceDir("");
      await refreshDrives("");
    } catch (err) {
      onShowToast(String(err));
    } finally {
      setEjecting(false);
    }
  };

  const pct =
    progress && progress.total_bytes > 0
      ? Math.min(100, Math.round((progress.copied_bytes / progress.total_bytes) * 100))
      : progress && progress.total > 0
      ? Math.round((progress.current / progress.total) * 100)
      : 0;

  const isSelectedDriveRoot =
    Boolean(sourceDir) && drives.some((d) => normPath(d.path) === normPath(sourceDir));

  return (
    <CdsDialog
      size="md"
      titleId="ingest-modal-title"
      title="一键拷卡导入"
      subtitle="自动识别存储卡、增量续传、回读校验与同步 XMP 署名"
      icon={<HardDriveDownload className="w-4 h-4" />}
      preventClose={ingesting}
      closeLabel="关闭拷卡弹窗"
      onClose={onClose}
      bodyClassName="space-y-4"
      footer={
        <>
          <div className="flex items-center gap-1.5 text-[12.5px] text-[var(--cds-text-muted)]">
            <ShieldCheck className="w-4 h-4 text-[var(--cds-status-keep)] shrink-0" />
            <span>临时文件原子写入，绝不修改卡内原图</span>
          </div>
          <div className="flex items-center gap-2">
            {ingesting ? (
              <CdsButton variant="danger" size="md" onClick={handleCancel}>
                停止拷卡
              </CdsButton>
            ) : (
              <>
                <CdsButton variant="secondary" size="md" onClick={onClose}>
                  关闭
                </CdsButton>
                <CdsButton
                  variant="primary"
                  size="md"
                  disabled={
                    !sourceDir ||
                    !targetDir ||
                    scanningSource ||
                    !scanSummary?.total_files ||
                    (enableBackup && !backupDir)
                  }
                  onClick={handleStartIngest}
                  icon={<UploadCloud className="w-3.5 h-3.5" />}
                >
                  开始一键拷卡
                </CdsButton>
              </>
            )}
          </div>
        </>
      }
    >
      {/* 1. Source Card / Directory */}
      <div className="space-y-2.5 text-[13.5px]">
        <div className="flex items-center justify-between">
          <span className="text-[13px] font-medium text-[var(--cds-text-secondary)]">
            1. 选择存储卡 / 源目录
          </span>
          <div className="flex items-center gap-2">
            <CdsButton
              variant="secondary"
              size="xs"
              disabled={ingesting || loadingDrives}
              onClick={() => refreshDrives()}
              icon={
                <RefreshCw className={`w-3.5 h-3.5 ${loadingDrives ? "animate-spin" : ""}`} />
              }
            >
              刷新卡槽
            </CdsButton>
            <CdsButton
              variant="secondary"
              size="xs"
              disabled={ingesting}
              onClick={() =>
                pickDir("选择存储卡或待拷入源目录", (d) => setSourceDir(d))
              }
              icon={<FolderOpen className="w-3.5 h-3.5" />}
            >
              手动选源目录
            </CdsButton>
          </div>
        </div>

        {drives.length > 0 ? (
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
            {drives.map((d) => {
              const selected =
                Boolean(sourceDir) && normPath(sourceDir) === normPath(d.path);
              const usedPct =
                d.total_bytes > 0
                  ? Math.round(((d.total_bytes - d.free_bytes) / d.total_bytes) * 100)
                  : 0;
              return (
                <button
                  key={d.path}
                  type="button"
                  disabled={ingesting}
                  onClick={() => setSourceDir(d.path)}
                  style={{
                    boxShadow: selected
                      ? "0 0 0 1.5px var(--cds-fill-accent)"
                      : "var(--cds-panel-shadow)",
                  }}
                  className={`cds-btn-squish text-left p-3 rounded-xl transition-colors cursor-pointer ${
                    selected
                      ? "bg-[var(--cds-accent-subtle)]"
                      : "bg-[var(--cds-surface-3)] hover:bg-[var(--cds-alpha-1)]"
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5 min-w-0">
                      <HardDrive className="w-4 h-4 text-[var(--cds-text-accent)] shrink-0" />
                      <span className="text-[13.5px] font-medium text-[var(--cds-text-primary)] truncate">
                        {d.label}
                      </span>
                    </div>
                    {d.has_dcim && (
                      <span className="shrink-0 px-2 py-0.5 rounded bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)] text-[12px] font-medium">
                        相机卡
                      </span>
                    )}
                  </div>
                  {d.total_bytes > 0 && (
                    <div className="mt-2 space-y-1">
                      <div className="h-1 w-full rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                        <div
                          className="h-full bg-[var(--cds-fill-accent)]"
                          style={{ width: `${usedPct}%` }}
                        />
                      </div>
                      <div className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums flex justify-between">
                        <span>已用 {formatBytes(d.total_bytes - d.free_bytes)}</span>
                        <span>可用 {formatBytes(d.free_bytes)}</span>
                      </div>
                    </div>
                  )}
                </button>
              );
            })}
          </div>
        ) : (
          <div
            className="px-3.5 py-3 rounded-xl bg-[var(--cds-surface-1)] text-[13px] text-[var(--cds-text-muted)]"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            {loadingDrives
              ? "正在扫描可移动存储卡…"
              : "暂未检测到外接存储卡，请插卡后点「刷新卡槽」或点击右上角「手动选源目录」"}
          </div>
        )}

        {sourceDir && (
          <div
            className="px-3.5 py-2.5 rounded-xl bg-[var(--cds-surface-1)] flex items-center justify-between gap-2 text-[13px]"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            <span className="truncate text-[var(--cds-text-secondary)]">
              源：{sourceDir}
            </span>
            <span className="shrink-0 font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)]">
              {scanningSource
                ? "统计中…"
                : scanSummary
                ? `${scanSummary.images} JPG · ${scanSummary.raws} RAW · ${scanSummary.videos} 视频 (${formatBytes(scanSummary.total_bytes)})`
                : "无法读取"}
            </span>
          </div>
        )}
        {sourceDir && scanError && (
          <div role="alert" className="flex items-center justify-between gap-3 text-[13px]">
            <span className="break-all text-[var(--cds-text-secondary)]">{scanError}</span>
            <CdsButton variant="secondary" size="sm" onClick={() => setScanAttempt(n => n + 1)}>
              重新扫描
            </CdsButton>
          </div>
        )}
      </div>

      {/* 2. Target Root & Naming */}
      <div className="space-y-3 border-t border-[var(--cds-alpha-2)] pt-3.5">
        <div>
          <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
            2. 导入目标根目录
          </label>
          <div className="flex gap-2">
            <input
              type="text"
              readOnly
              value={targetDir}
              placeholder="请选择本地硬盘或移动硬盘保存目录…"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="flex-1 h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
            />
            <CdsButton
              variant="secondary"
              size="md"
              disabled={ingesting}
              onClick={() =>
                pickDir("选择拷卡保存的目标文件夹", (d) => {
                  setTargetDir(d);
                  savePrefsSnapshot({ target_dir: d });
                })
              }
            >
              选择目录
            </CdsButton>
          </div>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
          <div>
            <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
              本次拍摄名称 / 项目备注（可选）
            </label>
            <input
              type="text"
              disabled={ingesting}
              value={projectName}
              onChange={(e) => setProjectName(e.target.value)}
              placeholder="例如：外拍人像 / 婚礼跟拍"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
            />
          </div>

          <div>
            <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
              自动分目录规则
            </label>
            <select
              disabled={ingesting}
              value={layout}
              onChange={(e) => {
                const val = e.target.value as IngestLayout;
                setLayout(val);
                savePrefsSnapshot({ layout: val });
              }}
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
            >
              <option value="date_project">日期_项目名 ({getTodayYmd()}_名称)</option>
              <option value="year_date">年 / 日期_项目名 (YYYY/YYYY-MM-DD)</option>
              <option value="by_exif_date">按各照片拍摄日期自动归档</option>
              <option value="by_type">按素材类型分离 (JPG / RAW / Video)</option>
              <option value="preserve_rel">保留存储卡原目录结构</option>
            </select>
          </div>
        </div>

        {/* Rename & IPTC Metadata Stamping */}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5 pt-1">
          <div>
            <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
              拷卡同步重命名（保持 JPG+RAW+XMP 同名）
            </label>
            <select
              disabled={ingesting}
              value={renameTemplate}
              onChange={(e) => {
                const val = e.target.value;
                setRenameTemplate(val);
                savePrefsSnapshot({ rename_template: val });
              }}
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
            >
              <option value="keep_original">保留相机原文件名 (DSC0001)</option>
              <option value="date_project_seq">
                日期_项目_序号 ({getTodayYmd().replace(/-/g, "")}_{projectName.trim() || "Shoot"}_0001)
              </option>
              <option value="date_orig">
                日期_原文件名 ({getTodayYmd().replace(/-/g, "")}_DSC0001)
              </option>
            </select>
          </div>

          <div>
            <label className="block text-[13px] font-medium text-[var(--cds-text-secondary)] mb-1.5">
              自动写入 .xmp 署名（摄影师 / 版权 / 主题）
            </label>
            <div className="grid grid-cols-3 gap-2">
              <input
                type="text"
                disabled={ingesting}
                value={creator}
                onChange={(e) => {
                  setCreator(e.target.value);
                  savePrefsSnapshot({ creator: e.target.value });
                }}
                placeholder="摄影师"
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="h-9 bg-[var(--cds-surface-3)] rounded-lg px-2.5 text-[12.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
              />
              <input
                type="text"
                disabled={ingesting}
                value={rights}
                onChange={(e) => {
                  setRights(e.target.value);
                  savePrefsSnapshot({ rights: e.target.value });
                }}
                placeholder="版权声明"
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="h-9 bg-[var(--cds-surface-3)] rounded-lg px-2.5 text-[12.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
              />
              <input
                type="text"
                disabled={ingesting}
                value={headline}
                onChange={(e) => {
                  setHeadline(e.target.value);
                  savePrefsSnapshot({ headline: e.target.value });
                }}
                placeholder="主题/图集"
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="h-9 bg-[var(--cds-surface-3)] rounded-lg px-2.5 text-[12.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
              />
            </div>
          </div>
        </div>
      </div>

      {/* 3. Options & Dual Backup */}
      <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5 text-[13.5px]">
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
          <label className="flex items-center gap-2 text-[var(--cds-text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              disabled={ingesting}
              checked={incrementalSkip}
              onChange={(e) => {
                setIncrementalSkip(e.target.checked);
                savePrefsSnapshot({ incremental_skip: e.target.checked });
              }}
              className="accent-[var(--cds-fill-accent)]"
            />
            增量续传（逐字节比对，跳过内容相同的文件）
          </label>

          <label className="flex items-center gap-2 text-[var(--cds-text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              disabled={ingesting}
              checked={verifyAfterCopy}
              onChange={(e) => {
                setVerifyAfterCopy(e.target.checked);
                savePrefsSnapshot({ verify_after_copy: e.target.checked });
              }}
              className="accent-[var(--cds-fill-accent)]"
            />
            拷贝后回读校验防损坏
          </label>

          <label className="flex items-center gap-2 text-[var(--cds-text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              disabled={ingesting}
              checked={openAfterIngest}
              onChange={(e) => {
                setOpenAfterIngest(e.target.checked);
                savePrefsSnapshot({ open_after_ingest: e.target.checked });
              }}
              className="accent-[var(--cds-fill-accent)]"
            />
            拷完后自动打开目录开始审片
          </label>

          <label className="flex items-center gap-2 text-[var(--cds-text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              disabled={ingesting}
              checked={enableBackup}
              onChange={(e) => {
                setEnableBackup(e.target.checked);
                savePrefsSnapshot({ enable_backup: e.target.checked });
              }}
              className="accent-[var(--cds-fill-accent)]"
            />
            同时双盘热备第二份
          </label>
        </div>

        {enableBackup && (
          <div className="flex gap-2 pt-1">
            <input
              type="text"
              readOnly
              value={backupDir}
              placeholder="请选择第二备份盘 / NAS 目录…"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="flex-1 h-9 bg-[var(--cds-surface-3)] rounded-lg px-3 text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
            />
            <CdsButton
              variant="secondary"
              size="md"
              disabled={ingesting}
              onClick={() =>
                pickDir("选择双盘热备目标目录", (d) => {
                  setBackupDir(d);
                  savePrefsSnapshot({ backup_dir: d });
                })
              }
            >
              选择备份盘
            </CdsButton>
          </div>
        )}
      </div>

      {/* Progress */}
      {ingesting && (
        <div
          className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-2"
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
        >
          <div className="flex items-center justify-between text-[13px]">
            <span className="flex items-center gap-2 text-[var(--cds-text-primary)] truncate pr-2">
              <span className="cds-status-dot" data-kind="accent" />
              <span className="cds-shimmer-text font-medium truncate">
                {progress?.phase === "verifying" ? "正在校验" : "正在拷卡"}：
                {progress?.file_name || "准备文件队列…"}
              </span>
            </span>
            <span className="font-mono tabular-nums text-[var(--cds-text-muted)] shrink-0">
              {progress
                ? `${progress.current}/${progress.total} (${pct}%)`
                : "0%"}
            </span>
          </div>
          <div className="h-1.5 w-full rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
            <div
              className="cds-progress-sweep h-full bg-[var(--cds-fill-accent)] transition-all duration-150"
              style={{ width: `${pct}%` }}
            />
          </div>
          {progress && (
            <div className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums text-right">
              {formatBytes(progress.copied_bytes)} / {formatBytes(progress.total_bytes)}
            </div>
          )}
        </div>
      )}

      {/* Result */}
      {result && !ingesting && (
        <div
          className={`p-3.5 rounded-xl text-[13px] space-y-2 ${
            result.errors.length > 0
              ? "bg-[var(--cds-status-warn-bg)]"
              : "bg-[var(--cds-status-keep-bg)]"
          }`}
        >
          <div className="flex items-center gap-1.5 font-medium text-[var(--cds-text-primary)]">
            {result.errors.length || result.cancelled
              ? <AlertTriangle className="w-4 h-4 text-[var(--cds-status-reject)] shrink-0" />
              : <CheckCircle2 className="w-4 h-4 text-[var(--cds-status-keep)] shrink-0" />}
            {result.cancelled ? "拷卡已中断" : result.errors.length ? "拷卡出现错误，请核对原卡和备份" : "拷卡完成"}：
            新拷入 {result.copied_files} 个（{formatBytes(result.copied_bytes)}）
            {result.skipped_files > 0 && ` · 跳过重复 ${result.skipped_files} 个`}
            {result.verified_files > 0 && ` · 校验通过 ${result.verified_files} 个`}
            {result.backup_copied_files > 0 &&
              ` · 热备 ${result.backup_copied_files} 个`}
          </div>
          {result.primary_dest_dir && (
            <div className="font-mono text-[12px] text-[var(--cds-text-muted)] break-all">
              保存目录：{result.primary_dest_dir}
            </div>
          )}
          {result.errors.length > 0 && (
            <div className="text-[12.5px] text-[var(--cds-status-reject)] max-h-20 overflow-y-auto">
              错误 ({result.errors.length})：{result.errors.join("；")}
            </div>
          )}
          <div className="flex flex-wrap gap-2 pt-1">
            {result.primary_dest_dir && (
              <CdsButton
                variant="primary"
                size="sm"
                onClick={() => {
                  onOpenFolderAfterIngest(
                    result.primary_dest_dir,
                    projectName.trim()
                  );
                  onClose();
                }}
              >
                立即打开审片
              </CdsButton>
            )}
            {isSelectedDriveRoot && (
              <CdsButton
                variant="secondary"
                size="sm"
                disabled={ejecting}
                onClick={handleEject}
              >
                {ejecting ? "正在弹出…" : "安全弹出存储卡"}
              </CdsButton>
            )}
          </div>
        </div>
      )}
    </CdsDialog>
  );
}
