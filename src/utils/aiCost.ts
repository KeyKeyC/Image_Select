import type { AiConfig, MediaItem, VideoProbeItem } from "../types";

export interface GeminiModelSpec {
  id: string;
  label: string;
  badge: string;
  inputPerMillionUsd: number;
  outputPerMillionUsd: number;
  freeTier: boolean;
  note: string;
}

/**
 * Official Gemini API reference pricing catalog (USD per 1M tokens, reference only).
 */
export const GEMINI_MODEL_PRESETS: GeminiModelSpec[] = [
  {
    id: "gemini-3.5-flash-lite",
    label: "Gemini 3.5 Flash-Lite",
    badge: "极速极省",
    inputPerMillionUsd: 0.30,
    outputPerMillionUsd: 2.50,
    freeTier: true,
    note: "性价比最高，适合大批量图片/视频自动打标与初步筛选（支持免费额度）",
  },
  {
    id: "gemini-3.8-flash",
    label: "Gemini 3.8 Flash",
    badge: "均衡主力",
    inputPerMillionUsd: 0.75,
    outputPerMillionUsd: 3.75,
    freeTier: false,
    note: "速度与审美理解均衡，适合人像表情、视频运镜与连拍优选（限时优惠价参考）",
  },
  {
    id: "gemini-4-hydrogen",
    label: "Gemini 4 Hydrogen",
    badge: "旗舰新版",
    inputPerMillionUsd: 1.50,
    outputPerMillionUsd: 7.50,
    freeTier: true,
    note: "新一代多模态高精度理解，复杂光影与长镜头语义更准（支持免费额度）",
  },
  {
    id: "gemini-4-neon",
    label: "Gemini 4 Neon",
    badge: "高精度推理",
    inputPerMillionUsd: 3.00,
    outputPerMillionUsd: 15.00,
    freeTier: false,
    note: "适合高要求商业成片、细微表情与复杂场景挑片",
  },
  {
    id: "gemini-3.1-pro-preview",
    label: "Gemini 3.1 Pro",
    badge: "专业审片",
    inputPerMillionUsd: 2.00,
    outputPerMillionUsd: 12.00,
    freeTier: false,
    note: "深度美学评价与长视频结构理解",
  },
  {
    id: "gemini-2.5-flash-lite",
    label: "Gemini 2.5 Flash-Lite",
    badge: "轻量经典",
    inputPerMillionUsd: 0.10,
    outputPerMillionUsd: 0.40,
    freeTier: true,
    note: "最低单价轻量版本，适合纯基础分类贴标（支持免费额度）",
  },
];

export const DEFAULT_AI_CONFIG: AiConfig = {
  enabled: false,
  protocol: "openai_compat",
  provider_preset: "siliconflow",
  base_url: "https://api.siliconflow.cn/v1",
  api_key: "",
  model: "Qwen/Qwen2.5-VL-7B-Instruct",
  max_image_dim: 1024,
  max_batch_count: 24,
  apply_mode: "suggest_only",
  custom_prompt: "",
  video_mode: "auto",
  video_frame_count: 4,
  video_max_dim: 480,
  gemini_media_resolution: "low",
  tag_count: 5,
  tag_scope_mode: "free",
  tag_scope_text: "",
  tag_scope_source: "",
};

export function normalizeAiConfig(raw?: Partial<AiConfig> | null): AiConfig {
  return {
    ...DEFAULT_AI_CONFIG,
    ...(raw ?? {}),
    video_mode: raw?.video_mode ?? DEFAULT_AI_CONFIG.video_mode,
    video_frame_count: raw?.video_frame_count ?? DEFAULT_AI_CONFIG.video_frame_count,
    video_max_dim: raw?.video_max_dim ?? DEFAULT_AI_CONFIG.video_max_dim,
    gemini_media_resolution:
      raw?.gemini_media_resolution ?? DEFAULT_AI_CONFIG.gemini_media_resolution,
    tag_count: raw?.tag_count ?? DEFAULT_AI_CONFIG.tag_count,
    tag_scope_mode: raw?.tag_scope_mode ?? DEFAULT_AI_CONFIG.tag_scope_mode,
    tag_scope_text: raw?.tag_scope_text ?? "",
    tag_scope_source: raw?.tag_scope_source ?? "",
  };
}

export function findGeminiModelSpec(modelId: string): GeminiModelSpec | null {
  const norm = modelId.trim().toLowerCase();
  if (!norm) return null;
  return (
    GEMINI_MODEL_PRESETS.find((m) => m.id.toLowerCase() === norm) ??
    GEMINI_MODEL_PRESETS.find((m) => norm.includes(m.id.toLowerCase())) ??
    null
  );
}

