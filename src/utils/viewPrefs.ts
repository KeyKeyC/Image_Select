import type { FolderViewPrefs, GroupByKey, MediaItem, SortDir, SortKey } from "../types";

export const DEFAULT_FOLDER_VIEW_PREFS: FolderViewPrefs = {
  sortKey: "time",
  sortDir: "asc",
  groupBy: "none",
};

const VIEW_PREFS_STORAGE_KEY = "image_select_folder_view_prefs_v1";
const MAX_STORED_VIEW_PREFS = 300;

export function normalizeScopePath(p: string): string {
  return p.trim().replace(/[\\/]+$/, "").toLowerCase();
}

export function buildViewScopeKey(
  activeProjectId: string | null,
  activePaths: string[],
  subdirFilter: { path: string; exact?: boolean } | null,
): string {
  if (subdirFilter?.path) {
    return `dir:${normalizeScopePath(subdirFilter.path)}${subdirFilter.exact ? ":exact" : ""}`;
  }
  if (activeProjectId) {
    return `project:${activeProjectId}`;
  }
  if (activePaths.length === 1) {
    return `dir:${normalizeScopePath(activePaths[0])}`;
  }
  if (activePaths.length > 1) {
    return `dirs:${activePaths.map(normalizeScopePath).sort().join("|")}`;
  }
  return "global";
}

function isValidSortKey(v: unknown): v is SortKey {
  return (
    v === "time" ||
    v === "name" ||
    v === "modified" ||
    v === "size" ||
    v === "rating" ||
    v === "ext" ||
    v === "status"
  );
}

function isValidSortDir(v: unknown): v is SortDir {
  return v === "asc" || v === "desc";
}

function isValidGroupByKey(v: unknown): v is GroupByKey {
  return (
    v === "none" ||
    v === "ext" ||
    v === "date" ||
    v === "type" ||
    v === "status" ||
    v === "rating" ||
    v === "subdir"
  );
}

export function loadFolderViewPrefs(scopeKey: string): FolderViewPrefs {
  if (!scopeKey) return { ...DEFAULT_FOLDER_VIEW_PREFS };
  try {
    const raw = localStorage.getItem(VIEW_PREFS_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_FOLDER_VIEW_PREFS };
    const parsed = JSON.parse(raw) as Record<string, Partial<FolderViewPrefs> & { updatedAt?: number }>;
    const hit = parsed?.[scopeKey];
    if (!hit) return { ...DEFAULT_FOLDER_VIEW_PREFS };
    return {
      sortKey: isValidSortKey(hit.sortKey) ? hit.sortKey : DEFAULT_FOLDER_VIEW_PREFS.sortKey,
      sortDir: isValidSortDir(hit.sortDir) ? hit.sortDir : DEFAULT_FOLDER_VIEW_PREFS.sortDir,
      groupBy: isValidGroupByKey(hit.groupBy) ? hit.groupBy : DEFAULT_FOLDER_VIEW_PREFS.groupBy,
    };
  } catch {
    return { ...DEFAULT_FOLDER_VIEW_PREFS };
  }
}

export function saveFolderViewPrefs(scopeKey: string, prefs: FolderViewPrefs): void {
  if (!scopeKey) return;
  try {
    const raw = localStorage.getItem(VIEW_PREFS_STORAGE_KEY);
    const parsed: Record<string, FolderViewPrefs & { updatedAt: number }> = raw
      ? (JSON.parse(raw) as Record<string, FolderViewPrefs & { updatedAt: number }>)
      : {};
    parsed[scopeKey] = {
      sortKey: prefs.sortKey,
      sortDir: prefs.sortDir,
      groupBy: prefs.groupBy,
      updatedAt: Date.now(),
    };
    const keys = Object.keys(parsed);
    if (keys.length > MAX_STORED_VIEW_PREFS) {
      keys
        .sort((a, b) => (parsed[a]?.updatedAt ?? 0) - (parsed[b]?.updatedAt ?? 0))
        .slice(0, keys.length - MAX_STORED_VIEW_PREFS)
        .forEach((k) => {
          delete parsed[k];
        });
    }
    localStorage.setItem(VIEW_PREFS_STORAGE_KEY, JSON.stringify(parsed));
  } catch {
    // Ignore storage quota errors
  }
}

export function parseExifDateMs(dateStr?: string | null): number | null {
  if (!dateStr) return null;
  const trimmed = dateStr.trim();
  if (!trimmed) return null;
  // Normalize "YYYY:MM:DD HH:MM:SS" -> "YYYY-MM-DD HH:MM:SS"
  const normalized = trimmed.replace(/^(\d{4}):(\d{2}):(\d{2})/, "$1-$2-$3");
  const ms = Date.parse(normalized);
  if (Number.isFinite(ms) && ms > 0) return ms;
  return null;
}

