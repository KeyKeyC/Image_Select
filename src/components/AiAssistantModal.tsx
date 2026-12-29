import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Bot,
  Calculator,
  Check,
  CheckCircle2,
  Eye,
  EyeOff,
  FileText,
  Film,
  Play,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  Star,
  Tags,
  Trash2,
  Upload,
  Zap,
} from "lucide-react";
import type {
  AiApplyMode,
  AiBurstPickResult,
  AiConfig,
  AiGeminiMediaResolution,
  AiProgress,
  AiProtocol,
  AiReviewItemResult,
  AiTagScopeMode,
  AiVideoEnvSummary,
  AiVideoMode,
  MediaItem,
  TagScopeImportResult,
  VideoProbeItem,
} from "../types";
import {
  DEFAULT_AI_CONFIG,
  estimateAiBatchCost,
  findGeminiModelSpec,
  GEMINI_MODEL_PRESETS,
  normalizeAiConfig,
} from "../utils/aiCost";
import { CdsButton } from "./CdsButton";
import { CdsDialog } from "./CdsDialog";
import { SegmentedControl } from "./SegmentedControl";

export { DEFAULT_AI_CONFIG, normalizeAiConfig };

interface ProviderPreset {
  id: string;
  label: string;
  protocol: AiProtocol;
  base_url: string;
  model: string;
  hint: string;
}

const PROVIDER_PRESETS: ProviderPreset[] = [
  {
    id: "siliconflow",
    label: "硅基流动",
    protocol: "openai_compat",
    base_url: "https://api.siliconflow.cn/v1",
    model: "Qwen/Qwen2.5-VL-7B-Instruct",
    hint: "支持 Qwen2.5-VL / GLM-4.1V，注册即用免费额度（支持视频多帧抽帧审片）",
  },
  {
    id: "dashscope",
    label: "阿里云百炼",
    protocol: "openai_compat",
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    model: "qwen-vl-max",
    hint: "通义千问 Qwen-VL 系列，中文场景、人像与多帧视频审片准度高",
  },
  {
    id: "volcengine",
    label: "火山方舟",
    protocol: "openai_compat",
    base_url: "https://ark.cn-beijing.volces.com/api/v3",
    model: "doubao-1-5-vision-pro-32k",
    hint: "字节豆包视觉模型（模型字段填写接入点 Endpoint ID 或模型名）",
  },
  {
    id: "zhipu",
    label: "智谱 GLM-4V",
    protocol: "openai_compat",
    base_url: "https://open.bigmodel.cn/api/paas/v4",
    model: "glm-4v-flash",
    hint: "支持 glm-4v-flash / glm-4v-plus",
  },
  {
    id: "gemini",
    label: "Google Gemini",
    protocol: "gemini",
    base_url: "https://generativelanguage.googleapis.com",
    model: "gemini-3.8-flash",
    hint: "支持原生低分辨率视频直传与多帧抽帧，支持 mediaResolution 省流控制",
  },
  {
    id: "openai",
    label: "OpenAI",
    protocol: "openai_compat",
    base_url: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
    hint: "OpenAI 官方或兼容中转站 / OpenRouter",
  },
  {
    id: "ollama",
    label: "Ollama 本地",
    protocol: "ollama",
    base_url: "http://127.0.0.1:11434",
    model: "qwen2.5vl:7b",
    hint: "纯本地免费离线运行，无需 API Key，照片与视频帧不出本机",
  },
  {
    id: "custom",
    label: "自定义",
    protocol: "openai_compat",
    base_url: "",
    model: "",
    hint: "手动填入任意兼容接口地址、协议与模型名",
  },
];

export function isAiConfigReady(rawCfg: AiConfig): boolean {
  const cfg = normalizeAiConfig(rawCfg);
  if (!cfg.model.trim()) return false;
  if (cfg.protocol === "ollama") return true;
  const base = cfg.base_url.trim().toLowerCase();
  const isLocal = base.includes("127.0.0.1") || base.includes("localhost");
  return isLocal || cfg.api_key.trim().length > 0;
}

interface AiAssistantModalProps {
  config: AiConfig;
  onUpdateConfig: (next: AiConfig) => void;
  selectedItems: MediaItem[];
  filteredItems: MediaItem[];
  compareBurstImages: MediaItem[];
  running: boolean;
  progress: AiProgress | null;
  aiResultsMap: Record<string, AiReviewItemResult>;
  burstPickResult: AiBurstPickResult | null;
  burstRunning: boolean;
  onRunBatch: (targets: MediaItem[], applyMode: AiApplyMode) => void;
  onCancelBatch: () => void;
  onApplyResults: (results: AiReviewItemResult[]) => void;
  onRunBurstPick: (targets: MediaItem[]) => void;
  onFocusItem: (id: string) => void;
  initialTab?: "review" | "config";
  onClose: () => void;
}

