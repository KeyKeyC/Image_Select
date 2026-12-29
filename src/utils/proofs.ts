import type { MediaItem } from "../types";

export type ProofScope = "selected" | "kept" | "filtered";
export type ProofFormat = "album" | "sheet";
export interface ProofStyle {
  title: string;
  watermark: string;
  dark: boolean;
  names: boolean;
  columns: 3 | 4 | 5;
  quota: number;
  format: ProofFormat;
}
export interface ProofIndexEntry { key: string; pair: string | null }
export interface ProofInput { code: string | null; values: string[] }
export type ProofIssue = "重名" | "未找到" | "筛选外" | "编号无效" | "文件已变更";
export interface ProofHit { item: MediaItem; value: string; position?: number }
export interface ProofResult {
  matched: ProofHit[];
  issues: { value: string; reason: ProofIssue }[];
  duplicates: number;
}

export const MAX_INPUT = 512 * 1024;
export const MAX_ALBUM = 300;
export const MAX_SHEETS = 1000;

export function proofItems(items: MediaItem[], selected: string[], scope: ProofScope) {
  const selectedIds = new Set(selected);
  const range = items.filter(i => scope === "selected" ? selectedIds.has(i.id) :
    scope === "kept" ? i.status === "keep" : true);
  const photos = range.filter(i => i.media_type === "image");
  return { photos, videos: range.length - photos.length, rejected: photos.filter(i => i.status === "reject").length };
}

export function fileName(item: MediaItem) {
  return (item.jpg_path || item.raw_path || item.video_path || item.base_name).split(/[/\\]/).pop() || item.base_name;
}

export function quotedNames(items: MediaItem[]) {
  return items.map(item => {
    const name = fileName(item);
    return /^IS-/i.test(name) || /["\n\r\t,;，；、]/.test(name) ? '"' + name.replace(/"/g, '""') + '"' : name;
  }).join("\n");
}

// Names with spaces are a single value. Quoted fields also preserve delimiters.
function splitNames(text: string) {
  const values: string[] = [];
  let value = "", quoted = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === '"') {
      if (quoted && text[i + 1] === '"') { value += '"'; i++; }
      else quoted = !quoted;
    } else if (!quoted && /[\n\r\t,;，；、]/.test(ch)) {
      if (value.trim()) values.push(value.trim());
      value = "";
    } else value += ch;
  }
  if (quoted) throw new Error("文件名引号未闭合，请检查清单。");
  if (value.trim()) values.push(value.trim());
  return values;
}