export function getItemTimestampMs(item: MediaItem): number {
  return parseExifDateMs(item.date_taken) ?? (item.modified_ms || 0);
}

function getFileExt(path: string | null | undefined): string {
  if (!path) return "";
  const slash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const file = slash >= 0 ? path.slice(slash + 1) : path;
  const dot = file.lastIndexOf(".");
  if (dot < 0 || dot === file.length - 1) return "";
  return file.slice(dot + 1).toUpperCase();
}

export function getItemExtInfo(item: MediaItem): { key: string; label: string } {
  if (item.media_type === "video") {
    const ext = getFileExt(item.video_path) || "VID";
    return { key: `VID:${ext}`, label: `.${ext} 视频文件` };
  }
  const jpgExt = getFileExt(item.jpg_path);
  const rawExt = getFileExt(item.raw_path);
  if (jpgExt && rawExt) {
    return {
      key: `PAIR:${jpgExt}+${rawExt}`,
      label: `.${jpgExt} + .${rawExt} 成对底片`,
    };
  }
  if (rawExt) {
    return { key: `RAW:${rawExt}`, label: `.${rawExt} RAW 底片` };
  }
  if (jpgExt) {
    return { key: `IMG:${jpgExt}`, label: `.${jpgExt} 图像文件` };
  }
  return { key: "OTHER", label: "其他文件" };
}

const STATUS_SORT_ORDER: Record<string, number> = {
  keep: 0,
  pending: 1,
  reject: 2,
};

export function sortMediaItems(
  list: MediaItem[],
  sortKey: SortKey,
  sortDir: SortDir,
): MediaItem[] {
  const arr = [...list];
  const dir = sortDir === "asc" ? 1 : -1;

  arr.sort((a, b) => {
    let cmp = 0;
    if (sortKey === "time") {
      cmp = getItemTimestampMs(a) - getItemTimestampMs(b);
    } else if (sortKey === "modified") {
      cmp = (a.modified_ms || 0) - (b.modified_ms || 0);
    } else if (sortKey === "size") {
      cmp = (a.file_size || 0) - (b.file_size || 0);
    } else if (sortKey === "rating") {
      cmp = (a.rating || 0) - (b.rating || 0);
    } else if (sortKey === "ext") {
      cmp = getItemExtInfo(a).label.localeCompare(getItemExtInfo(b).label, "zh-CN");
    } else if (sortKey === "status") {
      cmp = (STATUS_SORT_ORDER[a.status] ?? 9) - (STATUS_SORT_ORDER[b.status] ?? 9);
    } else {
      cmp = a.base_name.localeCompare(b.base_name, undefined, {
        numeric: true,
        sensitivity: "base",
      });
    }

    if (cmp !== 0) return cmp * dir;

    const nameCmp = a.base_name.localeCompare(b.base_name, undefined, {
      numeric: true,
      sensitivity: "base",
    });
    if (nameCmp !== 0) return nameCmp * dir;
    return a.id.localeCompare(b.id);
  });

  return arr;
}

export interface GridGroupSection<T extends { item: MediaItem }> {
  key: string;
  label: string;
  entries: T[];
  itemIds: string[];
}