export function AiAssistantModal({
  config: rawConfig,
  onUpdateConfig,
  selectedItems,
  filteredItems,
  compareBurstImages,
  running,
  progress,
  aiResultsMap,
  burstPickResult,
  burstRunning,
  onRunBatch,
  onCancelBatch,
  onApplyResults,
  onRunBurstPick,
  onFocusItem,
  initialTab,
  onClose,
}: AiAssistantModalProps) {
  const cfg = useMemo(() => normalizeAiConfig(rawConfig), [rawConfig]);
  const configured = isAiConfigReady(cfg);
  const [tab, setTab] = useState<"review" | "config">(
    initialTab ?? (configured ? "review" : "config")
  );
  const [scope, setScope] = useState<"selected" | "pending" | "all">(
    selectedItems.length >= 1 ? "selected" : "pending"
  );
  const [showKey, setShowKey] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testFeedback, setTestFeedback] = useState<{
    ok: boolean;
    msg: string;
  } | null>(null);
  const [importingScope, setImportingScope] = useState(false);
  const [scopeNotice, setScopeNotice] = useState<string | null>(null);
  const [videoEnv, setVideoEnv] = useState<{
    has_ffmpeg: boolean;
    has_native_mf: boolean;
  } | null>(null);
  const [videoProbeMap, setVideoProbeMap] = useState<
    Record<string, VideoProbeItem>
  >({});

  const pendingItems = useMemo(
    () => filteredItems.filter((i) => i.status === "pending"),
    [filteredItems]
  );
  const rawTargets =
    scope === "selected"
      ? selectedItems
      : scope === "pending"
      ? pendingItems
      : filteredItems;
  const maxBatch = Math.max(1, Math.min(100, cfg.max_batch_count || 24));
  const cappedTargets = useMemo(
    () => rawTargets.slice(0, maxBatch),
    [rawTargets, maxBatch]
  );

  // Probe target video durations + system ffmpeg availability for accurate cost estimation
  const videoPathsKey = useMemo(() => {
    const paths = cappedTargets
      .filter((i) => i.media_type === "video" && i.video_path)
      .map((i) => i.video_path as string);
    return paths.join("\n");
  }, [cappedTargets]);

  useEffect(() => {
    let active = true;
    const paths = videoPathsKey ? videoPathsKey.split("\n") : [];
    invoke<AiVideoEnvSummary>("probe_ai_video_env", { paths })
      .then((res) => {
        if (!active) return;
        setVideoEnv({
          has_ffmpeg: res.has_ffmpeg,
          has_native_mf: res.has_native_mf,
        });
        if (res.videos.length > 0) {
          setVideoProbeMap((prev) => {
            const next = { ...prev };
            for (const v of res.videos) {
              next[v.path] = v;
            }
            return next;
          });
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [videoPathsKey]);

  const costEstimate = useMemo(
    () => estimateAiBatchCost(cfg, cappedTargets, videoProbeMap),
    [cfg, cappedTargets, videoProbeMap]
  );

  const visibleResults = cappedTargets
    .map((it) => ({ item: it, res: aiResultsMap[it.id] }))
    .filter(
      (entry): entry is { item: MediaItem; res: AiReviewItemResult } =>
        Boolean(entry.res)
    );
  const applicableResults = visibleResults
    .map((e) => e.res)
    .filter((r) => !r.error);

  const pct =
    progress && progress.total > 0
      ? Math.round((progress.current / progress.total) * 100)
      : 0;

  const activePreset = PROVIDER_PRESETS.find(
    (p) => p.id === cfg.provider_preset
  );
  const activeGeminiSpec =
    cfg.protocol === "gemini" ? findGeminiModelSpec(cfg.model) : null;

  const handleTestConnection = async () => {
    setTesting(true);
    setTestFeedback(null);
    try {
      const msg = await invoke<string>("test_ai_connection", { config: cfg });
      setTestFeedback({ ok: true, msg });
    } catch (err) {
      setTestFeedback({ ok: false, msg: String(err) });
    } finally {
      setTesting(false);
    }
  };

  const handleImportScopeFile = async () => {
    setImportingScope(true);
    setScopeNotice(null);
    try {
      const picked = await invoke<string | null>("pick_scope_file", {
        title: "选择标签范围文档 (.docx / .txt / .md / .csv)",
      });
      if (!picked) return;
      const imported = await invoke<TagScopeImportResult>(
        "import_tag_scope_file",
        { path: picked }
      );
      const nextMode: AiTagScopeMode =
        cfg.tag_scope_mode === "free" ? "prefer_list" : cfg.tag_scope_mode ?? "prefer_list";
      onUpdateConfig({
        ...cfg,
        tag_scope_mode: nextMode,
        tag_scope_text: imported.content,
        tag_scope_source: imported.file_name,
      });
      setScopeNotice(
        `已导入 ${imported.file_name}（${imported.char_count} 字${
          imported.truncated ? "，已截取前 8000 字" : ""
        }）`
      );
    } catch (err) {
      setScopeNotice(`导入失败：${String(err)}`);
    } finally {
      setImportingScope(false);
    }
  };

  const formatTargetCountBadge = (items: MediaItem[]) => {
    const imgs = items.filter((i) => i.media_type === "image").length;
    const vids = items.filter((i) => i.media_type === "video").length;
    if (vids === 0) return `${imgs}`;
    if (imgs === 0) return `${vids} 段视频`;
    return `${imgs}图+${vids}视频`;
  };

  const formatUsdShort = (usd: number) => {
    if (usd < 0.0001 && usd > 0) return "< $0.0001";
    return `$${usd.toFixed(4)}`;
  };

  return (
    <CdsDialog
      size="lg"
      tone="brand"
      titleId="ai-modal-title"
      title="AI 视觉智能审片助手"
      subtitle={
        configured
          ? `已就绪 · ${cfg.model}${cfg.protocol === "gemini" ? ` (${cfg.video_max_dim ?? 480}p / ${cfg.gemini_media_resolution === "high" ? "高精度" : "省流"})` : ""}`
          : "未配置模型密钥 · 支持照片/视频抽帧与 Gemini 原生视频直传"
      }
      icon={<Bot className="w-4 h-4" />}
      preventClose={running || burstRunning}
      closeLabel="关闭 AI 助手"
      onClose={onClose}
      headerRight={
        <SegmentedControl<"review" | "config">
          ariaLabel="AI 面板切换"
          size="sm"
          value={tab}
          onChange={setTab}
          className="w-[236px]"
          tabs={[
            { id: "review", label: "审片工作台" },
            { id: "config", label: "接口与视频配置" },
          ]}
        />
      }
    >
      {tab === "config" ? (
        <div className="space-y-4 text-[13.5px]">
          <div>
            <div className="text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-2">
              快速选择服务商模板
            </div>
            <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
              {PROVIDER_PRESETS.map((preset) => {
                const active = cfg.provider_preset === preset.id;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    onClick={() => {
                      setTestFeedback(null);
                      onUpdateConfig({
                        ...cfg,
                        enabled: true,
                        provider_preset: preset.id,
                        protocol: preset.protocol,
                        base_url:
                          preset.id === "custom"
                            ? cfg.base_url
                            : preset.base_url,
                        model:
                          preset.id === "custom" ? cfg.model : preset.model,
                      });
                    }}
                    style={
                      active
                        ? undefined
                        : { boxShadow: "var(--cds-panel-shadow)" }
                    }
                    className={`cds-btn-squish h-9 px-3 rounded-lg text-[13px] font-medium cursor-pointer transition-colors ${
                      active
                        ? "bg-[var(--cds-fill-brand)] text-[var(--cds-on-brand)]"
                        : "bg-[var(--cds-surface-3)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-fill-secondary-hover)]"
                    }`}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>
            {activePreset && (
              <p className="mt-2.5 text-[12.5px] text-[var(--cds-text-muted)]">
                {activePreset.hint}
              </p>
            )}
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
            <div>
              <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                请求协议
              </label>
              <select
                value={cfg.protocol}
                onChange={(e) => {
                  const nextProtocol = e.target.value as AiProtocol;
                  const curPreset = PROVIDER_PRESETS.find(
                    (p) => p.id === cfg.provider_preset
                  );
                  const nextPreset =
                    curPreset &&
                    curPreset.id !== "custom" &&
                    curPreset.protocol !== nextProtocol
                      ? "custom"
                      : cfg.provider_preset;
                  onUpdateConfig({
                    ...cfg,
                    protocol: nextProtocol,
                    provider_preset: nextPreset,
                  });
                }}
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
              >
                <option value="openai_compat">OpenAI 兼容 (/chat/completions)</option>
                <option value="gemini">Google Gemini 原生 (generateContent + 视频直传)</option>
                <option value="ollama">Ollama 本地视觉模型 (/api/chat)</option>
              </select>
            </div>

            <div>
              <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                视觉模型名称 (Model)
              </label>
              <input
                type="text"
                value={cfg.model}
                onChange={(e) =>
                  onUpdateConfig({ ...cfg, model: e.target.value })
                }
                placeholder={
                  cfg.protocol === "gemini"
                    ? "如 gemini-3.8-flash 或 gemini-3.5-flash-lite"
                    : "如 Qwen/Qwen2.5-VL-7B-Instruct"
                }
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
              />
            </div>
          </div>

          {/* Gemini Model Picker & Reference Pricing Table */}
          {cfg.protocol === "gemini" && (
            <div
              className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-2.5"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="text-[12.5px] font-semibold text-[var(--cds-text-brand)] flex items-center gap-1.5">
                  <Sparkles className="w-3.5 h-3.5" />
                  Gemini 视觉模型快速选型与官方单价参考 (USD / 1M Tokens)
                </span>
                <span className="text-[11.5px] text-[var(--cds-text-muted)]">
                  点选即可切换，支持上方自定义新模型名
                </span>
              </div>
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                {GEMINI_MODEL_PRESETS.map((spec) => {
                  const isSel = cfg.model.trim().toLowerCase() === spec.id;
                  return (
                    <button
                      key={spec.id}
                      type="button"
                      onClick={() => onUpdateConfig({ ...cfg, model: spec.id })}
                      className={`cds-press text-left p-2.5 rounded-lg transition-colors cursor-pointer ${
                        isSel
                          ? "bg-[var(--cds-fill-brand-subtle)] ring-1 ring-[var(--cds-fill-brand)]"
                          : "bg-[var(--cds-surface-3)] hover:bg-[var(--cds-fill-secondary-hover)]"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="font-medium text-[13px] text-[var(--cds-text-primary)]">
                          {spec.label}
                        </span>
                        <div className="flex items-center gap-1 shrink-0">
                          {spec.freeTier && (
                            <span className="px-1.5 py-0.5 rounded text-[10.5px] bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)]">
                              免费层
                            </span>
                          )}
                          <span className="px-1.5 py-0.5 rounded text-[10.5px] bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)]">
                            {spec.badge}
                          </span>
                        </div>
                      </div>
                      <div className="mt-1 flex items-center justify-between text-[11.5px] font-mono text-[var(--cds-text-muted)] tabular-nums">
                        <span>输入 ${spec.inputPerMillionUsd.toFixed(2)}/M</span>
                        <span>输出 ${spec.outputPerMillionUsd.toFixed(2)}/M</span>
                      </div>
                    </button>
                  );
                })}
              </div>
              {activeGeminiSpec && (
                <div className="text-[12px] text-[var(--cds-text-secondary)] pt-0.5">
                  当前选型说明：{activeGeminiSpec.note}
                </div>
              )}
            </div>
          )}

          <div>
            <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
              接口地址 (Base URL)
            </label>
            <input
              type="text"
              value={cfg.base_url}
              onChange={(e) =>
                onUpdateConfig({ ...cfg, base_url: e.target.value })
              }
              placeholder={
                cfg.protocol === "ollama"
                  ? "http://127.0.0.1:11434"
                  : cfg.protocol === "gemini"
                  ? "https://generativelanguage.googleapis.com"
                  : "https://api.siliconflow.cn/v1"
              }
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] font-mono"
            />
          </div>

          <div>
            <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
              API Key{" "}
              {cfg.protocol === "ollama" && (
                <span className="text-[var(--cds-status-keep)]">
                  （Ollama 本地模型免填）
                </span>
              )}
            </label>
            <div className="flex gap-2">
              <input
                type={showKey ? "text" : "password"}
                value={cfg.api_key}
                onChange={(e) =>
                  onUpdateConfig({
                    ...cfg,
                    enabled: true,
                    api_key: e.target.value,
                  })
                }
                placeholder={
                  cfg.protocol === "ollama"
                    ? "本地 Ollama 无需填写密钥"
                    : "sk-... / AIza..."
                }
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="flex-1 h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] font-mono"
              />
              <CdsButton
                variant="secondary"
                size="icon"
                aria-label={showKey ? "隐藏密钥" : "显示密钥"}
                onClick={() => setShowKey((s) => !s)}
                icon={
                  showKey ? (
                    <EyeOff className="w-4 h-4" />
                  ) : (
                    <Eye className="w-4 h-4" />
                  )
                }
              />
            </div>
          </div>

          {/* Image & Video Compression / Sampling Strategy */}
          <div
            className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-3"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-[12.5px] font-semibold text-[var(--cds-text-primary)] flex items-center gap-1.5">
                <Film className="w-3.5 h-3.5 text-[var(--cds-text-brand)]" />
                视频审片与低清省流策略
              </span>
              {videoEnv && (
                <span
                  className={`px-2 py-0.5 rounded-md text-[11.5px] ${
                    videoEnv.has_ffmpeg
                      ? "bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)]"
                      : "bg-[var(--cds-alpha-1)] text-[var(--cds-text-muted)]"
                  }`}
                >
                  {videoEnv.has_ffmpeg
                    ? "已检测到 ffmpeg（支持全编码抽帧与压制）"
                    : "系统内置解码（常规 MP4/MOV 可用，Sony 10-bit 建议装 ffmpeg）"}
                </span>
              )}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div>
                <label className="block text-[12px] font-medium text-[var(--cds-text-muted)] mb-1">
                  视频处理方式
                </label>
                <select
                  value={cfg.video_mode}
                  onChange={(e) =>
                    onUpdateConfig({
                      ...cfg,
                      video_mode: e.target.value as AiVideoMode,
                    })
                  }
                  style={{ boxShadow: "var(--cds-panel-shadow)" }}
                  className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <option value="auto">
                    智能自动（Gemini 原生视频 / 其他模型多帧抽帧）
                  </option>
                  <option value="keyframes">
                    统一多帧均匀抽帧（适合全平台视觉模型）
                  </option>
                  <option value="gemini_native">
                    强制 Gemini 原生直传压缩视频
                  </option>
                </select>
              </div>

              <div>
                <label className="block text-[12px] font-medium text-[var(--cds-text-muted)] mb-1">
                  抽帧审片张数（抽帧模式生效）
                </label>
                <select
                  value={cfg.video_frame_count}
                  onChange={(e) =>
                    onUpdateConfig({
                      ...cfg,
                      video_frame_count: Number(e.target.value),
                    })
                  }
                  style={{ boxShadow: "var(--cds-panel-shadow)" }}
                  className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <option value={2}>2 帧（极速概览）</option>
                  <option value={4}>4 帧（均衡推荐）</option>
                  <option value={6}>6 帧（细致动态）</option>
                  <option value={8}>8 帧（长片段推荐）</option>
                  <option value={10}>10 帧（逐段精看）</option>
                </select>
              </div>

              <div>
                <label className="block text-[12px] font-medium text-[var(--cds-text-muted)] mb-1">
                  Gemini 视频上传降分辨率（省流量与 Token）
                </label>
                <select
                  value={cfg.video_max_dim}
                  onChange={(e) =>
                    onUpdateConfig({
                      ...cfg,
                      video_max_dim: Number(e.target.value),
                    })
                  }
                  style={{ boxShadow: "var(--cds-panel-shadow)" }}
                  className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <option value={360}>360p 极省快速代理（约 2fps，体积压缩 ~90%）</option>
                  <option value={480}>480p 均衡低清代理（推荐，兼顾字幕与人物）</option>
                  <option value={720}>720p 清晰细节代理（体积适中）</option>
                </select>
              </div>

              <div>
                <label className="block text-[12px] font-medium text-[var(--cds-text-muted)] mb-1">
                  Gemini 媒体解析精度 (mediaResolution)
                </label>
                <select
                  value={cfg.gemini_media_resolution}
                  onChange={(e) =>
                    onUpdateConfig({
                      ...cfg,
                      gemini_media_resolution: e.target
                        .value as AiGeminiMediaResolution,
                    })
                  }
                  style={{ boxShadow: "var(--cds-panel-shadow)" }}
                  className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] cursor-pointer"
                >
                  <option value="low">低精度省流模式（~100 tok/秒，省 67% 费用）</option>
                  <option value="medium">中等精度模式（~100 tok/秒）</option>
                  <option value="high">高精度细看模式（~300 tok/秒，耗费 3 倍）</option>
                </select>
              </div>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3.5 pt-0.5">
            <div>
              <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                上传照片/帧图最长边
              </label>
              <select
                value={cfg.max_image_dim}
                onChange={(e) =>
                  onUpdateConfig({
                    ...cfg,
                    max_image_dim: Number(e.target.value),
                  })
                }
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
              >
                <option value={768}>768 px（极速省额度）</option>
                <option value={1024}>1024 px（均衡推荐）</option>
                <option value={1536}>1536 px（高清查眼神）</option>
              </select>
            </div>
            <div>
              <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                单批最大分析数量限制
              </label>
              <select
                value={cfg.max_batch_count}
                onChange={(e) =>
                  onUpdateConfig({
                    ...cfg,
                    max_batch_count: Number(e.target.value),
                  })
                }
                style={{ boxShadow: "var(--cds-panel-shadow)" }}
                className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] cursor-pointer"
              >
                <option value={12}>最多 12 项</option>
                <option value={24}>最多 24 项（推荐）</option>
                <option value={50}>最多 50 项</option>
                <option value={100}>最多 100 项</option>
              </select>
            </div>
          </div>

          <div className="flex items-center justify-between gap-3 pt-1">
            <CdsButton
              variant="secondary"
              size="md"
              isLoading={testing}
              onClick={handleTestConnection}
              icon={<Zap className="w-4 h-4 text-[var(--cds-text-brand)]" />}
            >
              测试接口连通性
            </CdsButton>

            {configured && (
              <CdsButton
                variant="primary"
                size="md"
                onClick={() => setTab("review")}
              >
                去审片工作台 →
              </CdsButton>
            )}
          </div>

          {testFeedback && (
            <div
              className={`p-3.5 rounded-xl text-[12.5px] break-all ${
                testFeedback.ok
                  ? "bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)]"
                  : "bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)]"
              }`}
            >
              {testFeedback.msg}
            </div>
          )}

          <div className="p-3.5 rounded-xl bg-[var(--cds-alpha-1)] flex items-start gap-2.5 text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
            <ShieldCheck className="w-4.5 h-4.5 text-[var(--cds-status-keep)] shrink-0 mt-0.5" />
            <span>
              隐私与成本保护：仅在主动点击分析时压缩小图或转码低分辨率视频发送到您配置的接口；绝不上传原始 RAW 或 4K 原片，Gemini 临时上传文件会在分析完成后立即自动删除。
            </span>
          </div>
        </div>
      ) : (
        /* Tab 1: Review Workbench */
        <div className="space-y-4 text-[13.5px]">
          {!configured && (
            <div className="p-3.5 rounded-xl bg-[var(--cds-status-warn-bg)] flex items-center justify-between gap-2 text-[12.5px] text-[var(--cds-status-warn)]">
              <span>尚未配置 API Key 或本地 Ollama 模型，请先完成接口配置。</span>
              <CdsButton
                variant="primary"
                size="sm"
                onClick={() => setTab("config")}
                icon={<SlidersHorizontal className="w-3.5 h-3.5" />}
              >
                去配置
              </CdsButton>
            </div>
          )}

          {/* Scope & Apply Mode */}
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
            <div>
              <div className="text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                分析范围（支持照片与视频，每次上限 {maxBatch} 项）
              </div>
              <div className="flex flex-wrap gap-1.5">
                <CdsButton
                  variant={scope === "selected" ? "accent" : "secondary"}
                  size="sm"
                  disabled={selectedItems.length === 0}
                  onClick={() => setScope("selected")}
                >
                  当前选中 ({formatTargetCountBadge(selectedItems)})
                </CdsButton>
                <CdsButton
                  variant={scope === "pending" ? "accent" : "secondary"}
                  size="sm"
                  onClick={() => setScope("pending")}
                >
                  待审队列 ({formatTargetCountBadge(pendingItems)})
                </CdsButton>
                <CdsButton
                  variant={scope === "all" ? "accent" : "secondary"}
                  size="sm"
                  onClick={() => setScope("all")}
                >
                  全部筛选 ({formatTargetCountBadge(filteredItems)})
                </CdsButton>
              </div>
            </div>

            <div>
              <div className="text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
                结果写入方式
              </div>
              <div className="flex flex-wrap gap-1.5">
                <CdsButton
                  variant={
                    cfg.apply_mode === "suggest_only" ? "accent" : "secondary"
                  }
                  size="sm"
                  onClick={() =>
                    onUpdateConfig({ ...cfg, apply_mode: "suggest_only" })
                  }
                >
                  仅生成建议（安全预览）
                </CdsButton>
                <CdsButton
                  variant={
                    cfg.apply_mode === "auto_apply" ? "accent" : "secondary"
                  }
                  size="sm"
                  onClick={() =>
                    onUpdateConfig({ ...cfg, apply_mode: "auto_apply" })
                  }
                >
                  自动写入星级/标签/状态
                </CdsButton>
              </div>
            </div>
          </div>

          {/* Tag Count & Custom Tag Scope Config Card */}
          <div
            className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-2.5"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[12.5px] font-semibold text-[var(--cds-text-primary)] flex items-center gap-1.5">
                <Tags className="w-3.5 h-3.5 text-[var(--cds-text-brand)]" />
                自动打标签设置（数量与范围可控）
              </span>
              <div className="flex items-center gap-1.5">
                <span className="text-[12px] text-[var(--cds-text-muted)]">
                  每项最多标签数：
                </span>
                {[3, 5, 8, 10, 12].map((n) => (
                  <button
                    key={n}
                    type="button"
                    onClick={() => onUpdateConfig({ ...cfg, tag_count: n })}
                    className={`cds-press h-6 px-2 rounded-md text-[12px] font-mono tabular-nums cursor-pointer transition-colors ${
                      (cfg.tag_count ?? 5) === n
                        ? "bg-[var(--cds-fill-brand)] text-[var(--cds-on-brand)] font-semibold"
                        : "bg-[var(--cds-surface-3)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
                    }`}
                  >
                    {n}
                  </button>
                ))}
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-1.5">
                {(
                  [
                    { id: "free", label: "自由打标" },
                    { id: "prefer_list", label: "优先采用下方范围" },
                    { id: "strict_list", label: "严格仅从下方范围选择" },
                  ] as const
                ).map((modeOpt) => (
                  <CdsButton
                    key={modeOpt.id}
                    variant={
                      cfg.tag_scope_mode === modeOpt.id ? "accent" : "secondary"
                    }
                    size="xs"
                    onClick={() =>
                      onUpdateConfig({ ...cfg, tag_scope_mode: modeOpt.id })
                    }
                  >
                    {modeOpt.label}
                  </CdsButton>
                ))}
              </div>

              <div className="flex items-center gap-1.5">
                <CdsButton
                  variant="secondary"
                  size="xs"
                  isLoading={importingScope}
                  onClick={handleImportScopeFile}
                  icon={<Upload className="w-3.5 h-3.5" />}
                >
                  导入 Word (.docx) / TXT
                </CdsButton>
                {(cfg.tag_scope_text ?? "").trim().length > 0 && (
                  <CdsButton
                    variant="ghost"
                    size="xs"
                    onClick={() => {
                      setScopeNotice(null);
                      onUpdateConfig({
                        ...cfg,
                        tag_scope_text: "",
                        tag_scope_source: "",
                      });
                    }}
                    icon={<Trash2 className="w-3.5 h-3.5" />}
                  >
                    清空
                  </CdsButton>
                )}
              </div>
            </div>

            {(cfg.tag_scope_source || scopeNotice) && (
              <div className="flex items-center gap-1.5 text-[12px] text-[var(--cds-text-brand)]">
                <FileText className="w-3.5 h-3.5 shrink-0" />
                <span>
                  {scopeNotice || `当前范围文件：${cfg.tag_scope_source}`}
                </span>
              </div>
            )}

            <textarea
              rows={3}
              value={cfg.tag_scope_text ?? ""}
              onChange={(e) => {
                const nextText = e.target.value;
                const hasText = nextText.trim().length > 0;
                if (!hasText) {
                  setScopeNotice(null);
                }
                onUpdateConfig({
                  ...cfg,
                  tag_scope_text: nextText,
                  tag_scope_source: hasText ? cfg.tag_scope_source : "",
                  tag_scope_mode:
                    hasText && cfg.tag_scope_mode === "free"
                      ? "prefer_list"
                      : cfg.tag_scope_mode,
                });
              }}
              placeholder="输入或粘贴允许 AI 选用的标签范围，或直接用自然语言描述要求（也可上方导入 Word .docx / TXT）：&#10;例如：人物互动、情绪微笑、逆光剪影、全景交代、近景特写、运镜稳定、空镜转场；要求结合景别与氛围打标"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full p-2.5 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] leading-relaxed resize-y"
            />
          </div>

          {/* Optional Custom Guidance */}
          <div>
            <label className="block text-[12.5px] font-medium text-[var(--cds-text-muted)] mb-1.5">
              额外审片侧重点（可选，自动保存）
            </label>
            <input
              type="text"
              value={cfg.custom_prompt}
              onChange={(e) =>
                onUpdateConfig({ ...cfg, custom_prompt: e.target.value })
              }
              placeholder="例如：重点挑出闭眼、跑焦与剧烈手抖片段；保留有故事感的逆光镜头"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className="w-full h-9 px-3 rounded-lg bg-[var(--cds-surface-3)] text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)]"
            />
          </div>

          {/* Live Cost & Token Estimation Card */}
          <div
            className="p-3.5 rounded-xl bg-[var(--cds-surface-1)] space-y-2"
            style={{ boxShadow: "var(--cds-panel-shadow)" }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[12.5px] font-semibold text-[var(--cds-text-primary)] flex items-center gap-1.5">
                <Calculator className="w-3.5 h-3.5 text-[var(--cds-text-brand)]" />
                本批 Token 与费用预估参考
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                {cfg.protocol === "gemini" && (
                  <select
                    aria-label="Gemini 模型快捷切换"
                    value={cfg.model}
                    onChange={(e) =>
                      onUpdateConfig({ ...cfg, model: e.target.value })
                    }
                    className="h-6 px-2 rounded-md bg-[var(--cds-surface-3)] text-[12px] text-[var(--cds-text-primary)] cursor-pointer"
                  >
                    {GEMINI_MODEL_PRESETS.map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.label} (${m.inputPerMillionUsd}/M)
                      </option>
                    ))}
                    {!activeGeminiSpec && (
                      <option value={cfg.model}>{cfg.model} (自定义)</option>
                    )}
                  </select>
                )}
                {costEstimate.videoCount > 0 && (
                  <span className="px-2 py-0.5 rounded-md bg-[var(--cds-alpha-1)] text-[11.5px] text-[var(--cds-text-secondary)]">
                    {costEstimate.usesGeminiNativeVideo
                      ? `Gemini 原生 ${cfg.video_max_dim ?? 480}p · ${
                          cfg.gemini_media_resolution === "high"
                            ? "高精度"
                            : "省流低/中精"
                        }`
                      : `通用抽帧 ${cfg.video_frame_count ?? 4} 帧/视频`}
                  </span>
                )}
              </div>
            </div>

            <div className="flex flex-wrap items-baseline justify-between gap-2 text-[12.5px]">
              <span className="text-[var(--cds-text-secondary)]">
                待审：
                <strong className="font-mono text-[var(--cds-text-primary)] mx-0.5">
                  {costEstimate.imageCount}
                </strong>
                张照片
                {costEstimate.videoCount > 0 && (
                  <>
                    {" + "}
                    <strong className="font-mono text-[var(--cds-text-primary)] mx-0.5">
                      {costEstimate.videoCount}
                    </strong>
                    段视频（约 {Math.round(costEstimate.totalVideoSecs)} 秒）
                  </>
                )}
                {" · 预估总用量 "}
                <strong className="font-mono text-[var(--cds-text-primary)]">
                  ~{costEstimate.totalTokens.toLocaleString()}
                </strong>{" "}
                tokens
              </span>

              <span className="font-mono font-semibold tabular-nums text-[var(--cds-text-brand)]">
                {costEstimate.isFreeLocal
                  ? "本地 ¥0.00 (免费)"
                  : costEstimate.estimatedUsd !== null &&
                    costEstimate.estimatedCny !== null
                  ? `约 ${formatUsdShort(
                      costEstimate.estimatedUsd
                    )} (≈ ¥${costEstimate.estimatedCny.toFixed(3)})`
                  : "以当前平台实时计费为准"}
              </span>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-[var(--cds-text-muted)]">
              <span>{costEstimate.pricingLabel}（按画面时长/帧数与模型单价估算，仅供参考）</span>
              {costEstimate.savedVideoTokensVsHigh > 0 && (
                <span className="text-[var(--cds-status-keep)]">
                  已降清省流：较 Gemini 高精模式约省{" "}
                  {costEstimate.savedVideoTokensVsHigh.toLocaleString()} tokens
                </span>
              )}
            </div>
          </div>

          {/* Action Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
            <div className="flex flex-wrap items-center gap-2">
              {running ? (
                <CdsButton
                  variant="danger"
                  size="md"
                  onClick={onCancelBatch}
                  icon={<Square className="w-3.5 h-3.5 fill-current" />}
                >
                  停止分析
                </CdsButton>
              ) : (
                <CdsButton
                  variant="brand"
                  size="md"
                  disabled={!configured || cappedTargets.length === 0 || burstRunning}
                  onClick={() => onRunBatch(cappedTargets, cfg.apply_mode)}
                  icon={<Play className="w-4 h-4 fill-current" />}
                >
                  开始 AI 审片 ({formatTargetCountBadge(cappedTargets)})
                </CdsButton>
              )}

              {compareBurstImages.length >= 2 && (
                <CdsButton
                  variant="secondary"
                  size="md"
                  disabled={!configured || running}
                  isLoading={burstRunning}
                  onClick={() => onRunBurstPick(compareBurstImages)}
                  icon={
                    <Sparkles className="w-4 h-4 text-[var(--cds-status-warn)]" />
                  }
                >
                  连拍表情优选 ({Math.min(6, compareBurstImages.length)} 张)
                </CdsButton>
              )}
            </div>

            {applicableResults.length > 0 && (
              <button
                type="button"
                onClick={() => onApplyResults(applicableResults)}
                className="cds-press h-9 px-4 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-[13.5px] font-medium text-white flex items-center gap-1.5 cursor-pointer shadow-xs"
              >
                <CheckCircle2 className="w-4 h-4" />
                一键应用全部建议 ({applicableResults.length})
              </button>
            )}
          </div>

          {/* Progress */}
          {running && (
            <div
              className="space-y-2 p-3.5 rounded-xl bg-[var(--cds-surface-1)]"
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
            >
              <div className="flex items-center justify-between text-[13px] text-[var(--cds-text-secondary)]">
                <span className="flex items-center gap-2 truncate">
                  <span className="cds-status-dot" data-kind="running" />
                  <span className="cds-shimmer-text font-medium truncate">
                    {progress
                      ? `正在识别 ${progress.file_name}`
                      : "正在预处理画面/转码并连接 AI…"}
                  </span>
                </span>
                {progress && (
                  <span className="font-mono tabular-nums shrink-0 pl-2">
                    {progress.current}/{progress.total} ({pct}%)
                  </span>
                )}
              </div>
              <div className="w-full h-1.5 rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                <div
                  className="cds-progress-sweep h-full rounded-full bg-[var(--cds-brand)] transition-all duration-150"
                  style={{ width: `${pct}%` }}
                />
              </div>
            </div>
          )}

          {/* Burst AI Pick Winner Banner */}
          {burstPickResult && (
            <div
              className="p-4 rounded-xl bg-[var(--cds-surface-1)] space-y-2"
              style={{ boxShadow: "inset 0 0 0 1px var(--cds-clay)" }}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="font-semibold text-[var(--cds-text-brand)] flex items-center gap-1.5 text-[14px]">
                  <Sparkles className="w-4 h-4" />
                  AI 连拍优选结果
                </span>
                <CdsButton
                  variant="primary"
                  size="xs"
                  onClick={() => {
                    onFocusItem(burstPickResult.best_id);
                    onClose();
                  }}
                >
                  查看推荐成片
                </CdsButton>
              </div>
              <p className="font-voice text-[13.5px] text-[var(--cds-text-primary)] leading-relaxed">
                {burstPickResult.reason}
              </p>
            </div>
          )}

          {/* Results List */}
          {visibleResults.length > 0 && (
            <div className="space-y-2.5 pt-1">
              <div className="text-[12.5px] font-medium text-[var(--cds-text-muted)]">
                AI 评估结果 ({visibleResults.length} 项)
              </div>
              <div className="space-y-2.5">
                {visibleResults.map(({ item, res }) => (
                  <div
                    key={item.id}
                    data-cds="Card"
                    className="p-3.5 rounded-xl bg-surface-1 ground-fill-card cds-painted space-y-2 cds-card-interactive"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          onFocusItem(item.id);
                          onClose();
                        }}
                        className="font-medium text-[14px] text-[var(--cds-text-primary)] hover:text-[var(--cds-text-brand)] truncate cursor-pointer text-left flex items-center gap-1.5"
                      >
                        {item.media_type === "video" && (
                          <span className="px-1.5 py-0.5 rounded bg-[var(--cds-fill-brand-subtle)] text-[var(--cds-text-brand)] font-mono text-[10.5px] shrink-0">
                            VIDEO
                          </span>
                        )}
                        <span className="truncate">{item.base_name}</span>
                      </button>

                      {res.error ? (
                        <span className="text-[12.5px] text-[var(--cds-status-reject)] shrink-0">
                          分析失败
                        </span>
                      ) : (
                        <div className="flex items-center gap-2 shrink-0">
                          <span className="inline-flex items-center gap-1 font-mono text-[var(--cds-status-warn)] font-semibold tabular-nums text-[13px]">
                            <Star className="w-3.5 h-3.5 fill-amber-400 text-amber-500" />
                            {res.rating}
                          </span>
                          <span
                            className={`px-2 py-0.5 rounded-md text-[12px] font-medium ${
                              res.recommended_status === "keep"
                                ? "bg-[var(--cds-status-keep-bg)] text-[var(--cds-status-keep)]"
                                : res.recommended_status === "reject"
                                ? "bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)]"
                                : "bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)]"
                            }`}
                          >
                            {res.recommended_status === "keep"
                              ? "建议保留"
                              : res.recommended_status === "reject"
                              ? "建议去除"
                              : "待定复核"}
                          </span>
                          <CdsButton
                            variant="secondary"
                            size="xs"
                            onClick={() => onApplyResults([res])}
                            icon={<Check className="w-3.5 h-3.5" />}
                          >
                            应用
                          </CdsButton>
                        </div>
                      )}
                    </div>

                    {res.error ? (
                      <p className="text-[12.5px] text-[var(--cds-status-reject)] break-all">
                        {res.error}
                      </p>
                    ) : (
                      <>
                        <p className="text-[13px] text-[var(--cds-text-secondary)] leading-relaxed">
                          {res.summary}
                        </p>
                        {(res.issues.length > 0 || res.tags.length > 0) && (
                          <div className="flex flex-wrap gap-1.5 pt-0.5">
                            {res.issues.map((iss) => (
                              <span
                                key={iss}
                                className="px-2 py-0.5 rounded bg-[var(--cds-status-reject-bg)] text-[var(--cds-status-reject)] text-[12px]"
                              >
                                ⚠ {iss}
                              </span>
                            ))}
                            {res.tags.map((tag) => (
                              <span
                                key={tag}
                                className="px-2 py-0.5 rounded bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)] text-[12px]"
                              >
                                #{tag}
                              </span>
                            ))}
                          </div>
                        )}
                      </>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </CdsDialog>
  );
}