export function parseProofInput(text: string): ProofInput {
  if (text.length > MAX_INPUT) throw new Error("清单过长，请分批导入。");
  const normalized = text.trim();
  // A camera or project may itself use an IS- prefix. Keep a filename with
  // spaces and an extension intact even when its first word looks like a code.
  const firstField = normalized.split(/[\n\r\t,;，；、]/, 1)[0];
  const looksLikeName = /\.[^./\\\s]+$/.test(firstField.trim());
  const receipt = looksLikeName ? null : normalized.match(/^IS-([0-9a-f]{10})(?=[\s,，;；:：、]|$)/i);
  let values: string[];
  if (receipt) {
    values = normalized.slice(receipt[0].length).split(/[\s,，;；:：、]+/).filter(Boolean);
    if (values.some(value => /^IS-/i.test(value))) throw new Error("请一次只导入一个册号的回单。");
  } else {
    if (!looksLikeName && /^IS-[^\s.,，;；:：、/\\]+[\s,，;；:：、]+#?\d+(?=$|[\s,，;；:：、])/i.test(normalized)) {
      throw new Error("册号格式错误，请核对 IS- 后的 10 位字符。");
    }
    values = splitNames(normalized);
    if (values.some(v => /^#?\d+(?:\s+#?\d+)*$/.test(v))) {
      throw new Error("按照片编号匹配需要册号。纯数字文件名请带扩展名，例如 0001.JPG。");
    }
  }
  if (!values.length) throw new Error("请填入回单中的照片编号或一份文件名清单。");
  if (values.length > 10_000) throw new Error("一次最多核对 10,000 项，请分批导入。");
  return { code: receipt?.[1].toUpperCase() ?? null, values };
}

const pathKey = (s: string) => s.replace(/\\/g,"/").normalize("NFC").toLowerCase();
const leaf = (s: string) => s.slice(s.lastIndexOf("/") + 1);
const stem = (s: string) => s.replace(/\.[^.\/]+$/, "");
type Candidate = { item: MediaItem; path: string };
const ambiguous = Symbol("ambiguous");
type Candidates = Map<string, Candidate[]>;
function insert(map: Candidates, key: string, item: MediaItem, path: string) {
  let entries = map.get(key);
  if (!entries) { entries = []; map.set(key, entries); }
  entries.push({ item, path });
}

function unique(map: Candidates, value: string) {
  const entries = map.get(leaf(value));
  let match: MediaItem | undefined;
  if (entries) for (const {item,path} of entries) {
    if (path !== value && (value.startsWith("/") || !path.endsWith("/" + value))) continue;
    if (match && match.id !== item.id) return ambiguous;
    match = item;
  }
  return match;
}

// Resolve names across the *whole* open library before applying the visible filter.
// A hidden file from another card still makes an unqualified name ambiguous.
export function resolveProof(
  input: ProofInput, library: MediaItem[], visible: MediaItem[], index?: ProofIndexEntry[]
): ProofResult {
  const keys = new Map<string, MediaItem | typeof ambiguous>();
  const full: Candidates = new Map();
  const stems: Candidates = new Map();
  if (input.code && !index) throw new Error("找不到该册的本机编号记录。");
  for (const item of library) {
    if (input.code) {
      const key = item.source_key;
      if (key) {
        const aliases = key.length === 32 ? [key, key.slice(0, 16)] : [key];
        for (const alias of aliases) keys.set(alias, keys.has(alias) ? ambiguous : item);
      }
      continue;
    }
    for (const src of [item.jpg_path, item.raw_path, item.video_path]) {
      if (!src) continue;
      const path = pathKey(src);
      insert(full, leaf(path), item, path);
      insert(stems, leaf(stem(path)), item, stem(path));
    }
  }

  const result: ProofResult = { matched: [], issues: [], duplicates: 0 };
  const shown = new Set(visible.map(item => item.id));
  const matchedIds = new Set<string>();
  for (const value of input.values) {
    let found: MediaItem | typeof ambiguous | undefined;
    let position: number | undefined;
    let reason: ProofIssue | undefined;
    if (input.code && index) {
      position = /^#?[0-9]{1,6}$/.test(value) ? Number(value.replace(/^#/, "")) : 0;
      const record = index[position - 1];
      if (!record) reason = "编号无效";
      else {
        found = keys.get(record.key);
        if (found && found !== ambiguous) {
          const pair = found.pair_key ?? null;
          const legacy = record.pair?.length === 16 && pair?.length === 32 && pair.startsWith(record.pair);
          if ((!legacy && pair !== record.pair) || Boolean(found.jpg_path && found.raw_path) !== Boolean(record.pair)) {
            reason = "文件已变更";
          }
        }
      }
    } else {
      const key = pathKey(value);
      found = unique(full, key) ?? unique(stems, key);
      // Clients often receive rendered JPEGs of RAW-only captures.
      if (!found && /\.jpe?g$/.test(key)) {
        const raw = unique(stems, stem(key));
        if (raw === ambiguous || (raw && raw.raw_path && !raw.jpg_path)) found = raw;
      }
    }
    if (reason || !found || found === ambiguous) {
      result.issues.push({ value, reason: reason ?? (found === ambiguous ? "重名" : "未找到") });
    } else if (!shown.has(found.id)) {
      result.issues.push({ value, reason: "筛选外" });
    } else if (matchedIds.has(found.id)) {
      result.duplicates++;
    } else {
      matchedIds.add(found.id);
      result.matched.push({ item: found, value, position });
    }
  }
  return result;
}
