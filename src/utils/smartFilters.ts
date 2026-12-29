import type { ColorLabel, MediaItem, MediaTypeFilter, StatusFilter } from "../types";
import { captureDay } from "./captureTime.ts";
import { filterItemsWithFtsResult } from "./appLogic.ts";

export const FIELD_LABELS = {
  status: "审图状态", rating: "星级", color: "色标", kind: "文件类型",
  name: "文件名", folder: "所在目录", tag: "标签", description: "描述",
  camera: "相机", lens: "镜头 / 焦距", date: "拍摄日期", size: "大小 (MiB)",
};
export type Field = keyof typeof FIELD_LABELS;
export const OP_LABELS = {
  is: "是", contains: "包含", gte: "大于等于", lte: "小于等于", empty: "为空",
};
export type Operator = keyof typeof OP_LABELS;
export const MATCH_MODES = { all: "全部满足", any: "任一满足", none: "全部不满足" };
export interface Rule { field: Field; op: Operator; value: string }
export interface SmartFilter { mode: keyof typeof MATCH_MODES; rules: Rule[] }
export interface Preset extends SmartFilter { name: string }

export const MAX_RULES = 12;
export const MAX_PRESETS = 50;
export const PRESET_KEY = "image_select_smart_filters_v1";
export const CHOICES: Partial<Record<Field, Record<string, string>>> = {
  status: { pending: "待审", keep: "保留", reject: "去除" },
  color: { unlabeled: "无色标", red: "红色", yellow: "黄色", green: "绿色", blue: "蓝色", purple: "紫色" },
  kind: { image: "所有照片", video: "视频", pair: "照片 + RAW 配对", raw: "有 RAW", rawOnly: "仅 RAW", noRaw: "无 RAW 的照片" },
  rating: { 0: "未评级", 1: "1 星", 2: "2 星", 3: "3 星", 4: "4 星", 5: "5 星" },
};
export const EXAMPLES: Preset[] = [
  { name: "高星保留", mode: "all", rules: [
    { field: "status", op: "is", value: "keep" }, { field: "rating", op: "gte", value: "4" },
  ] },
  { name: "仅 RAW", mode: "all", rules: [{ field: "kind", op: "is", value: "rawOnly" }] },
  { name: "待审配对", mode: "all", rules: [
    { field: "kind", op: "is", value: "pair" }, { field: "status", op: "is", value: "pending" },
  ] },
  { name: "缺标签或描述", mode: "any", rules: [
    { field: "tag", op: "empty", value: "" }, { field: "description", op: "empty", value: "" },
  ] },
];

export function operatorsFor(field: Field): Operator[] {
  if (field === "date") return ["is", "gte", "lte", "empty"];
  if (field === "rating") return ["gte", "lte", "is"];
  if (field === "size") return ["gte", "lte"];
  if (CHOICES[field]) return ["is"];
  return ["contains", "is", "empty"];
}

export function initialRule(field: Field): Rule {
  const choices = CHOICES[field];
  const value = field === "rating" ? "3" : choices ? Object.keys(choices)[0] : "";
  return { field, op: operatorsFor(field)[0], value };
}

const owns = (obj: object, key: unknown) =>
  typeof key === "string" && Object.prototype.hasOwnProperty.call(obj, key);

export function validRule(rule: Rule) {
  if (!rule || !owns(FIELD_LABELS, rule.field) || !operatorsFor(rule.field).includes(rule.op) ||
    typeof rule.value !== "string" || rule.value.length > 180) return false;
  if (rule.op === "empty") return rule.value === "";
  const value = rule.value.trim();
  if (!value) return false;
  if (rule.field === "date") return /^\d{4}-\d{2}-\d{2}$/.test(value) && captureDay(value) === value;
  if (rule.field === "size") return /^(?:\d+(?:\.\d+)?|\.\d+)$/.test(value) && Number(value) * 1048576 <= Number.MAX_SAFE_INTEGER;
  const choices = CHOICES[rule.field];
  return !choices || owns(choices, rule.value);
}

export function validFilter(filter: SmartFilter): boolean {
  return !!filter && owns(MATCH_MODES, filter.mode) && Array.isArray(filter.rules) &&
    filter.rules.length > 0 && filter.rules.length <= MAX_RULES && filter.rules.every(validRule);
}

export function parsePresets(raw: string | null): Preset[] {
  if (raw === null) return [];
  const data: Preset[] = JSON.parse(raw);
  const seen = new Set<string>();
  if (!Array.isArray(data) || data.length > MAX_PRESETS || !data.every(p => {
    if (!validFilter(p) || typeof p.name !== "string" || !p.name.trim() || p.name !== p.name.trim() ||
        p.name.length > 32 || seen.has(p.name)) return false;
    seen.add(p.name);
    return true;
  })) throw new Error("组合筛选方案数据异常");
  return data.map(({ name, mode, rules }) => ({ name, mode, rules: rules.map(({ field, op, value }) => ({ field, op, value })) }));
}

