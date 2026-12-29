import {
  BookOpen,
  Bot,
  HardDrive,
  Moon,
  Settings,
  Sparkles,
  Sun,
  Trash2,
} from "lucide-react";
import { version as appVersion } from "../../package.json";
import type { CacheStats, ThemeMode } from "../types";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import { SegmentedControl } from "./SegmentedControl";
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
  onOpenAiConfig: () => void;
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
  onOpenAiConfig,
  onClose,
}: SettingsModalProps) {
  return (
    <CdsDialog
      size="sm"
      titleId="settings-modal-title"
      title="软件设置"
      headerRight={<span className="text-xs font-mono text-[var(--cds-text-muted)]">v{appVersion}</span>}
      subtitle="偏好配置、外观主题与内置教学"
      icon={<Settings className="w-4 h-4" />}
      closeLabel="关闭设置"
      onClose={onClose}
      bodyClassName="space-y-5"
    >
      {/* Tutorial & Royalty-Free Samples Section */}
      <div
        data-cds="Card"
        style={{ borderWidth: "var(--cds-ring-hairline)" }}
        className="rounded-xl p-4 bg-surface-1 ground-fill-card cds-painted border border-[var(--cds-border)] space-y-3"
      >
        <div className="flex items-center gap-2 text-[14.5px] font-semibold text-[var(--cds-text-primary)]">
          <BookOpen className="w-4.5 h-4.5 text-[var(--cds-text-accent)]" />
          <span>新手教程与例图练习</span>
        </div>
        <p className="text-[13px] text-[var(--cds-text-secondary)] leading-relaxed">
          支持手把手交互式教学，引导使用多选、大图放大、并排对比、标签及导出功能。内置例图由本地算法实时合成，完全无第三方版权风险。
        </p>
        <div className="flex gap-2.5 pt-0.5">
          <CdsButton
            variant="primary"
            size="md"
            className="flex-1"
            onClick={() => {
              onClose();
              onStartTutorial();
            }}
            icon={<BookOpen className="w-4 h-4" />}
          >
            开始新手教程
          </CdsButton>
          <CdsButton
            variant="secondary"
            size="md"
            onClick={() => {
              onClose();
              onLoadSamples();
            }}
            icon={<Sparkles className="w-4 h-4 text-[var(--cds-text-accent)]" />}
          >
            载入例图库
          </CdsButton>
        </div>
      </div>

      {/* Workflow Preferences */}
      <div className="space-y-2.5">
        <div className="text-[12.5px] font-semibold text-[var(--cds-text-muted)] tracking-wide">
          审片工作流偏好
        </div>
        <div
          className="space-y-3 rounded-xl bg-[var(--cds-surface-1)] p-4"
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
        >
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="text-[14px] font-medium text-[var(--cds-text-primary)]">
                标记后自动跳下一张
              </div>
              <div className="text-[12.5px] text-[var(--cds-text-muted)] mt-0.5">
                大图精审模式下按 P / X 自动切换下一项
              </div>
            </div>
            <ToggleSwitch checked={autoAdvance} onChange={setAutoAdvance} />
          </div>

          <div className="flex items-center justify-between gap-3 pt-3 border-t border-[var(--cds-alpha-1)]">
            <div>
              <div className="text-[14px] font-medium text-[var(--cds-text-primary)]">
                同步读写 Adobe .xmp 伴随文件
              </div>
              <div className="text-[12.5px] text-[var(--cds-text-muted)] mt-0.5">
                与 Lightroom / Capture One 互通评级与标签
              </div>
            </div>
            <ToggleSwitch
              checked={xmpSyncEnabled}
              onChange={setXmpSyncEnabled}
            />
          </div>

          <div className="flex items-center justify-between gap-3 pt-3 border-t border-[var(--cds-alpha-1)]">
            <div>
              <div className="text-[14px] font-medium text-[var(--cds-text-primary)]">
                包含子目录扫描
              </div>
              <div className="text-[12.5px] text-[var(--cds-text-muted)] mt-0.5">
                打开文件夹时递归扫描所有深层子目录
              </div>
            </div>
            <ToggleSwitch checked={recursive} onChange={onToggleRecursive} />
          </div>

          <div className="flex items-center justify-between gap-3 pt-3 border-t border-[var(--cds-alpha-1)]">
            <div>
              <div className="text-[14px] font-medium text-[var(--cds-text-primary)]">
                AI 视觉大模型接口
              </div>
              <div className="text-[12.5px] text-[var(--cds-text-muted)] mt-0.5">
                硅基流动 / 百炼 / 豆包 / Gemini / 本地 Ollama
              </div>
            </div>
            <CdsButton
              variant="secondary"
              size="sm"
              onClick={() => {
                onClose();
                onOpenAiConfig();
              }}
              icon={<Bot className="w-4 h-4 text-[var(--cds-text-brand)]" />}
            >
              配置接口
            </CdsButton>
          </div>

          <div className="flex items-center justify-between gap-3 pt-3 border-t border-[var(--cds-alpha-1)]">
            <div className="text-[14px] font-medium text-[var(--cds-text-primary)]">
              界面外观
            </div>
            <SegmentedControl<ThemeMode>
              ariaLabel="界面外观切换"
              size="sm"
              value={theme}
              onChange={setTheme}
              className="w-[172px]"
              tabs={[
                { id: "dark", label: "暗黑", icon: <Moon className="w-3.5 h-3.5" /> },
                { id: "light", label: "暖纸白", icon: <Sun className="w-3.5 h-3.5" /> },
              ]}
            />
          </div>
        </div>
      </div>

      {/* Cache Footer */}
      {cacheStats && (
        <div
          className="flex items-center justify-between px-4 py-3 rounded-xl bg-[var(--cds-surface-1)]"
          style={{ boxShadow: "var(--cds-panel-shadow)" }}
        >
          <div className="flex items-center gap-2 text-[13.5px] text-[var(--cds-text-secondary)]">
            <HardDrive className="w-4 h-4 text-[var(--cds-text-muted)]" />
            <span className="tabular-nums">
              本地缩略图缓存：<span className="font-mono">{formatMb(cacheStats.total_bytes)}</span>（
              {cacheStats.file_count} 项）
            </span>
          </div>
          <CdsButton
            variant="secondary"
            size="sm"
            disabled={cacheStats.file_count === 0}
            onClick={onClearCache}
            icon={<Trash2 className="w-3.5 h-3.5" />}
          >
            清理
          </CdsButton>
        </div>
      )}
    </CdsDialog>
  );
}
