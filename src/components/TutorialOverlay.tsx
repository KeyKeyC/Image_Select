import { useEffect, useState } from "react";
import { MOD_KEY } from "../utils/platform";
import {
  BookOpen,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Sparkles,
  X,
} from "lucide-react";
import { CdsButton } from "./CdsButton";

export interface TutorialLiveStatus {
  multiSelected: boolean;
  hasMarked: boolean;
  hasTagged: boolean;
  isZoomed: boolean;
}

interface TutorialStepDef {
  id: string;
  target?: string;
  placement?: "right" | "left" | "top" | "bottom" | "bottom-right" | "center";
  title: string;
  description: string;
  actionHint: string;
  checkDone?: (status: TutorialLiveStatus) => boolean;
}

export const TUTORIAL_STEPS: TutorialStepDef[] = [
  {
    id: "welcome",
    placement: "center",
    title: "欢迎来到 Image Select 极速审片台",
    description:
      "专为「照片 + 视频」混拍打造的本地选片工具：JPG + RAW 自动成对、多目录项目合并审片、XMP 互通与一键分类导出。我们为您准备了一套本地算法合成的免费无版权示例图库，2 分钟手把手带您上手核心操作。",
    actionHint: "点击下方载入内置例图开始体验，或点击右上角随时跳过。",
  },
  {
    id: "sidebar",
    target: '[data-tour="sidebar"]',
    placement: "right",
    title: "左侧边栏：项目组合与历史进度",
    description:
      "「历史文件夹」会自动保存每次审片的已审数与保留数，下次点一下即可继续。「项目」支持把多天、多机位文件夹合并到一起审片，还可以只修改软件内的备注名，绝不改动硬盘上的真实目录名称。",
    actionHint: "提示：悬停在左侧文件夹或项目上，点击铅笔即可添加自定义备注名。",
  },
  {
    id: "grid",
    target: '[data-tour="stage"]',
    placement: "bottom-right",
    title: `网格相册 & ${MOD_KEY} / Shift 批量多选`,
    description:
      `注意到第一张例图的「JPG+RAW」角标了吗？同名的 JPG 与 RAW 已自动合并为 1 个审片单元。在网格中支持拖动右上角「缩略图大小」滑块调整卡片尺寸，按住 ${MOD_KEY}+点击 或 Shift+点击 可一次框选多张图片批量操作。`,
    actionHint: `动手试试：按住 ${MOD_KEY} 或 Shift 点击任意 2 张示例图卡片。`,
    checkDone: (s) => s.multiSelected,
  },
  {
    id: "cull",
    target: '[data-tour="inspector"]',
    placement: "left",
    title: "极速三态标记：保留 / 去除 / 待审",
    description:
      `全键盘流选片无需频频点击鼠标：按 P 或 1 标记「保留」，按 X 或 2 标记「去除」，按 U 或 0 重置为「待审核」。选中多张时按下快捷键或点击批量按钮即可同时生效，并支持 ${MOD_KEY}+Z 撤销。`,
    actionHint: "动手试试：按键盘 P（保留）或 X（去除），或点击右侧状态按钮。",
    checkDone: (s) => s.hasMarked,
  },
  {
    id: "single-filmstrip",
    target: '[data-tour="filmstrip"]',
    placement: "top",
    title: "大图精审：光标局部放大 & 胶片条浏览",
    description:
      `已为您切入大图视图！按 ← / → 切换素材，主画面滚轮或按 Z 键可以光标为中心 100%~500% 放大查验对焦锐度，按 F 键可随时开启「合焦峰值 + 相机对焦点」。下方胶片条支持鼠标上下滚轮左右滚动浏览、${MOD_KEY} / Shift 多选，并通过上方浮条一键「保留 / 重置 / 去除」。`,
    actionHint: "动手试试：把鼠标移到画面中心，滚动滚轮或按 Z 键放大细节。",
    checkDone: (s) => s.isZoomed,
  },
  {
    id: "compare",
    target: '[data-tour="stage"]',
    placement: "bottom-right",
    title: "并排对比：一眼揪出轻微手抖",
    description:
      "已为您自动选好「02_建筑网格_清晰对焦」与「03_建筑网格_手抖对比」进入并排模式（快捷键 C）！当两张构图几乎相同时，滚动滚轮或拖拽可同步放大平移所有画面，迅速辨别哪张更锐利。",
    actionHint: "提示：对比窗口中可直接在任意画面角落点击 ✓ 保留或 × 去除。",
  },
  {
    id: "inspector-tag",
    target: '[data-tour="inspector"]',
    placement: "left",
    title: "标签、描述、EXIF 参数与直方图",
    description:
      "右侧检查器展示实时 RGB/亮度直方图与拍摄 EXIF（包含「05_纯RAW」内嵌预览图）。按 T 聚焦打标签框，输入后按回车会留在本页方便连续添加多个标签，并自动写入本地数据库（支持毫秒搜标签）与 Adobe .xmp 文件。",
    actionHint: "动手试试：按 T 或点击右侧快捷标签，为当前照片加上 1 个标签。",
    checkDone: (s) => s.hasTagged,
  },
  {
    id: "extract",
    target: '[data-tour="extract-btn"]',
    placement: "bottom",
    title: "安全提取导出 & 快捷键复制文件",
    description:
      `审片全过程不会删除原图。点击右上角「提取文件」可安全复制或移动保留项，支持成对 JPG+RAW、按主标签自动建文件夹、或按原目录结构导出。您也可以随时按 ${MOD_KEY}+C 直接把选中文件复制到剪贴板粘贴进微信或剪辑软件！`,
    actionHint: "提示：后续随时可在右上角「⚙ 设置 → 新手教程」重新打开本指南。",
  },
];