export interface BatchCostEstimate {
  imageCount: number;
  videoCount: number;
  totalVideoSecs: number;
  usesGeminiNativeVideo: boolean;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  savedVideoTokensVsHigh: number;
  estimatedUsd: number | null;
  estimatedCny: number | null;
  isFreeLocal: boolean;
  pricingLabel: string;
}

const USD_TO_CNY_REF = 7.25;

export function estimateAiBatchCost(
  rawConfig: AiConfig,
  targets: MediaItem[],
  probeMap: Record<string, VideoProbeItem>
): BatchCostEstimate {
  const cfg = normalizeAiConfig(rawConfig);
  const images = targets.filter((i) => i.media_type === "image");
  const videos = targets.filter((i) => i.media_type === "video");

  const imageCount = images.length;
  const videoCount = videos.length;
  const totalVideoSecs = videos.reduce((acc, item) => {
    const p = item.video_path ? probeMap[item.video_path] : undefined;
    return acc + (p?.duration_secs ?? 12);
  }, 0);

  const usesGeminiNativeVideo =
    cfg.protocol === "gemini" && cfg.video_mode !== "keyframes";

  const promptOverhead =
    180 +
    Math.min(400, Math.ceil((cfg.tag_scope_text?.trim().length ?? 0) / 2.2));
  const perImageInputTokens =
    cfg.protocol === "gemini"
      ? cfg.gemini_media_resolution === "high"
        ? 1120
        : 258
      : cfg.max_image_dim >= 1536
      ? 1105
      : cfg.max_image_dim <= 768
      ? 595
      : 765;

  const framesPerVideo = Math.max(2, Math.min(12, cfg.video_frame_count ?? 4));
  const videoTokPerSec =
    cfg.gemini_media_resolution === "high" ? 300 : 100;

  let videoInputTokens = 0;
  let savedVideoTokensVsHigh = 0;
  if (videoCount > 0) {
    if (usesGeminiNativeVideo) {
      videoInputTokens = Math.round(totalVideoSecs * videoTokPerSec);
      const highResTokens = Math.round(totalVideoSecs * 300);
      savedVideoTokensVsHigh = Math.max(0, highResTokens - videoInputTokens);
    } else {
      videoInputTokens = videoCount * framesPerVideo * perImageInputTokens;
    }
  }

  const imageInputTokens = imageCount * perImageInputTokens;
  const textPromptTokens = (imageCount + videoCount) * promptOverhead;
  const inputTokens = imageInputTokens + videoInputTokens + textPromptTokens;

  const perItemOutTokens = 110 + (cfg.tag_count ?? 5) * 10;
  const outputTokens = (imageCount + videoCount) * perItemOutTokens;
  const totalTokens = inputTokens + outputTokens;

  if (cfg.protocol === "ollama") {
    return {
      imageCount,
      videoCount,
      totalVideoSecs,
      usesGeminiNativeVideo,
      inputTokens,
      outputTokens,
      totalTokens,
      savedVideoTokensVsHigh,
      estimatedUsd: 0,
      estimatedCny: 0,
      isFreeLocal: true,
      pricingLabel: "本地 Ollama 免费离线运行（无 API 费用）",
    };
  }

  if (cfg.protocol === "gemini") {
    const spec = findGeminiModelSpec(cfg.model);
    if (spec) {
      const usd =
        (inputTokens / 1_000_000) * spec.inputPerMillionUsd +
        (outputTokens / 1_000_000) * spec.outputPerMillionUsd;
      return {
        imageCount,
        videoCount,
        totalVideoSecs,
        usesGeminiNativeVideo,
        inputTokens,
        outputTokens,
        totalTokens,
        savedVideoTokensVsHigh,
        estimatedUsd: usd,
        estimatedCny: usd * USD_TO_CNY_REF,
        isFreeLocal: false,
        pricingLabel: `${spec.label} 官方参考价（输入 $${spec.inputPerMillionUsd}/M · 输出 $${spec.outputPerMillionUsd}/M）`,
      };
    }
  }

  return {
    imageCount,
    videoCount,
    totalVideoSecs,
    usesGeminiNativeVideo,
    inputTokens,
    outputTokens,
    totalTokens,
    savedVideoTokensVsHigh,
    estimatedUsd: null,
    estimatedCny: null,
    isFreeLocal: false,
    pricingLabel: "自定义 / OpenAI 兼容接口（费用以对应平台单价为准）",
  };
}
