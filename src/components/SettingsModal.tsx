import {
  BookOpen,
  HardDrive,
  Moon,
  Sparkles,
  Sun,
  Trash2,
  X,
} from "lucide-react";
import type { CacheStats, ThemeMode } from "../types";
import { ToggleSwitch } from "./ToggleSwitch";

interface SettingsModalProps {
  theme: ThemeMode;
  setTheme: (t: ThemeMode) => void;
  autoAdvance: boolean;
  setAutoAdvance: (v: boolean) => void;
  xmpSyncEnabled: boolean;
  setXmpSyncEnabled: (v: boolean) => void;
  recursive: boolean;
  onToggleRecursive: (v: boolean) => void;
  cacheStats: CacheStats | null;
  onClearCache: () => void;
  onStartTutorial: () => void;
  onLoadSamples: () => void;
  onClose: () => void;
}

function formatMb(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function SettingsModal({
  theme,
  setTheme,
  autoAdvance,
  setAutoAdvance,
  xmpSyncEnabled,
  setXmpSyncEnabled,
  recursive,
  onToggleRecursive,
  cacheStats,
  onClearCache,
  onStartTutorial,
  onLoadSamples,
  onClose,
}: SettingsModalProps) {
  return (
    <div
      className="fixed inset-0 z-50 bg-black/50 backdrop-blur-sm flex items-center justify-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="settings-modal-title"
      onClick={onClose}
    >
      <div
        className="liquid-glass w-full max-w-md rounded-2xl p-5 space-y-5 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-[var(--cds-alpha-2)] pb-3">
          <h2
            id="settings-modal-title"
            className="text-base font-semibold text-[var(--cds-text-primary)]"
          >
            软件设置
          </h2>
          <button
            type="button"
            aria-label="关闭设置"
            onClick={onClose}
            className="cds-press w-7 h-7 rounded-full flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Tutorial & Royalty-Free Samples Section */}
        <div className="rounded-xl p-3.5 bg-[#c6613f]/10 border border-[#c6613f]/25 space-y-2.5">
          <div className="flex items-center gap-2 text-xs font-semibold text-[var(--cds-text-primary)]">
            <BookOpen className="w-4 h-4 text-[#c6613f]" />
            <span>新手教程与例图练习</span>
          </div>
          <p className="text-[11px] text-[var(--cds-text-secondary)] leading-relaxed">
            支持手把手交互式教学，引导使用多选、大图放大、并排对比、标签及导出功能。内置例图由本地算法实时合成，完全无第三方版权风险。
          </p>
          <div className="flex gap-2 pt-0.5">
            <button
              type="button"
              onClick={() => {
                onClose();
                onStartTutorial();
              }}
              className="cds-press flex-1 h-8 px-3 rounded-lg bg-[#c6613f] hover:bg-[#d97757] text-xs font-medium text-white flex items-center justify-center gap-1.5 cursor-pointer"
            >
              <BookOpen className="w-3.5 h-3.5" />
              开始新手教程
            </button>
            <button
              type="button"
              onClick={() => {
                onClose();
                onLoadSamples();
              }}
              className="cds-press h-8 px-3 rounded-lg bg-[var(--cds-surface-2)] hover:bg-[var(--cds-alpha-1)] border border-[var(--cds-alpha-2)] text-xs text-[var(--cds-text-primary)] flex items-center justify-center gap-1.5 cursor-pointer"
            >
              <Sparkles className="w-3.5 h-3.5 text-[#c6613f]" />
              载入例图库
            </button>
          </div>
        </div>

        {/* Workflow Preferences */}
        <div className="space-y-3">
          <div className="text-[11px] font-medium text-[var(--cds-text-muted)] tracking-wide">
            审片工作流偏好
          </div>
          <div className="space-y-2.5 rounded-xl bg-[var(--cds-alpha-1)] p-3">
            <div className="flex items-center justify-between gap-3">
              <div>
                <div className="text-xs font-medium text-[var(--cds-text-primary)]">
                  标记后自动跳下一张
                </div>
                <div className="text-[10px] text-[var(--cds-text-muted)]">
                  大图精审模式下按 P / X 自动切换下一项
                </div>
              </div>
              <ToggleSwitch checked={autoAdvance} onChange={setAutoAdvance} />
            </div>

            <div className="flex items-center justify-between gap-3 pt-2 border-t border-[var(--cds-alpha-1)]">
              <div>
                <div className="text-xs font-medium text-[var(--cds-text-primary)]">
                  同步读写 Adobe .xmp 伴随文件
                </div>
                <div className="text-[10px] text-[var(--cds-text-muted)]">
                  与 Lightroom / Capture One 互通评级与标签
                </div>
              </div>
              <ToggleSwitch
                checked={xmpSyncEnabled}
                onChange={setXmpSyncEnabled}
              />
            </div>

            <div className="flex items-center justify-between gap-3 pt-2 border-t border-[var(--cds-alpha-1)]">
              <div>
                <div className="text-xs font-medium text-[var(--cds-text-primary)]">
                  包含子目录扫描
                </div>
                <div className="text-[10px] text-[var(--cds-text-muted)]">
                  打开文件夹时递归扫描所有深层子目录
                </div>
              </div>
              <ToggleSwitch checked={recursive} onChange={onToggleRecursive} />
            </div>

            <div className="flex items-center justify-between gap-3 pt-2 border-t border-[var(--cds-alpha-1)]">
              <div className="text-xs font-medium text-[var(--cds-text-primary)]">
                界面外观
              </div>
              <div className="flex items-center gap-1 p-0.5 rounded-lg bg-[var(--cds-surface-2)] border border-[var(--cds-alpha-2)]">
                <button
                  type="button"
                  onClick={() => setTheme("dark")}
                  className={`h-6 px-2.5 rounded-md text-[11px] flex items-center gap-1 cursor-pointer ${
                    theme === "dark"
                      ? "bg-[#c6613f] text-white font-medium"
                      : "text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
                  }`}
                >
                  <Moon className="w-3 h-3" />
                  暗黑
                </button>
                <button
                  type="button"
                  onClick={() => setTheme("light")}
                  className={`h-6 px-2.5 rounded-md text-[11px] flex items-center gap-1 cursor-pointer ${
                    theme === "light"
                      ? "bg-[#c6613f] text-white font-medium"
                      : "text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
                  }`}
                >
                  <Sun className="w-3 h-3" />
                  暖纸白
                </button>
              </div>
            </div>
          </div>
        </div>

        {/* Cache Footer */}
        {cacheStats && (
          <div className="flex items-center justify-between px-3 py-2.5 rounded-xl bg-[var(--cds-alpha-1)]">
            <div className="flex items-center gap-2 text-xs text-[var(--cds-text-secondary)]">
              <HardDrive className="w-3.5 h-3.5 text-[var(--cds-text-muted)]" />
              <span>
                本地缩略图缓存：{formatMb(cacheStats.total_bytes)}（
                {cacheStats.file_count} 项）
              </span>
            </div>
            <button
              type="button"
              disabled={cacheStats.file_count === 0}
              onClick={onClearCache}
              className="cds-press h-7 px-2.5 rounded-lg bg-[var(--cds-surface-2)] hover:bg-[var(--cds-alpha-2)] disabled:opacity-40 text-[11px] text-[var(--cds-text-primary)] flex items-center gap-1 cursor-pointer"
            >
              <Trash2 className="w-3 h-3" />
              清理
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