interface TutorialOverlayProps {
  step: number;
  setStep: (s: number) => void;
  sampleLoading: boolean;
  hasItems: boolean;
  liveStatus: TutorialLiveStatus;
  onLoadSamplesAndNext: () => void;
  onFinishKeep: () => void;
  onFinishClear: () => void;
  onSkip: () => void;
}

export function TutorialOverlay({
  step,
  setStep,
  sampleLoading,
  hasItems,
  liveStatus,
  onLoadSamplesAndNext,
  onFinishKeep,
  onFinishClear,
  onSkip,
}: TutorialOverlayProps) {
  const current = TUTORIAL_STEPS[step] ?? TUTORIAL_STEPS[0];
  const [rect, setRect] = useState<DOMRect | null>(null);

  useEffect(() => {
    if (!current.target) {
      setRect(null);
      return;
    }

    const measure = () => {
      const el = document.querySelector(current.target!);
      if (el) {
        const r = el.getBoundingClientRect();
        if (r.width > 0 && r.height > 0) {
          setRect(r);
          return;
        }
      }
      setRect(null);
    };

    measure();
    const raf = requestAnimationFrame(measure);
    const t = window.setTimeout(measure, 120);
    window.addEventListener("resize", measure);
    return () => {
      cancelAnimationFrame(raf);
      window.clearTimeout(t);
      window.removeEventListener("resize", measure);
    };
  }, [current.target, step]);

  // Esc skips tutorial cleanly
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onSkip();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onSkip]);

  // Welcome step (Step 0)
  if (step === 0) {
    return (
      <div
        className="fixed inset-0 z-50 bg-black/45 backdrop-blur-[2px] flex items-center justify-center p-4"
        role="dialog"
        aria-modal="true"
      >
        <div
          data-cds="Dialog"
          className="cds-dialog-surface cds-dialog-enter bg-surface-2 w-full max-w-lg rounded-2xl p-6 space-y-5"
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-3">
              <div className="w-10 h-10 rounded-xl bg-[var(--cds-accent-subtle)] flex items-center justify-center shrink-0">
                <BookOpen className="w-5 h-5 text-[var(--cds-text-accent)]" />
              </div>
              <div>
                <div className="text-[12px] font-medium text-[var(--cds-text-accent)]">
                  新手引导 · 可随时跳过
                </div>
                <h2 className="font-voice text-[21px] font-semibold text-[var(--cds-text-primary)]">
                  {current.title}
                </h2>
              </div>
            </div>
            <CdsButton
              variant="ghost"
              size="sm"
              onClick={onSkip}
              icon={<X className="w-4 h-4" />}
            >
              跳过教程
            </CdsButton>
          </div>

          <p className="text-[14px] text-[var(--cds-text-secondary)] leading-relaxed">
            {current.description}
          </p>

          <div
            className="rounded-xl bg-[var(--cds-surface-1)] p-4 space-y-2 text-[13px] text-[var(--cds-text-secondary)]"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            <div className="font-medium text-[var(--cds-text-primary)] flex items-center gap-1.5">
              <Sparkles className="w-4 h-4 text-[var(--cds-text-accent)]" />
              内置 6 组无版权例图（本地算法生成）：
            </div>
            <ul className="list-disc pl-5 space-y-1 text-[var(--cds-text-muted)]">
              <li>成对示例：JPG + ARW 自动合并识别</li>
              <li>清晰 vs 手抖模糊组：用于体验放大镜与并排对比</li>
              <li>纯 RAW (.DNG)、竖构图与色彩参考卡：体验直方图与 EXIF 检索</li>
            </ul>
          </div>

          <div className="flex flex-col sm:flex-row items-stretch sm:items-center justify-end gap-2 pt-1">
            {hasItems && (
              <CdsButton
                variant="secondary"
                size="md"
                onClick={() => setStep(1)}
              >
                用当前图库继续教学
              </CdsButton>
            )}
            <CdsButton variant="secondary" size="md" onClick={onSkip}>
              暂不需要，跳过
            </CdsButton>
            <CdsButton
              variant="primary"
              size="md"
              isLoading={sampleLoading}
              onClick={onLoadSamplesAndNext}
              icon={<Sparkles className="w-3.5 h-3.5" />}
            >
              {sampleLoading ? "正在合成例图…" : "载入例图并开始教学"}
            </CdsButton>
          </div>
        </div>
      </div>
    );
  }

  // Interactive spotlight steps (Steps 1..N)
  const cardWidth = Math.min(392, Math.max(300, window.innerWidth - 32));
  const cardHeightEst = 316;
  const margin = 16;
  let cardLeft = Math.max(margin, (window.innerWidth - cardWidth) / 2);
  let cardTop = Math.max(margin, (window.innerHeight - cardHeightEst) / 2);

  if (rect) {
    switch (current.placement) {
      case "right":
        cardLeft = rect.right + 16;
        cardTop = Math.max(64, rect.top + 28);
        break;
      case "left":
        cardLeft = rect.left - cardWidth - 16;
        cardTop = Math.max(64, rect.top + 36);
        break;
      case "top":
        cardLeft = Math.max(margin, rect.left + rect.width / 2 - cardWidth / 2);
        cardTop = rect.top - cardHeightEst - 16;
        break;
      case "bottom":
        cardLeft = rect.right - cardWidth;
        cardTop = rect.bottom + 14;
        break;
      case "bottom-right":
        cardLeft = Math.min(rect.right - cardWidth - 20, window.innerWidth - cardWidth - 24);
        cardTop = Math.min(rect.bottom - cardHeightEst - 20, window.innerHeight - cardHeightEst - 24);
        break;
      default:
        break;
    }
    cardLeft = Math.max(margin, Math.min(cardLeft, window.innerWidth - cardWidth - margin));
    cardTop = Math.max(58, Math.min(cardTop, window.innerHeight - cardHeightEst - margin));
  }

  const isDone = current.checkDone ? current.checkDone(liveStatus) : false;
  const isLast = step >= TUTORIAL_STEPS.length - 1;

  return (
    <div className="fixed inset-0 z-50 pointer-events-none">
      {/* Spotlight cutout ring (allows clicking through into the real app UI) */}
      {rect ? (
        <div
          className="fixed rounded-2xl border-2 border-[var(--cds-fill-accent)] transition-all duration-300 pointer-events-none"
          style={{
            left: `${Math.max(2, rect.left - 4)}px`,
            top: `${Math.max(2, rect.top - 4)}px`,
            width: `${rect.width + 8}px`,
            height: `${rect.height + 8}px`,
            boxShadow: "0 0 0 9999px rgba(0, 0, 0, 0.56), 0 0 24px hsl(from var(--cds-fill-accent) h s l / 42%)",
          }}
        />
      ) : (
        <div className="fixed inset-0 bg-black/45 pointer-events-none" />
      )}

      {/* Floating interactive guide card */}
      <div
        data-cds="CoachMark"
        data-variant="accent"
        role="dialog"
        aria-modal="false"
        style={{
          left: `${cardLeft}px`,
          top: `${cardTop}px`,
          width: `${cardWidth}px`,
          boxShadow: "0 0 0 1px var(--cds-border-accent), var(--cds-shadow-popover)",
        }}
        className="fixed pointer-events-auto cds-popover-surface rounded-2xl p-5 space-y-3.5 transition-all duration-200"
      >
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <span className="px-2.5 py-0.5 rounded-full bg-[var(--cds-accent-subtle)] text-[var(--cds-text-accent)] text-[12px] font-mono font-semibold tabular-nums">
              步骤 {step} / {TUTORIAL_STEPS.length - 1}
            </span>
            {current.checkDone && isDone && (
              <span className="px-2.5 py-0.5 rounded-full bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)] text-[12px] font-medium flex items-center gap-1">
                <CheckCircle2 className="w-3.5 h-3.5" />
                已完成体验
              </span>
            )}
          </div>
          <button
            type="button"
            onClick={onSkip}
            className="text-[12.5px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer px-2 py-1 rounded-md hover:bg-[var(--cds-alpha-1)]"
          >
            跳过教程
          </button>
        </div>

        <div className="space-y-1.5">
          <h3 className="font-voice text-[17px] font-semibold text-[var(--cds-text-primary)]">
            {current.title}
          </h3>
          <p className="text-[13.5px] text-[var(--cds-text-secondary)] leading-relaxed">
            {current.description}
          </p>
        </div>

        <div
          className={`px-3.5 py-2.5 rounded-xl text-[12.5px] leading-snug ${
            isDone
              ? "bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)] font-medium"
              : "bg-[var(--cds-accent-subtle)] text-[var(--cds-text-primary)]"
          }`}
        >
          {isDone ? "✓ 太棒了！你已触发该操作，可以点击「下一步」继续。" : current.actionHint}
        </div>

        <div className="flex items-center justify-between gap-2 pt-1">
          <CdsButton
            variant="secondary"
            size="md"
            disabled={step <= 1}
            onClick={() => setStep(step - 1)}
            icon={<ChevronLeft className="w-3.5 h-3.5" />}
          >
            上一步
          </CdsButton>

          {isLast ? (
            <div className="flex items-center gap-1.5">
              <CdsButton variant="secondary" size="md" onClick={onFinishKeep}>
                保留例图练习
              </CdsButton>
              <CdsButton variant="primary" size="md" onClick={onFinishClear}>
                完成教程
              </CdsButton>
            </div>
          ) : (
            <CdsButton
              variant="primary"
              size="md"
              onClick={() => setStep(step + 1)}
              icon={<ChevronRight className="w-3.5 h-3.5" />}
              iconPosition="right"
            >
              下一步
            </CdsButton>
          )}
        </div>
      </div>
    </div>
  );
}