type Predicate = (item: MediaItem) => boolean;
function rulePredicate({ field, op, value }: Rule): Predicate {
  const term = value.trim().toLowerCase();
  const amount = Number(term) * (field === "size" ? 1048576 : 1);
  function compare<T extends number | string>(a: T, b: T) {
    return op === "gte" ? a >= b : op === "lte" ? a <= b : a === b;
  }
  const matches = (raw?: string | null) => {
    const text = raw?.trim().toLowerCase() ?? "";
    return op === "empty" ? !text : op === "contains" ? text.includes(term) : text === term;
  };
  switch (field) {
    case "status": return item => item.status === value;
    case "color": return item => (item.color_label || "unlabeled") === value;
    case "rating": return item => compare(item.rating ?? 0, amount);
    case "size": return item => Number.isFinite(item.file_size) && compare(item.file_size, amount);
    case "date": return item => {
      const day = captureDay(item.date_taken);
      return op === "empty" ? !day : !!day && compare(day, term);
    };
    case "kind": return item => {
      if (value === "video" || value === "image") return item.media_type === value;
      if (item.media_type !== "image") return false;
      if (value === "noRaw") return !item.raw_path;
      return !!item.raw_path && (value === "raw" || (value === "pair" ? !!item.jpg_path : !item.jpg_path));
    };
    case "tag": return item => op === "empty" ? !item.tags.some(t => t.trim()) : item.tags.some(matches);
    case "name": return item => {
      const names = [item.jpg_path, item.raw_path, item.video_path].filter(Boolean).map(p => p!.split(/[\\/]/).pop());
      return op === "empty" ? !item.base_name && !names.length : matches(item.base_name) || names.some(matches);
    };
    case "description": return item => matches(item.description);
    case "folder": return item => matches(item.dir_path);
    case "camera": return item => matches(item.camera);
    case "lens": return item => matches(item.lens?.trim() || item.focal_length);
  }
}

export function compileFilter(filter: SmartFilter): Predicate {
  if (!validFilter(filter)) throw new Error("请补全筛选条件");
  const rules = filter.rules.map(rulePredicate);
  return filter.mode === "all" ? item => rules.every(test => test(item)) :
    filter.mode === "any" ? item => rules.some(test => test(item)) :
      item => !rules.some(test => test(item));
}

export function describeFilter(filter: SmartFilter) {
  return MATCH_MODES[filter.mode] + " · " + filter.rules.map(({ field, op, value }) =>
    FIELD_LABELS[field] + OP_LABELS[op] + (CHOICES[field]?.[value] ?? value.trim())
  ).join("、");
}

interface SidebarFilters {
  typeFilter: MediaTypeFilter;
  statusFilter: StatusFilter;
  tagFilter: string | null;
  ratingFilter: number;
  colorFilter: ColorLabel;
  cameraFilter: string;
  lensFilter: string;
  dateFilter: string;
}

export function baseResults(items: MediaItem[], f: SidebarFilters, search: string,
  ids: Set<string> | null, dirty: boolean, pending: number, failed: boolean) {
  const subset = items.filter(item =>
    (f.typeFilter === "all" || item.media_type === f.typeFilter) &&
    (f.statusFilter === "all" || item.status === f.statusFilter) &&
    (!f.tagFilter || item.tags.includes(f.tagFilter)) &&
    (!f.ratingFilter || (item.rating ?? 0) >= f.ratingFilter) &&
    (!f.colorFilter || item.color_label === f.colorFilter) &&
    (!f.cameraFilter || item.camera?.trim() === f.cameraFilter) &&
    (!f.lensFilter || (item.lens?.trim() || item.focal_length?.trim()) === f.lensFilter) &&
    (!f.dateFilter || captureDay(item.date_taken) === f.dateFilter)
  );
  const query = search.trim().toLowerCase();
  return query ? filterItemsWithFtsResult(subset, query, ids, dirty, pending, failed) : subset;
}

// Resolve the whole request before changing any part of the live view.
export function resolveViewSelection(
  visible: MediaItem[], active: string | null, selected: string[],
  requested: unknown, focus: unknown
) {
  const valid = new Set(visible.map(i => i.id));
  if (requested !== undefined && (!Array.isArray(requested) || requested.some(id => typeof id !== "string"))) {
    throw new Error("selected_ids 需要素材编号数组");
  }
  if (focus !== undefined && typeof focus !== "string") throw new Error("active_id 需要素材编号");
  const target = (focus ?? "").trim();
  if (Array.isArray(requested) || target) {
    const ids = Array.isArray(requested) ? [...new Set<string>(requested.map(id => id.trim()))] : [target];
    if ((target && !valid.has(target)) || ids.some(id => !valid.has(id))) {
      throw new Error("指定素材不存在或不在当前筛选结果中");
    }
    return { active: target || ids[0] || null, ids };
  }
  const ids = selected.filter(id => valid.has(id));
  const next = active && valid.has(active) ? active : ids[0] ?? visible[0]?.id ?? null;
  return { active: next, ids: ids.length || !next ? ids : [next] };
}