function formatDateDay(ms: number): string {
  if (!ms || !Number.isFinite(ms)) return "未知拍摄日期";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "未知拍摄日期";
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function getSubdirLabel(item: MediaItem): { key: string; label: string } {
  const dirNorm = normalizeScopePath(item.dir_path || "");
  const rootNorm = normalizeScopePath(item.root_dir || "");
  if (!dirNorm || dirNorm === rootNorm) {
    const slash = Math.max(item.dir_path.lastIndexOf("/"), item.dir_path.lastIndexOf("\\"));
    const rootName = slash >= 0 ? item.dir_path.slice(slash + 1) : item.dir_path;
    return { key: `root:${dirNorm}`, label: rootName ? `${rootName} (根目录)` : "当前根目录" };
  }
  const cleanDir = item.dir_path.replace(/[\\/]+$/, "");
  const cleanRoot = (item.root_dir || "").replace(/[\\/]+$/, "");
  if (cleanRoot && dirNorm.startsWith(rootNorm)) {
    const rel = cleanDir.slice(cleanRoot.length).replace(/^[\\/]+/, "").replace(/\\/g, "/");
    if (rel) return { key: `dir:${dirNorm}`, label: rel };
  }
  const slash = Math.max(cleanDir.lastIndexOf("/"), cleanDir.lastIndexOf("\\"));
  return {
    key: `dir:${dirNorm}`,
    label: slash >= 0 ? cleanDir.slice(slash + 1) : cleanDir,
  };
}

function getGroupMeta(
  item: MediaItem,
  groupBy: GroupByKey,
): { key: string; label: string; sortRank: number | string } {
  switch (groupBy) {
    case "ext": {
      const info = getItemExtInfo(item);
      return { key: info.key, label: info.label, sortRank: info.label };
    }
    case "date": {
      const ms = getItemTimestampMs(item);
      const day = formatDateDay(ms);
      return {
        key: `date:${day}`,
        label: day,
        sortRank: day === "未知拍摄日期" ? "0000-00-00" : day,
      };
    }
    case "type": {
      if (item.media_type === "video") {
        return { key: "type:video", label: "视频片段", sortRank: 3 };
      }
      if (item.jpg_path && item.raw_path) {
        return { key: "type:pair", label: "JPG + RAW 成对", sortRank: 0 };
      }
      if (item.raw_path) {
        return { key: "type:raw", label: "仅 RAW 底片", sortRank: 1 };
      }
      return { key: "type:jpg", label: "仅 JPEG / 照片", sortRank: 2 };
    }
    case "status": {
      if (item.status === "keep") {
        return { key: "status:keep", label: "已保留", sortRank: 0 };
      }
      if (item.status === "pending") {
        return { key: "status:pending", label: "待审核", sortRank: 1 };
      }
      return { key: "status:reject", label: "已去除", sortRank: 2 };
    }
    case "rating": {
      const r = Math.max(0, Math.min(5, Math.round(item.rating || 0)));
      if (r === 0) {
        return { key: "rating:0", label: "未评分", sortRank: 99 };
      }
      return {
        key: `rating:${r}`,
        label: `${"★".repeat(r)} ${r} 星`,
        sortRank: 10 - r,
      };
    }
    case "subdir": {
      const sub = getSubdirLabel(item);
      return { key: sub.key, label: sub.label, sortRank: sub.label };
    }
    default:
      return { key: "all", label: "全部", sortRank: 0 };
  }
}

export function groupGridEntries<T extends { item: MediaItem }>(
  entries: T[],
  groupBy: GroupByKey,
  sortDir: SortDir = "asc",
): GridGroupSection<T>[] {
  if (groupBy === "none" || entries.length === 0) {
    return [
      {
        key: "all",
        label: "",
        entries,
        itemIds: entries.map((e) => e.item.id),
      },
    ];
  }

  const map = new Map<
    string,
    { key: string; label: string; sortRank: number | string; entries: T[] }
  >();

  for (const entry of entries) {
    const meta = getGroupMeta(entry.item, groupBy);
    let bucket = map.get(meta.key);
    if (!bucket) {
      bucket = {
        key: meta.key,
        label: meta.label,
        sortRank: meta.sortRank,
        entries: [],
      };
      map.set(meta.key, bucket);
    }
    bucket.entries.push(entry);
  }

  const groups = Array.from(map.values());
  const dir = sortDir === "desc" ? -1 : 1;

  groups.sort((a, b) => {
    if (typeof a.sortRank === "number" && typeof b.sortRank === "number") {
      // Fixed logical groups (status/type/rating) ignore sortDir inversion unless subdir/date/ext
      return a.sortRank - b.sortRank;
    }
    const strCmp = String(a.sortRank).localeCompare(String(b.sortRank), undefined, {
      numeric: true,
      sensitivity: "base",
    });
    return groupBy === "date" || groupBy === "ext" || groupBy === "subdir"
      ? strCmp * dir
      : strCmp;
  });

  return groups.map((g) => ({
    key: g.key,
    label: g.label,
    entries: g.entries,
    itemIds: g.entries.map((e) => e.item.id),
  }));
}

export const SORT_KEY_LABELS: Record<SortKey, string> = {
  time: "拍摄时间",
  name: "文件名",
  modified: "修改时间",
  size: "文件大小",
  rating: "星级评分",
  ext: "文件后缀",
  status: "审核状态",
};

export const GROUP_BY_LABELS: Record<GroupByKey, string> = {
  none: "不分组",
  ext: "按后缀/格式",
  date: "按拍摄日期",
  type: "按媒体类型",
  status: "按审核状态",
  rating: "按星级评分",
  subdir: "按所属目录",
};
