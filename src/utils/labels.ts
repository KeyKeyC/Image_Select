import type { ColorLabel, ExposureBoost } from "../types";

export interface ColorLabelMeta {
  id: Exclude<ColorLabel, "">;
  name: string;
  bgClass: string;
  hex: string;
}

export const COLOR_LABELS: ColorLabelMeta[] = [
  { id: "red", name: "红", bgClass: "bg-rose-500", hex: "#f43f5e" },
  { id: "yellow", name: "黄", bgClass: "bg-amber-400", hex: "#fbbf24" },
  { id: "green", name: "绿", bgClass: "bg-emerald-500", hex: "#10b981" },
  { id: "blue", name: "蓝", bgClass: "bg-sky-500", hex: "#0ea5e9" },
  { id: "purple", name: "紫", bgClass: "bg-violet-500", hex: "#8b5cf6" },
];

export function getColorLabelMeta(color?: string | null): ColorLabelMeta | null {
  if (!color) return null;
  const low = color.toLowerCase();
  return COLOR_LABELS.find((c) => c.id === low) ?? null;
}

export function colorShortcut(key: string, targets: { color_label: ColorLabel }[]): ColorLabel | null {
  if (targets.length === 0 || !/^F[1-5]$/.test(key)) return null;
  const color = COLOR_LABELS[Number(key.slice(1)) - 1].id;
  return targets.every(item => item.color_label === color) ? "" : color;
}

export const EXPOSURE_BOOST_FILTER: Record<ExposureBoost, string | undefined> = {
  0: undefined,
  1: "brightness(1.48)",
  2: "brightness(2.08)",
};
