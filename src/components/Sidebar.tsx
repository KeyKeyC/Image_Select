import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Film,
  Folder,
  FolderKanban,
  FolderOpen,
  FolderPlus,
  FolderSearch,
  HardDrive,
  History,
  Image as ImageIcon,
  Layers,
  Pencil,
  Plus,
  Tag,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import type {
  ActiveSubdirNode,
  CacheStats,
  ColorLabel,
  HistoryEntry,
  MediaTypeFilter,
  Project,
  StatusFilter,
  SubdirEntry,
  SubdirFilter,
} from "../types";
import { COLOR_LABELS } from "../utils/labels";
import { HorizontalSectionResizer } from "./ResizeHandle";

const SB_PROJECTS_H_KEY = "image_select_sb_projects_h";
const SB_HISTORY_H_KEY = "image_select_sb_history_h";
const SB_SUBDIRS_H_KEY = "image_select_sb_subdirs_h";
const SB_TAGS_H_KEY = "image_select_sb_tags_h";

function readSavedPx(key: string, fallback: number, min: number, max: number): number {
  try {
    const val = Number(localStorage.getItem(key));
    if (Number.isFinite(val) && val >= min && val <= max) return val;
  } catch {}
  return fallback;
}

function clampPx(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, Math.round(v)));
}

interface SidebarProps {
  typeFilter: MediaTypeFilter;
  setTypeFilter: (v: MediaTypeFilter) => void;
  statusFilter: StatusFilter;
  setStatusFilter: (v: StatusFilter) => void;
  tagFilter: string | null;
  setTagFilter: (t: string | null) => void;
  ratingFilter: number;
  setRatingFilter: (r: number) => void;
  colorFilter: ColorLabel;
  setColorFilter: (c: ColorLabel) => void;
  cameraFilter: string;
  setCameraFilter: (v: string) => void;
  lensFilter: string;
  setLensFilter: (v: string) => void;
  dateFilter: string;
  setDateFilter: (v: string) => void;
  cameraOptions: string[];
  lensOptions: string[];
  dateOptions: string[];
  onResetFilters: () => void;
  onTrashRejected: () => void;
  stats: {
    total: number;
    images: number;
    videos: number;
    pending: number;
    keep: number;
    reject: number;
  };
  allTags: { name: string; count: number }[];
  cacheStats: CacheStats | null;
  onClearCache: () => void;

  activePaths: string[];
  activeProjectId: string | null;
  projects: Project[];
  history: HistoryEntry[];
  onOpenFolder: (path: string) => void;
  onOpenProject: (projectId: string) => void;
  onOpenProjectSubdir?: (projectId: string, subdirPath: string) => void;
  subdirFilter?: SubdirFilter | null;
  onSelectSubdirFilter?: (filter: SubdirFilter | null) => void;
  projectSubdirsMap?: Record<string, SubdirEntry[]>;
  liveSubdirStatsMap?: Record<
    string,
    { total: number; reviewed: number; kept: number; direct: number }
  >;
  activeSubdirs?: ActiveSubdirNode[];
  allItemsCount?: number;
  onCreateProject: (name: string) => void;
  onUpdateProjectMeta: (projectId: string, name: string, note: string) => void;
  onDeleteProject: (projectId: string) => void;
  onAddFolderToProject: (projectId: string, path?: string) => void;
  onUpdateProjectFolderNote: (projectId: string, folderPath: string, note: string) => void;
  onRemoveFolderFromProject: (projectId: string, folderPath: string) => void;
  onUpdateHistoryNote: (path: string, note: string) => void;
  onRemoveHistoryEntry: (path: string) => void;
  missingPaths?: Set<string>;
  onRelocateFolder?: (path: string, projectId?: string | null) => void;
  width?: number;
}

function formatMb(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function normPath(p: string): string {
  return p.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
}

function folderBaseName(p: string): string {
  const cleaned = p.replace(/[\\/]+$/, "");
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

function makeSubdirScopeKey<
  T extends { path: string; depth: number; exact?: boolean; rel_path?: string }
>(node: T, rootIndex: number): string {
  return `r${rootIndex}::${normPath(node.path)}::${node.rel_path ?? ""}::d${node.depth}::${
    node.exact ? "exact" : "sub"
  }`;
}

function getSubdirParentCollapseKeys<
  T extends { path: string; depth: number; exact?: boolean; rel_path?: string }
>(items: T[], keyPrefix: string): string[] {
  const keys: string[] = [];
  let rootIndex = 0;
  for (let i = 0; i < items.length; i++) {
    const node = items[i];
    if (i > 0 && node.depth === 1 && node.rel_path === "." && !node.exact) {
      rootIndex += 1;
    }
    const next = items[i + 1];
    if (!node.exact && next && next.depth > node.depth) {
      keys.push(`${keyPrefix}::${makeSubdirScopeKey(node, rootIndex)}`);
    }
  }
  return keys;
}

function filterVisibleSubdirNodes<
  T extends { path: string; depth: number; exact?: boolean; rel_path?: string }
>(
  items: T[],
  collapsedMap: Record<string, boolean>,
  keyPrefix: string
): Array<{
  node: T;
  reactKey: string;
  collapseKey: string;
  hasChildren: boolean;
  isCollapsed: boolean;
}> {
  const out: Array<{
    node: T;
    reactKey: string;
    collapseKey: string;
    hasChildren: boolean;
    isCollapsed: boolean;
  }> = [];
  let hiddenUnderDepth: number | null = null;
  let rootIndex = 0;
  for (let i = 0; i < items.length; i++) {
    const node = items[i];
    if (i > 0 && node.depth === 1 && node.rel_path === "." && !node.exact) {
      rootIndex += 1;
    }
    if (hiddenUnderDepth !== null) {
      if (node.depth > hiddenUnderDepth) {
        continue;
      }
      hiddenUnderDepth = null;
    }
    const next = items[i + 1];
    const hasChildren = Boolean(!node.exact && next && next.depth > node.depth);
    const reactKey = makeSubdirScopeKey(node, rootIndex);
    const collapseKey = `${keyPrefix}::${reactKey}`;
    const isCollapsed = hasChildren && Boolean(collapsedMap[collapseKey]);
    if (isCollapsed) {
      hiddenUnderDepth = node.depth;
    }
    out.push({ node, reactKey, collapseKey, hasChildren, isCollapsed });
  }
  return out;
}

export function Sidebar({
  typeFilter,
  setTypeFilter,
  statusFilter,
  setStatusFilter,
  tagFilter,
  setTagFilter,
  ratingFilter,
  setRatingFilter,
  colorFilter,
  setColorFilter,
  cameraFilter,
  setCameraFilter,
  lensFilter,
  setLensFilter,
  dateFilter,
  setDateFilter,
  cameraOptions,
  lensOptions,
  dateOptions,
  onResetFilters,
  onTrashRejected,
  stats,
  allTags,
  cacheStats,
  onClearCache,
  activePaths,
  activeProjectId,
  projects,
  history,
  onOpenFolder,
  onOpenProject,
  onOpenProjectSubdir,
  subdirFilter,
  onSelectSubdirFilter,
  projectSubdirsMap,
  liveSubdirStatsMap,
  activeSubdirs,
  allItemsCount,
  onCreateProject,
  onUpdateProjectMeta,
  onDeleteProject,
  onAddFolderToProject,
  onUpdateProjectFolderNote,
  onRemoveFolderFromProject,
  onUpdateHistoryNote,
  onRemoveHistoryEntry,
  missingPaths,
  onRelocateFolder,
  width = 296,
}: SidebarProps) {
  const [projectsExpanded, setProjectsExpanded] = useState(true);
  const [historyExpanded, setHistoryExpanded] = useState(true);
  const [subdirsExpanded, setSubdirsExpanded] = useState(true);
  const [expandedProjectIds, setExpandedProjectIds] = useState<Record<string, boolean>>({});
  const [expandedProjFolderKeys, setExpandedProjFolderKeys] = useState<Record<string, boolean>>({});
  const [collapsedSubdirKeys, setCollapsedSubdirKeys] = useState<Record<string, boolean>>({});

  const [projectsHeight, setProjectsHeight] = useState<number>(() =>
    readSavedPx(SB_PROJECTS_H_KEY, 320, 88, 680)
  );
  const [historyHeight, setHistoryHeight] = useState<number>(() =>
    readSavedPx(SB_HISTORY_H_KEY, 180, 72, 520)
  );
  const [subdirsHeight, setSubdirsHeight] = useState<number>(() =>
    readSavedPx(SB_SUBDIRS_H_KEY, 220, 84, 560)
  );
  const [tagsHeight, setTagsHeight] = useState<number>(() =>
    readSavedPx(SB_TAGS_H_KEY, 180, 68, 420)
  );

  const projectsListRef = useRef<HTMLDivElement | null>(null);
  const historyListRef = useRef<HTMLDivElement | null>(null);
  const subdirsListRef = useRef<HTMLDivElement | null>(null);
  const tagsListRef = useRef<HTMLDivElement | null>(null);

  const dragStartProjectsH = useRef<number>(projectsHeight);
  const dragStartProjectsCollapsed = useRef<boolean>(false);
  const dragStartHistoryH = useRef<number>(historyHeight);
  const dragStartHistoryCollapsed = useRef<boolean>(false);
  const dragStartSubdirsH = useRef<number>(subdirsHeight);
  const dragStartSubdirsCollapsed = useRef<boolean>(false);
  const dragStartTagsH = useRef<number>(tagsHeight);

  useEffect(() => {
    try {
      localStorage.setItem(SB_PROJECTS_H_KEY, String(projectsHeight));
    } catch {}
  }, [projectsHeight]);
  useEffect(() => {
    try {
      localStorage.setItem(SB_HISTORY_H_KEY, String(historyHeight));
    } catch {}
  }, [historyHeight]);
  useEffect(() => {
    try {
      localStorage.setItem(SB_SUBDIRS_H_KEY, String(subdirsHeight));
    } catch {}
  }, [subdirsHeight]);
  useEffect(() => {
    try {
      localStorage.setItem(SB_TAGS_H_KEY, String(tagsHeight));
    } catch {}
  }, [tagsHeight]);

  const maxIndent = Math.max(36, Math.floor(width * 0.24));

  const toggleSubdirCollapse = (key: string) => {
    setCollapsedSubdirKeys((prev) => ({
      ...prev,
      [key]: !prev[key],
    }));
  };

  // Create project inline input
  const [creatingProject, setCreatingProject] = useState(false);
  const [newProjectName, setNewProjectName] = useState("");

  // Edit project inline state
  const [editingProjectId, setEditingProjectId] = useState<string | null>(null);
  const [editProjectName, setEditProjectName] = useState("");
  const [editProjectNote, setEditProjectNote] = useState("");

  // Edit project folder note inline state: key = `${projectId}::${normPath}`
  const [editingFolderKey, setEditingFolderKey] = useState<string | null>(null);
  const [editFolderNote, setEditFolderNote] = useState("");

  // Edit history folder note inline state
  const [editingHistoryPath, setEditingHistoryPath] = useState<string | null>(null);
  const [editHistoryNote, setEditHistoryNote] = useState("");

  // Assign history folder to project picker
  const [assigningHistoryPath, setAssigningHistoryPath] = useState<string | null>(null);

  const historyMap = useMemo(() => {
    const map = new Map<string, HistoryEntry>();
    for (const h of history) {
      map.set(normPath(h.path), h);
    }
    return map;
  }, [history]);

  const activeSingleNorm =
    !activeProjectId && activePaths.length === 1 ? normPath(activePaths[0]) : null;

  const toggleProjectExpand = (id: string) => {
    setExpandedProjectIds((prev) => ({
      ...prev,
      [id]: !prev[id],
    }));
  };

  const isProjectExpanded = (id: string) => Boolean(expandedProjectIds[id]);

  const handleCreateSubmit = () => {
    const trimmed = newProjectName.trim();
    if (!trimmed) return;
    onCreateProject(trimmed);
    setNewProjectName("");
    setCreatingProject(false);
    setProjectsExpanded(true);
  };

  const navBtn = (
    active: boolean,
    onClick: () => void,
    icon: React.ReactNode,
    label: string,
    count: number
  ) => (
    <button
      type="button"
      onClick={onClick}
      style={
        active
          ? {
              boxShadow:
                "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border), var(--cds-panel-shadow)",
            }
          : undefined
      }
      className={`cds-btn-squish w-full h-9 px-3 rounded-xl flex items-center justify-between text-[13.5px] cursor-pointer ${
        active
          ? "bg-[var(--cds-surface-2)] text-[var(--cds-text-primary)] font-medium"
          : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)] hover:text-[var(--cds-text-primary)]"
      }`}
    >
      <span className="flex items-center gap-2.5 truncate">
        {icon}
        <span className="truncate">{label}</span>
      </span>
      <span className="font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)]">
        {count}
      </span>
    </button>
  );

  return (
    <aside
      data-cds="Aside"
      data-tour="sidebar"
      style={{
        width: `${width}px`,
        borderRightWidth: "var(--cds-ring-hairline)",
      }}
      className="cds-scroll-fade-y bg-surface-1 shrink-0 min-w-0 h-full border-r border-[var(--cds-border)] py-4 px-3 flex flex-col gap-3.5 overflow-y-auto overflow-x-hidden"
    >
      {/* Projects Section */}
      <div className="space-y-1.5">
        <div className="px-1.5 flex items-center justify-between">
          <button
            type="button"
            onClick={() => setProjectsExpanded((v) => !v)}
            className="flex items-center gap-1 min-h-[26px] text-[12px] font-semibold text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] tracking-wide cursor-pointer"
          >
            {projectsExpanded ? (
              <ChevronDown className="w-3.5 h-3.5" />
            ) : (
              <ChevronRight className="w-3.5 h-3.5" />
            )}
            <span>项目</span>
            {projects.length > 0 && (
              <span className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">({projects.length})</span>
            )}
          </button>
          <button
            type="button"
            onClick={() => {
              setProjectsExpanded(true);
              setCreatingProject((v) => !v);
              setNewProjectName("");
            }}
            className="cds-btn-squish h-7 px-2.5 rounded-lg flex items-center gap-1 text-[12.5px] font-medium text-[var(--cds-text-accent)] hover:bg-[var(--cds-accent-subtle)] cursor-pointer"
            title="新建项目"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>新建</span>
          </button>
        </div>

        {creatingProject && (
          <div
            data-cds="Card"
            style={{ borderWidth: "var(--cds-ring-hairline)" }}
            className="mx-1 p-2 rounded-xl bg-surface-2 border border-[var(--cds-border-accent)] space-y-2"
          >
            <input
              type="text"
              autoFocus
              value={newProjectName}
              onChange={(e) => setNewProjectName(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") handleCreateSubmit();
                if (e.key === "Escape") {
                  setCreatingProject(false);
                  setNewProjectName("");
                }
              }}
              placeholder="输入项目名称，回车创建"
              className="w-full h-8 px-2.5 rounded-lg bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] focus:outline-none border border-[var(--cds-border)] focus:border-[var(--cds-fill-accent)]"
            />
            <div className="flex items-center justify-end gap-1.5">
              <button
                type="button"
                onClick={() => {
                  setCreatingProject(false);
                  setNewProjectName("");
                }}
                className="h-7 px-2.5 rounded-md text-[12px] text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                onClick={handleCreateSubmit}
                disabled={!newProjectName.trim()}
                className="cds-btn-squish h-7 px-2.5 rounded-md text-[12px] font-medium bg-[var(--cds-fill-primary)] text-[var(--cds-on-primary)] hover:bg-[var(--cds-fill-primary-hover)] disabled:opacity-40 cursor-pointer"
              >
                创建
              </button>
            </div>
          </div>
        )}

        {projectsExpanded && (
          <div
            ref={projectsListRef}
            style={{ maxHeight: `${projectsHeight}px` }}
            className="space-y-1.5 overflow-y-auto pr-0.5"
          >
            {projects.length === 0 && !creatingProject ? (
              <p className="px-2.5 py-1 text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
                点击“新建”创建项目，可组合多个文件夹合并审片。
              </p>
            ) : (
              projects.map((proj) => {
                const isActiveProj = activeProjectId === proj.id;
                const expanded = isProjectExpanded(proj.id);
                const isEditingProj = editingProjectId === proj.id;

                let projTotal = 0;
                let projReviewed = 0;
                let projSubdirCount = 0;
                for (const f of proj.folders) {
                  const fn = normPath(f.path);
                  const h = historyMap.get(fn);
                  if (h) {
                    projTotal += h.total;
                    projReviewed += h.reviewed;
                  }
                  const subs = projectSubdirsMap?.[fn] ?? [];
                  projSubdirCount += subs.length;
                }

                const canQuickAddCurrent =
                  activePaths.length === 1 &&
                  !activeProjectId &&
                  !proj.folders.some((f) => normPath(f.path) === normPath(activePaths[0]));

                return (
                  <div
                    key={proj.id}
                    data-cds="Card"
                    style={{ borderWidth: "var(--cds-ring-hairline)" }}
                    className={`rounded-xl border transition-colors ${
                      isActiveProj
                        ? "bg-[var(--cds-surface-2)] border-[var(--cds-border-accent)]"
                        : "ground-fill-card cds-painted border-transparent hover:border-[var(--cds-border)]"
                    }`}
                  >
                    {/* Project Header */}
                    {isEditingProj ? (
                      <div className="p-2 space-y-1.5">
                        <input
                          type="text"
                          autoFocus
                          value={editProjectName}
                          onChange={(e) => setEditProjectName(e.target.value)}
                          placeholder="项目名称"
                          onKeyDown={(e) => {
                            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                            if (e.key === "Enter" && editProjectName.trim()) {
                              onUpdateProjectMeta(proj.id, editProjectName.trim(), editProjectNote.trim());
                              setEditingProjectId(null);
                            }
                            if (e.key === "Escape") setEditingProjectId(null);
                          }}
                          className="w-full h-7.5 px-2 rounded bg-[var(--cds-surface-3)] text-[13px] text-[var(--cds-text-primary)] border border-[var(--cds-border)] focus:border-[var(--cds-fill-accent)] focus:outline-none"
                        />
                        <input
                          type="text"
                          value={editProjectNote}
                          onChange={(e) => setEditProjectNote(e.target.value)}
                          placeholder="项目备注（可选）"
                          onKeyDown={(e) => {
                            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                            if (e.key === "Enter" && editProjectName.trim()) {
                              onUpdateProjectMeta(proj.id, editProjectName.trim(), editProjectNote.trim());
                              setEditingProjectId(null);
                            }
                            if (e.key === "Escape") setEditingProjectId(null);
                          }}
                          className="w-full h-7.5 px-2 rounded bg-[var(--cds-surface-3)] text-[12px] text-[var(--cds-text-secondary)] border border-[var(--cds-border)] focus:border-[var(--cds-fill-accent)] focus:outline-none"
                        />
                        <div className="flex justify-end gap-1.5">
                          <button
                            type="button"
                            onClick={() => setEditingProjectId(null)}
                            className="h-6.5 px-2 rounded text-[12px] text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
                          >
                            取消
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              if (!editProjectName.trim()) return;
                              onUpdateProjectMeta(proj.id, editProjectName.trim(), editProjectNote.trim());
                              setEditingProjectId(null);
                            }}
                            className="cds-btn-squish h-6.5 px-2.5 rounded text-[12px] bg-[var(--cds-fill-primary)] text-[var(--cds-on-primary)] cursor-pointer flex items-center gap-1"
                          >
                            <Check className="w-2.5 h-2.5" />
                            保存
                          </button>
                        </div>
                      </div>
                    ) : (
                      <div className="group flex items-center gap-1 px-1.5 py-1.5">
                        <button
                          type="button"
                          onClick={() => toggleProjectExpand(proj.id)}
                          className="w-6 h-6 shrink-0 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                          title={expanded ? "折叠" : "展开"}
                        >
                          {expanded ? (
                            <ChevronDown className="w-3.5 h-3.5" />
                          ) : (
                            <ChevronRight className="w-3.5 h-3.5" />
                          )}
                        </button>
                        <button
                          type="button"
                          onClick={() => onOpenProject(proj.id)}
                          className="flex-1 min-w-0 text-left flex items-start gap-1.5 cursor-pointer"
                          title={
                            proj.note
                              ? `${proj.name} · 备注: ${proj.note} (${proj.folders.length} 个文件夹)`
                              : `${proj.name} (${proj.folders.length} 个文件夹，点击合并审片)`
                          }
                        >
                          <FolderKanban
                            className={`w-3.5 h-3.5 shrink-0 mt-0.5 ${
                              isActiveProj
                                ? "text-[var(--cds-text-accent)]"
                                : "text-[var(--cds-status-warn)]"
                            }`}
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1">
                              <span className="text-[13.5px] font-medium text-[var(--cds-text-primary)] truncate">
                                {proj.name}
                              </span>
                            </div>
                            <div className="text-[12px] text-[var(--cds-text-muted)] truncate tabular-nums">
                              {proj.note ? `${proj.note} · ` : ""}
                              {proj.folders.length} 目录
                              {projSubdirCount > 0 ? ` · ${projSubdirCount} 子目录` : ""}
                              {projTotal > 0 ? ` · ${projReviewed}/${projTotal}` : ""}
                            </div>
                          </div>
                        </button>
                        <div className="hidden group-hover:flex group-focus-within:flex shrink-0 items-center gap-0.5">
                          <button
                            type="button"
                            onClick={() => onAddFolderToProject(proj.id)}
                            className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-accent)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                            title="选择文件夹加入项目"
                          >
                            <FolderPlus className="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              setEditingProjectId(proj.id);
                              setEditProjectName(proj.name);
                              setEditProjectNote(proj.note);
                            }}
                            className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                            title="修改项目名称或备注"
                          >
                            <Pencil className="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => onDeleteProject(proj.id)}
                            className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-status-reject)] hover:bg-[var(--cds-status-reject-bg)] cursor-pointer"
                            title="删除项目（不删除硬盘文件）"
                          >
                            <Trash2 className="w-3 h-3" />
                          </button>
                        </div>
                      </div>
                    )}

                    {/* Project Child Folders */}
                    {expanded && (
                      <div className="pl-3 pr-1.5 pb-1.5 space-y-0.5">
                        {proj.folders.map((pf) => {
                          const pfNorm = normPath(pf.path);
                          const fKey = `${proj.id}::${pfNorm}`;
                          const isEditingF = editingFolderKey === fKey;
                          const isFolderActive = activeSingleNorm === pfNorm;
                          const isFilteredToThisPf = Boolean(
                            isActiveProj &&
                              subdirFilter &&
                              !subdirFilter.exact &&
                              normPath(subdirFilter.path) === pfNorm
                          );
                          const isHighlightedPf = isFolderActive || isFilteredToThisPf;
                          const subList = projectSubdirsMap?.[pfNorm] ?? [];
                          const pfLiveStat = isActiveProj ? liveSubdirStatsMap?.[pfNorm] : undefined;
                          const displaySubList: Array<SubdirEntry & { exact?: boolean }> =
                            subList.length > 0 && isActiveProj && pfLiveStat && pfLiveStat.direct > 0 && onSelectSubdirFilter
                              ? [
                                  {
                                    path: pf.path,
                                    rel_path: ".",
                                    name: "根目录（直属文件）",
                                    depth: 1,
                                    direct_count: pfLiveStat.direct,
                                    total_count: pfLiveStat.direct,
                                    exact: true,
                                  },
                                  ...subList,
                                ]
                              : subList;
                          const isPfSubExpanded = Boolean(expandedProjFolderKeys[fKey]);
                          const hEntry = historyMap.get(pfNorm);
                          const isMissing = missingPaths?.has(pfNorm) ?? false;
                          const baseName = folderBaseName(pf.path);
                          const displayLabel = pf.note.trim() || baseName;
                          const pct =
                            hEntry && hEntry.total > 0
                              ? Math.round((hEntry.reviewed / hEntry.total) * 100)
                              : 0;

                          return (
                            <div key={pf.path} className="space-y-1">
                              {isEditingF ? (
                                <div
                                  style={{ borderWidth: "var(--cds-ring-hairline)" }}
                                  className="p-1 rounded-lg bg-surface-2 border border-[var(--cds-border-accent)] space-y-1"
                                >
                                  <input
                                    type="text"
                                    autoFocus
                                    value={editFolderNote}
                                    onChange={(e) => setEditFolderNote(e.target.value)}
                                    onKeyDown={(e) => {
                                      if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                                      if (e.key === "Enter") {
                                        onUpdateProjectFolderNote(proj.id, pf.path, editFolderNote.trim());
                                        setEditingFolderKey(null);
                                      }
                                      if (e.key === "Escape") setEditingFolderKey(null);
                                    }}
                                    placeholder={`备注名 (原目录: ${baseName})`}
                                    className="w-full h-7 px-2 rounded bg-[var(--cds-surface-3)] text-[12.5px] text-[var(--cds-text-primary)] border border-[var(--cds-border)] focus:border-[var(--cds-fill-accent)] focus:outline-none"
                                  />
                                  <div className="flex items-center justify-between gap-2 text-[12px]">
                                    <span className="text-[var(--cds-text-muted)] truncate flex-1 min-w-0">
                                      原: {baseName}
                                    </span>
                                    <div className="flex gap-1">
                                      <button
                                        type="button"
                                        onClick={() => setEditingFolderKey(null)}
                                        className="px-1.5 py-0.5 rounded text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
                                      >
                                        取消
                                      </button>
                                      <button
                                        type="button"
                                        onClick={() => {
                                          onUpdateProjectFolderNote(proj.id, pf.path, editFolderNote.trim());
                                          setEditingFolderKey(null);
                                        }}
                                        className="px-1.5 py-0.5 rounded bg-[var(--cds-fill-primary)] text-[var(--cds-on-primary)] cursor-pointer"
                                      >
                                        确定
                                      </button>
                                    </div>
                                  </div>
                                </div>
                              ) : (
                                <>
                                  <div
                                    className={`group/item rounded-lg px-1.5 py-1 flex items-center gap-1 ${
                                      isHighlightedPf
                                        ? "bg-[var(--cds-surface-2)] text-[var(--cds-text-primary)]"
                                        : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)]"
                                    }`}
                                  >
                                    {subList.length > 0 && (
                                      <button
                                        type="button"
                                        onClick={() =>
                                          setExpandedProjFolderKeys((prev) => ({
                                            ...prev,
                                            [fKey]: !prev[fKey],
                                          }))
                                        }
                                        className="w-4 h-5 shrink-0 rounded flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                                        title={isPfSubExpanded ? "折叠子目录" : "展开子目录"}
                                      >
                                        {isPfSubExpanded ? (
                                          <ChevronDown className="w-3 h-3" />
                                        ) : (
                                          <ChevronRight className="w-3 h-3" />
                                        )}
                                      </button>
                                    )}
                                    <button
                                      type="button"
                                      onClick={() => {
                                        if (isMissing && onRelocateFolder) {
                                          onRelocateFolder(pf.path, proj.id);
                                          return;
                                        }
                                        if (isActiveProj) {
                                          if (proj.folders.length > 1) {
                                            onSelectSubdirFilter?.(
                                              isFilteredToThisPf
                                                ? null
                                                : { path: pf.path, exact: false }
                                            );
                                          } else {
                                            onSelectSubdirFilter?.(null);
                                          }
                                        } else {
                                          onOpenFolder(pf.path);
                                        }
                                      }}
                                      className="flex-1 min-w-0 text-left flex items-start gap-1.5 cursor-pointer"
                                      title={
                                        isMissing
                                          ? `${pf.path}\n⚠ 原路径已移动或失效，点击重新选择文件夹`
                                          : `${pf.path}${pf.note ? `\n备注: ${pf.note}` : ""}${
                                              subList.length > 0 ? `\n含 ${subList.length} 个子目录` : ""
                                            }`
                                      }
                                    >
                                      {isMissing ? (
                                        <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5 text-[var(--cds-status-warn)]" />
                                      ) : (
                                        <Folder className="w-3.5 h-3.5 shrink-0 mt-0.5 text-sky-400" />
                                      )}
                                      <div className="min-w-0 flex-1">
                                        <div className="flex items-center gap-1 min-w-0">
                                          <span className="text-[13px] font-medium truncate leading-snug">
                                            {displayLabel}
                                          </span>
                                          {isMissing && (
                                            <span className="shrink-0 px-1.5 py-0.5 rounded text-[10.5px] font-medium bg-[var(--cds-status-warn-bg)] text-[var(--cds-status-warn)]">
                                              路径失效
                                            </span>
                                          )}
                                        </div>
                                        <div className="flex items-center gap-1.5 text-[12px] text-[var(--cds-text-muted)] truncate">
                                          {pf.note.trim() && (
                                            <span className="truncate text-[var(--cds-text-muted)]">[{baseName}]</span>
                                          )}
                                          {hEntry && hEntry.total > 0 && (
                                            <span className="font-mono tabular-nums shrink-0">
                                              {hEntry.reviewed}/{hEntry.total} · ✓{hEntry.kept}
                                            </span>
                                          )}
                                        </div>
                                        {hEntry && hEntry.total > 0 && (
                                          <div className="mt-0.5 h-[2px] w-full rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                                            <div
                                              className="h-full bg-emerald-500 rounded-full transition-all"
                                              style={{ width: `${pct}%` }}
                                            />
                                          </div>
                                        )}
                                      </div>
                                    </button>
                                    <div className="flex shrink-0 items-center gap-0.5">
                                      {isMissing && onRelocateFolder && (
                                        <button
                                          type="button"
                                          onClick={() => onRelocateFolder(pf.path, proj.id)}
                                          className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-status-warn)] bg-[var(--cds-status-warn-bg)]/60 hover:bg-[var(--cds-status-warn-bg)] cursor-pointer"
                                          title="重新定位已移动的文件夹"
                                        >
                                          <FolderSearch className="w-3 h-3" />
                                        </button>
                                      )}
                                      <div className="hidden group-hover/item:flex group-focus-within/item:flex items-center gap-0.5">
                                        <button
                                          type="button"
                                          onClick={() => {
                                            setEditingFolderKey(fKey);
                                            setEditFolderNote(pf.note);
                                          }}
                                          className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                                          title="修改文件夹备注（不修改原文件夹名称）"
                                        >
                                          <Pencil className="w-3 h-3" />
                                        </button>
                                        <button
                                          type="button"
                                          onClick={() => onRemoveFolderFromProject(proj.id, pf.path)}
                                          className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-status-reject)] hover:bg-[var(--cds-status-reject-bg)] cursor-pointer"
                                          title="从项目中移出"
                                        >
                                          <X className="w-3 h-3" />
                                        </button>
                                      </div>
                                    </div>
                                  </div>

                                  {displaySubList.length > 0 && isPfSubExpanded && (
                                    <div className="ml-3 pl-2 border-l border-[var(--cds-alpha-2)] space-y-0.5 mt-0.5">
                                      {filterVisibleSubdirNodes(
                                        displaySubList,
                                        collapsedSubdirKeys,
                                        fKey
                                      ).map(({ node: sub, reactKey, collapseKey, hasChildren, isCollapsed }) => {
                                        const subNorm = normPath(sub.path);
                                        const isExactRoot = Boolean(sub.exact);
                                        const liveStat =
                                          isActiveProj && !isExactRoot
                                            ? liveSubdirStatsMap?.[subNorm]
                                            : undefined;
                                        const subTotal = liveStat
                                          ? liveStat.total
                                          : sub.total_count;
                                        const subReviewed = liveStat ? liveStat.reviewed : 0;
                                        const subPct =
                                          subTotal > 0 && subReviewed > 0
                                            ? Math.round((subReviewed / subTotal) * 100)
                                            : 0;
                                        const isSubActive = Boolean(
                                          isActiveProj &&
                                            subdirFilter &&
                                            Boolean(subdirFilter.exact) === isExactRoot &&
                                            normPath(subdirFilter.path) === subNorm
                                        );
                                        const indentPx = Math.min((sub.depth - 1) * 12, maxIndent);

                                        return (
                                          <div
                                            key={reactKey}
                                            style={{ paddingLeft: `${indentPx + 2}px` }}
                                            className={`w-full rounded-md flex items-center gap-0.5 transition-colors ${
                                              isSubActive
                                                ? "bg-[var(--cds-accent-subtle)] text-[var(--cds-text-accent)] font-medium"
                                                : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)] hover:text-[var(--cds-text-primary)]"
                                            }`}
                                          >
                                            {hasChildren ? (
                                              <button
                                                type="button"
                                                onClick={() => toggleSubdirCollapse(collapseKey)}
                                                className="w-4 h-5 shrink-0 rounded flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                                                title={isCollapsed ? "展开子目录" : "收起子目录"}
                                              >
                                                {isCollapsed ? (
                                                  <ChevronRight className="w-3 h-3" />
                                                ) : (
                                                  <ChevronDown className="w-3 h-3" />
                                                )}
                                              </button>
                                            ) : (
                                              <span className="w-4 shrink-0" />
                                            )}
                                            <button
                                              type="button"
                                              onClick={() => {
                                                if (isExactRoot && isActiveProj && onSelectSubdirFilter) {
                                                  onSelectSubdirFilter(
                                                    isSubActive ? null : { path: sub.path, exact: true }
                                                  );
                                                  return;
                                                }
                                                if (onOpenProjectSubdir) {
                                                  onOpenProjectSubdir(proj.id, sub.path);
                                                } else {
                                                  onOpenFolder(sub.path);
                                                }
                                              }}
                                              className="flex-1 min-w-0 pr-1.5 py-1 text-left flex items-center justify-between gap-1.5 cursor-pointer"
                                              title={`${sub.path}\n${
                                                liveStat
                                                  ? `已审 ${liveStat.reviewed}/${liveStat.total} · ✓${liveStat.kept}`
                                                  : `共 ${subTotal} 项素材（点击${
                                                      isExactRoot ? "仅看根目录直属文件" : "直接进入该子目录审片"
                                                    }）`
                                              }`}
                                            >
                                              <span className="flex items-center gap-1.5 min-w-0 flex-1">
                                                {isSubActive ? (
                                                  <FolderOpen className="w-3 h-3 shrink-0 text-[var(--cds-text-accent)]" />
                                                ) : (
                                                  <Folder className="w-3 h-3 shrink-0 text-[var(--cds-text-muted)]" />
                                                )}
                                                <span className="text-[12px] truncate">
                                                  {sub.name}
                                                </span>
                                              </span>
                                              <span className="shrink-0 flex items-center gap-1.5">
                                                {subPct > 0 && width >= 252 && (
                                                  <span className="w-5 h-[2px] rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                                                    <span
                                                      className="block h-full bg-emerald-500 rounded-full"
                                                      style={{ width: `${subPct}%` }}
                                                    />
                                                  </span>
                                                )}
                                                <span className="font-mono text-[11px] tabular-nums text-[var(--cds-text-muted)]">
                                                  {liveStat && liveStat.reviewed > 0
                                                    ? `${liveStat.reviewed}/${subTotal}`
                                                    : subTotal}
                                                </span>
                                              </span>
                                            </button>
                                          </div>
                                        );
                                      })}
                                    </div>
                                  )}
                                </>
                              )}
                            </div>
                          );
                        })}

                        <div className="flex items-center gap-1 pt-1">
                          <button
                            type="button"
                            onClick={() => onAddFolderToProject(proj.id)}
                            className="cds-btn-squish flex-1 h-7 px-2.5 rounded-lg text-[12px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] bg-[var(--cds-fill-secondary)] hover:bg-[var(--cds-fill-secondary-hover)] flex items-center justify-center gap-1 cursor-pointer"
                          >
                            <Plus className="w-3 h-3" />
                            <span>添加文件夹</span>
                          </button>
                          {canQuickAddCurrent && (
                            <button
                              type="button"
                              onClick={() => onAddFolderToProject(proj.id, activePaths[0])}
                              className="cds-btn-squish h-7 px-2.5 rounded-lg text-[12px] text-[var(--cds-text-accent)] bg-[var(--cds-accent-subtle)] hover:bg-[var(--cds-fill-accent)] hover:text-white cursor-pointer shrink-0 transition-colors"
                              title={`将当前目录加入 ${proj.name}`}
                            >
                              + 当前
                            </button>
                          )}
                        </div>
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        )}
        <HorizontalSectionResizer
          ariaLabel="调整项目板块高度"
          title="上下拖动调整“项目”区域高度（双击还原默认）"
          onDragStart={() => {
            dragStartProjectsCollapsed.current = !projectsExpanded;
            if (!projectsExpanded) {
              dragStartProjectsH.current = 88;
            } else {
              const measured = projectsListRef.current?.clientHeight ?? projectsHeight;
              dragStartProjectsH.current = Math.min(projectsHeight, Math.max(88, measured));
            }
          }}
          onDragDelta={(dy) => {
            if (dragStartProjectsCollapsed.current) {
              if (dy > 6) {
                dragStartProjectsCollapsed.current = false;
                setProjectsExpanded(true);
                setProjectsHeight(clampPx(88 + dy, 88, 680));
              }
              return;
            }
            setProjectsHeight(clampPx(dragStartProjectsH.current + dy, 88, 680));
          }}
          onReset={() => {
            setProjectsExpanded(true);
            setProjectsHeight(320);
          }}
        />
      </div>

      {/* History Folders Section */}
      <div className="space-y-1.5">
        <div className="px-1.5 flex items-center justify-between">
          <button
            type="button"
            onClick={() => setHistoryExpanded((v) => !v)}
            className="flex items-center gap-1 text-[12px] font-semibold text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] tracking-wide cursor-pointer"
          >
            {historyExpanded ? (
              <ChevronDown className="w-3.5 h-3.5" />
            ) : (
              <ChevronRight className="w-3.5 h-3.5" />
            )}
            <History className="w-3.5 h-3.5" />
            <span>历史文件夹</span>
            {history.length > 0 && (
              <span className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">({history.length})</span>
            )}
          </button>
        </div>

        {historyExpanded && (
          <div
            ref={historyListRef}
            style={{ maxHeight: `${historyHeight}px` }}
            className="space-y-1.5 overflow-y-auto pr-0.5 pb-1"
          >
            {history.length === 0 ? (
              <p className="px-2.5 py-1 text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
                打开文件夹审片后会自动保存进度到此处。
              </p>
            ) : (
              history.map((entry) => {
                const hNorm = normPath(entry.path);
                const isActiveH = activeSingleNorm === hNorm;
                const isMissing = missingPaths?.has(hNorm) ?? false;
                const isEditingH = editingHistoryPath === entry.path;
                const isAssigning = assigningHistoryPath === entry.path;
                const baseName = folderBaseName(entry.path);
                const displayLabel = entry.note.trim() || baseName;
                const pct =
                  entry.total > 0 ? Math.round((entry.reviewed / entry.total) * 100) : 0;

                return (
                  <div key={entry.path} className="space-y-1">
                    {isEditingH ? (
                      <div
                        style={{ borderWidth: "var(--cds-ring-hairline)" }}
                        className="p-1.5 rounded-lg bg-surface-2 border border-[var(--cds-border-accent)] space-y-1"
                      >
                        <input
                          type="text"
                          autoFocus
                          value={editHistoryNote}
                          onChange={(e) => setEditHistoryNote(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                            if (e.key === "Enter") {
                              onUpdateHistoryNote(entry.path, editHistoryNote.trim());
                              setEditingHistoryPath(null);
                            }
                            if (e.key === "Escape") setEditingHistoryPath(null);
                          }}
                          placeholder={`备注名 (原目录: ${baseName})`}
                          className="w-full h-7 px-2 rounded bg-[var(--cds-surface-3)] text-[12.5px] text-[var(--cds-text-primary)] border border-[var(--cds-border)] focus:border-[var(--cds-fill-accent)] focus:outline-none"
                        />
                        <div className="flex items-center justify-between gap-2 text-[12px]">
                          <span className="text-[var(--cds-text-muted)] truncate flex-1 min-w-0">
                            原: {baseName}
                          </span>
                          <div className="flex gap-1">
                            <button
                              type="button"
                              onClick={() => setEditingHistoryPath(null)}
                              className="px-1.5 py-0.5 rounded text-[var(--cds-text-muted)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              onClick={() => {
                                onUpdateHistoryNote(entry.path, editHistoryNote.trim());
                                setEditingHistoryPath(null);
                              }}
                              className="px-1.5 py-0.5 rounded bg-[var(--cds-fill-primary)] text-[var(--cds-on-primary)] cursor-pointer"
                            >
                              保存
                            </button>
                          </div>
                        </div>
                      </div>
                    ) : (
                      <div
                        style={isActiveH ? { boxShadow: "inset 0 0 0 var(--cds-ring-hairline) var(--cds-border), var(--cds-panel-shadow)" } : undefined}
                        className={`group rounded-lg px-2 py-1.5 flex items-center gap-1 transition-colors ${
                          isActiveH
                            ? "bg-[var(--cds-surface-2)] text-[var(--cds-text-primary)]"
                            : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)]"
                        }`}
                      >
                        <button
                          type="button"
                          onClick={() => onOpenFolder(entry.path)}
                          className="flex-1 min-w-0 text-left flex items-start gap-1.5 cursor-pointer"
                          title={
                            isMissing
                              ? `${entry.path}\n⚠ 原路径已移动或失效，点击重新选择文件夹`
                              : `${entry.path}${entry.note ? `\n备注: ${entry.note}` : ""}`
                          }
                        >
                          {isMissing ? (
                            <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5 text-[var(--cds-status-warn)]" />
                          ) : (
                            <Folder
                              className={`w-3.5 h-3.5 shrink-0 mt-0.5 ${
                                isActiveH ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"
                              }`}
                            />
                          )}
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1 min-w-0">
                              <span className="text-[13.5px] font-medium truncate leading-snug">
                                {displayLabel}
                              </span>
                              {isMissing && (
                                <span className="shrink-0 px-1.5 py-0.5 rounded text-[10.5px] font-medium bg-[var(--cds-status-warn-bg)] text-[var(--cds-status-warn)]">
                                  路径失效
                                </span>
                              )}
                            </div>
                            <div className="flex items-center gap-1.5 text-[12px] text-[var(--cds-text-muted)] truncate mt-0.5">
                              {entry.note.trim() && (
                                <span className="truncate text-[var(--cds-text-muted)]">[{baseName}]</span>
                              )}
                              <span className="font-mono tabular-nums shrink-0">
                                {entry.total > 0
                                  ? `已审 ${entry.reviewed}/${entry.total} · ✓${entry.kept}`
                                  : "尚未统计"}
                              </span>
                            </div>
                            {entry.total > 0 && (
                              <div className="mt-1 h-[2px] w-full rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                                <div
                                  className="h-full bg-emerald-500 rounded-full transition-all"
                                  style={{ width: `${pct}%` }}
                                />
                              </div>
                            )}
                          </div>
                        </button>
                        <div className="flex shrink-0 items-center gap-0.5">
                          {isMissing && onRelocateFolder && (
                            <button
                              type="button"
                              onClick={() => onRelocateFolder(entry.path, null)}
                              className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-status-warn)] bg-[var(--cds-status-warn-bg)]/60 hover:bg-[var(--cds-status-warn-bg)] cursor-pointer"
                              title="重新定位已移动的文件夹"
                            >
                              <FolderSearch className="w-3 h-3" />
                            </button>
                          )}
                          <div className="hidden group-hover:flex group-focus-within:flex items-center gap-0.5">
                            {projects.length > 0 && (
                              <button
                                type="button"
                                onClick={() =>
                                  setAssigningHistoryPath(isAssigning ? null : entry.path)
                                }
                                className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-accent)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                                title="加入到项目"
                              >
                                <FolderPlus className="w-3 h-3" />
                              </button>
                            )}
                            <button
                              type="button"
                              onClick={() => {
                                setEditingHistoryPath(entry.path);
                                setEditHistoryNote(entry.note);
                              }}
                              className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                              title="修改备注名（不改变真实目录名）"
                            >
                              <Pencil className="w-3 h-3" />
                            </button>
                            <button
                              type="button"
                              onClick={() => onRemoveHistoryEntry(entry.path)}
                              className="w-6 h-6 rounded-md flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-status-reject)] hover:bg-[var(--cds-status-reject-bg)] cursor-pointer"
                              title="从历史列表中移除（不删除原文件与审片记录）"
                            >
                              <X className="w-3 h-3" />
                            </button>
                          </div>
                        </div>
                      </div>
                    )}

                    {isAssigning && projects.length > 0 && (
                      <div className="mx-1 p-2 rounded-lg bg-[var(--cds-surface-1)] border border-[var(--cds-alpha-2)] flex flex-wrap gap-1.5">
                        <span className="w-full text-[12px] text-[var(--cds-text-muted)]">
                          加入到项目：
                        </span>
                        {projects.map((p) => {
                          const exists = p.folders.some((f) => normPath(f.path) === hNorm);
                          return (
                            <button
                              key={p.id}
                              type="button"
                              disabled={exists}
                              onClick={() => {
                                onAddFolderToProject(p.id, entry.path);
                                setAssigningHistoryPath(null);
                              }}
                              className="px-2 py-0.5 rounded text-[12px] bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-accent-subtle)] hover:text-[var(--cds-text-accent)] text-[var(--cds-text-primary)] disabled:opacity-40 cursor-pointer truncate max-w-[130px] transition-colors"
                            >
                              {exists ? `✓ ${p.name}` : `+ ${p.name}`}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        )}
        <HorizontalSectionResizer
          ariaLabel="调整历史文件夹高度"
          title="上下拖动调整“历史文件夹”区域高度（双击还原默认）"
          onDragStart={() => {
            dragStartHistoryCollapsed.current = !historyExpanded;
            if (!historyExpanded) {
              dragStartHistoryH.current = 72;
            } else {
              const measured = historyListRef.current?.clientHeight ?? historyHeight;
              dragStartHistoryH.current = Math.min(historyHeight, Math.max(72, measured));
            }
          }}
          onDragDelta={(dy) => {
            if (dragStartHistoryCollapsed.current) {
              if (dy > 6) {
                dragStartHistoryCollapsed.current = false;
                setHistoryExpanded(true);
                setHistoryHeight(clampPx(72 + dy, 72, 520));
              }
              return;
            }
            setHistoryHeight(clampPx(dragStartHistoryH.current + dy, 72, 520));
          }}
          onReset={() => {
            setHistoryExpanded(true);
            setHistoryHeight(180);
          }}
        />
      </div>

      {/* Active Folder Subdirectories Section */}
      {(activeSubdirs?.length ?? 0) > 0 &&
        (!activeProjectId || !(projectsExpanded && Boolean(expandedProjectIds[activeProjectId]))) && (() => {
        const subList = activeSubdirs!;
        const realCount = subList.filter((s) => !s.exact).length;
        const fullCount = allItemsCount ?? stats.total;
        const parentCollapseKeys = getSubdirParentCollapseKeys(subList, "active");
        const allActiveParentsCollapsed =
          parentCollapseKeys.length > 0 &&
          parentCollapseKeys.every((k) => Boolean(collapsedSubdirKeys[k]));
        const visibleActiveSubs = filterVisibleSubdirNodes(
          subList,
          collapsedSubdirKeys,
          "active"
        );
        return (
          <div className="space-y-1.5 pt-0.5">
            <div className="px-1.5 flex items-center justify-between gap-1">
              <button
                type="button"
                onClick={() => setSubdirsExpanded((v) => !v)}
                className="flex items-center gap-1 min-w-0 text-[12px] font-semibold text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] tracking-wide cursor-pointer"
              >
                {subdirsExpanded ? (
                  <ChevronDown className="w-3.5 h-3.5 shrink-0" />
                ) : (
                  <ChevronRight className="w-3.5 h-3.5 shrink-0" />
                )}
                <FolderOpen className="w-3.5 h-3.5 shrink-0" />
                <span className="truncate">当前子目录</span>
                <span className="font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums shrink-0">
                  ({realCount > 0 ? realCount : subList.length})
                </span>
              </button>
              <div className="flex items-center gap-1.5 shrink-0">
                {subdirsExpanded && parentCollapseKeys.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      setCollapsedSubdirKeys((prev) => {
                        const next = { ...prev };
                        for (const k of parentCollapseKeys) {
                          next[k] = !allActiveParentsCollapsed;
                        }
                        return next;
                      });
                    }}
                    className="text-[11.5px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer px-1"
                  >
                    {allActiveParentsCollapsed ? "全部展开" : "全部收起"}
                  </button>
                )}
                {subdirFilter && onSelectSubdirFilter && (
                  <button
                    type="button"
                    onClick={() => onSelectSubdirFilter(null)}
                    className="text-[12px] text-[var(--cds-text-accent)] hover:underline cursor-pointer px-1"
                  >
                    全部
                  </button>
                )}
              </div>
            </div>

            {subdirsExpanded && (
              <div
                ref={subdirsListRef}
                style={{ maxHeight: `${subdirsHeight}px` }}
                className="space-y-0.5 overflow-y-auto pr-0.5"
              >
                <button
                  type="button"
                  onClick={() => onSelectSubdirFilter?.(null)}
                  className={`w-full px-2.5 py-1.5 rounded-lg flex items-center justify-between text-[13px] cursor-pointer transition-colors ${
                    !subdirFilter
                      ? "bg-[var(--cds-surface-2)] text-[var(--cds-text-primary)] font-medium"
                      : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)] hover:text-[var(--cds-text-primary)]"
                  }`}
                >
                  <span className="flex items-center gap-2 min-w-0">
                    <Layers
                      className={`w-3.5 h-3.5 shrink-0 ${
                        !subdirFilter
                          ? "text-[var(--cds-text-accent)]"
                          : "text-[var(--cds-text-muted)]"
                      }`}
                    />
                    <span className="truncate">全部目录</span>
                  </span>
                  <span className="font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)]">
                    {fullCount}
                  </span>
                </button>

                {visibleActiveSubs.map(({ node, reactKey, collapseKey, hasChildren, isCollapsed }) => {
                  const nodeNorm = normPath(node.path);
                  const isNodeActive = Boolean(
                    subdirFilter &&
                      Boolean(subdirFilter.exact) === Boolean(node.exact) &&
                      normPath(subdirFilter.path) === nodeNorm
                  );
                  const indentPx = Math.min((node.depth - 1) * 12, maxIndent);
                  const pct =
                    node.total > 0 && node.reviewed > 0
                      ? Math.round((node.reviewed / node.total) * 100)
                      : 0;

                  return (
                    <div
                      key={reactKey}
                      style={{ paddingLeft: `${indentPx + 4}px` }}
                      className={`w-full rounded-lg flex items-center gap-0.5 transition-colors ${
                        isNodeActive
                          ? "bg-[var(--cds-accent-subtle)] text-[var(--cds-text-accent)] font-medium"
                          : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)] hover:text-[var(--cds-text-primary)]"
                      }`}
                    >
                      {hasChildren ? (
                        <button
                          type="button"
                          onClick={() => toggleSubdirCollapse(collapseKey)}
                          className="w-4 h-6 shrink-0 rounded flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-2)] cursor-pointer"
                          title={isCollapsed ? "展开子目录" : "收起子目录"}
                        >
                          {isCollapsed ? (
                            <ChevronRight className="w-3 h-3" />
                          ) : (
                            <ChevronDown className="w-3 h-3" />
                          )}
                        </button>
                      ) : (
                        <span className="w-4 shrink-0" />
                      )}
                      <button
                        type="button"
                        onClick={() =>
                          onSelectSubdirFilter?.(
                            isNodeActive
                              ? null
                              : { path: node.path, exact: Boolean(node.exact) }
                          )
                        }
                        className="flex-1 min-w-0 pr-2.5 py-1.5 text-left flex items-center justify-between gap-1.5 text-[13px] cursor-pointer"
                        title={`${node.path}\n已审 ${node.reviewed}/${node.total} · ✓${node.kept}`}
                      >
                        <span className="flex items-center gap-1.5 min-w-0 flex-1">
                          {isNodeActive ? (
                            <FolderOpen className="w-3.5 h-3.5 shrink-0 text-[var(--cds-text-accent)]" />
                          ) : (
                            <Folder className="w-3.5 h-3.5 shrink-0 text-sky-400/80" />
                          )}
                          <span className="truncate">{node.name}</span>
                        </span>
                        <span className="shrink-0 flex items-center gap-1.5">
                          {pct > 0 && width >= 252 && (
                            <span className="w-5 h-[2px] rounded-full bg-[var(--cds-alpha-2)] overflow-hidden">
                              <span
                                className="block h-full bg-emerald-500 rounded-full"
                                style={{ width: `${pct}%` }}
                              />
                            </span>
                          )}
                          <span className="font-mono text-[11.5px] tabular-nums text-[var(--cds-text-muted)]">
                            {node.reviewed > 0 ? `${node.reviewed}/${node.total}` : node.total}
                          </span>
                        </span>
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
            <HorizontalSectionResizer
              ariaLabel="调整当前子目录高度"
              title="上下拖动调整“当前子目录”区域高度（双击还原默认）"
              onDragStart={() => {
                dragStartSubdirsCollapsed.current = !subdirsExpanded;
                if (!subdirsExpanded) {
                  dragStartSubdirsH.current = 84;
                } else {
                  const measured = subdirsListRef.current?.clientHeight ?? subdirsHeight;
                  dragStartSubdirsH.current = Math.min(subdirsHeight, Math.max(84, measured));
                }
              }}
              onDragDelta={(dy) => {
                if (dragStartSubdirsCollapsed.current) {
                  if (dy > 6) {
                    dragStartSubdirsCollapsed.current = false;
                    setSubdirsExpanded(true);
                    setSubdirsHeight(clampPx(84 + dy, 84, 560));
                  }
                  return;
                }
                setSubdirsHeight(clampPx(dragStartSubdirsH.current + dy, 84, 560));
              }}
              onReset={() => {
                setSubdirsExpanded(true);
                setSubdirsHeight(220);
              }}
            />
          </div>
        );
      })()}

      {/* Media Type Section */}
      <div className="space-y-1 pt-0.5">
        <div className="px-3 text-[12px] font-semibold text-[var(--cds-text-muted)] tracking-wide mb-1">
          媒体库
        </div>
        {navBtn(
          typeFilter === "all",
          () => setTypeFilter("all"),
          <Layers className={`w-4 h-4 ${typeFilter === "all" ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"}`} />,
          "全部素材",
          stats.total
        )}
        {navBtn(
          typeFilter === "image",
          () => setTypeFilter("image"),
          <ImageIcon className={`w-4 h-4 ${typeFilter === "image" ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"}`} />,
          "照片 (JPG/RAW)",
          stats.images
        )}
        {navBtn(
          typeFilter === "video",
          () => setTypeFilter("video"),
          <Film className={`w-4 h-4 ${typeFilter === "video" ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"}`} />,
          "视频片段",
          stats.videos
        )}
      </div>

      {/* Review Status Section */}
      <div className="space-y-1">
        <div className="px-3 text-[12px] font-semibold text-[var(--cds-text-muted)] tracking-wide mb-1">
          审片状态
        </div>
        {navBtn(
          statusFilter === "all",
          () => setStatusFilter("all"),
          <span className="w-2.5 h-2.5 rounded-full bg-[var(--cds-text-muted)] ml-0.5 mr-1" />,
          "全部状态",
          stats.total
        )}
        {navBtn(
          statusFilter === "pending",
          () => setStatusFilter("pending"),
          <Clock className="w-4 h-4 text-amber-500" />,
          "待审核",
          stats.pending
        )}
        {navBtn(
          statusFilter === "keep",
          () => setStatusFilter("keep"),
          <CheckCircle2 className="w-4 h-4 text-emerald-500" />,
          "已保留",
          stats.keep
        )}
        {navBtn(
          statusFilter === "reject",
          () => setStatusFilter("reject"),
          <XCircle className="w-4 h-4 text-rose-500" />,
          "已去除",
          stats.reject
        )}

        {stats.total > 0 && (
          <div className="px-3 pt-2 space-y-2.5">
            <div className="flex items-center justify-between text-[12.5px] text-[var(--cds-text-muted)]">
              <span>
                保留率{" "}
                <strong className="font-mono text-[var(--cds-status-keep)] tabular-nums">
                  {Math.round((stats.keep / stats.total) * 100)}%
                </strong>
              </span>
              <span className="font-mono tabular-nums">
                已审 {stats.keep + stats.reject}/{stats.total}
              </span>
            </div>
            {stats.reject > 0 && (
              <button
                type="button"
                onClick={onTrashRejected}
                className="cds-press w-full h-8.5 px-2.5 rounded-xl bg-[var(--cds-status-reject-bg)] hover:bg-rose-600 text-[var(--cds-status-reject)] hover:text-white text-[12.5px] font-medium flex items-center justify-center gap-1.5 cursor-pointer transition-colors"
              >
                <Trash2 className="w-4 h-4 shrink-0" />
                <span className="truncate">清理已去除 ({stats.reject}) 移入回收站</span>
              </button>
            )}
          </div>
        )}
      </div>

      {/* Star Rating & Color Label Filter */}
      {stats.total > 0 && (
        <div className="space-y-2.5 border-t border-[var(--cds-alpha-2)] pt-3.5 px-2.5">
          <div className="flex items-center justify-between text-[12px] font-semibold text-[var(--cds-text-muted)] tracking-wide">
            <span>星级与色标筛选</span>
            {(ratingFilter > 0 ||
              colorFilter !== "" ||
              cameraFilter ||
              lensFilter ||
              dateFilter) && (
              <button
                type="button"
                onClick={onResetFilters}
                className="text-[var(--cds-text-accent)] hover:underline cursor-pointer"
              >
                重置
              </button>
            )}
          </div>

          <div className="flex items-center gap-1.5 flex-wrap">
            {[0, 1, 3, 4, 5].map((r) => (
              <button
                key={r}
                type="button"
                onClick={() => setRatingFilter(ratingFilter === r && r > 0 ? 0 : r)}
                className={`cds-btn-squish h-7 px-2.5 rounded-lg text-[12px] font-medium tabular-nums cursor-pointer transition-colors ${
                  ratingFilter === r
                    ? "bg-[var(--cds-fill-accent)] text-white"
                    : "bg-[var(--cds-fill-secondary)] text-[var(--cds-text-secondary)] hover:bg-[var(--cds-fill-secondary-hover)]"
                }`}
              >
                {r === 0 ? "全部" : r === 5 ? "★5" : `★${r}+`}
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-1 pt-0.5">
            <button
              type="button"
              onClick={() => setColorFilter("")}
              className={`h-7 px-2.5 rounded-lg text-[12px] cursor-pointer mr-0.5 ${
                colorFilter === ""
                  ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)] font-medium"
                  : "text-[var(--cds-text-muted)] hover:text-[var(--cds-text-secondary)]"
              }`}
            >
              全色
            </button>
            {COLOR_LABELS.map((c) => {
              const active = colorFilter === c.id;
              return (
                <button
                  key={c.id}
                  type="button"
                  aria-label={`仅显示${c.name}色标`}
                  title={`仅显示${c.name}色标`}
                  onClick={() => setColorFilter(active ? "" : c.id)}
                  className="w-6 h-6 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-1)] cursor-pointer transition-transform"
                >
                  <span
                    className={`w-3.5 h-3.5 rounded-full ${c.bgClass} transition-transform ${
                      active
                        ? "ring-2 ring-[var(--cds-text-primary)] ring-offset-2 ring-offset-[var(--cds-surface-0)] scale-110"
                        : "opacity-70 hover:opacity-100"
                    }`}
                  />
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* Camera / Lens / Shoot Date Filters */}
      {(cameraOptions.length > 0 || lensOptions.length > 0 || dateOptions.length > 0) && (
        <div className="space-y-2 border-t border-[var(--cds-alpha-2)] pt-3.5 px-2.5">
          <div className="text-[12px] font-semibold text-[var(--cds-text-muted)] tracking-wide">
            相机参数筛选
          </div>
          {cameraOptions.length > 0 && (
            <select
              aria-label="按机身筛选"
              value={cameraFilter}
              onChange={(e) => setCameraFilter(e.target.value)}
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className={`w-full h-8.5 px-2.5 rounded-lg bg-[var(--cds-surface-2)] text-[12.5px] text-[var(--cds-text-primary)] cursor-pointer ${
                cameraFilter ? "ring-1 ring-[var(--cds-fill-accent)] font-medium" : ""
              }`}
            >
              <option value="">全部机身 ({cameraOptions.length})</option>
              {cameraOptions.map((cam) => (
                <option key={cam} value={cam}>
                  {cam}
                </option>
              ))}
            </select>
          )}
          {lensOptions.length > 0 && (
            <select
              aria-label="按镜头或焦段筛选"
              value={lensFilter}
              onChange={(e) => setLensFilter(e.target.value)}
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className={`w-full h-8.5 px-2.5 rounded-lg bg-[var(--cds-surface-2)] text-[12.5px] text-[var(--cds-text-primary)] cursor-pointer ${
                lensFilter ? "ring-1 ring-[var(--cds-fill-accent)] font-medium" : ""
              }`}
            >
              <option value="">全部镜头/焦段 ({lensOptions.length})</option>
              {lensOptions.map((ln) => (
                <option key={ln} value={ln}>
                  {ln}
                </option>
              ))}
            </select>
          )}
          {dateOptions.length > 0 && (
            <select
              aria-label="按拍摄日期筛选"
              value={dateFilter}
              onChange={(e) => setDateFilter(e.target.value)}
              style={{ boxShadow: "var(--cds-panel-shadow)" }}
              className={`w-full h-8.5 px-2.5 rounded-lg bg-[var(--cds-surface-2)] text-[12.5px] text-[var(--cds-text-primary)] cursor-pointer ${
                dateFilter ? "ring-1 ring-[var(--cds-fill-accent)] font-medium" : ""
              }`}
            >
              <option value="">全部拍摄日期 ({dateOptions.length})</option>
              {dateOptions.map((dt) => (
                <option key={dt} value={dt}>
                  {dt}
                </option>
              ))}
            </select>
          )}
        </div>
      )}

      {/* Tags Section */}
      <div className="space-y-1">
        <div className="px-3 flex items-center justify-between text-[12px] font-semibold text-[var(--cds-text-muted)] tracking-wide mb-1">
          <span>标签筛选</span>
          {tagFilter && (
            <button
              type="button"
              onClick={() => setTagFilter(null)}
              className="text-[var(--cds-text-accent)] hover:underline cursor-pointer"
            >
              清除
            </button>
          )}
        </div>
        {allTags.length === 0 ? (
          <p className="px-3 text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
            在右侧面板按 T 添加标签，即可在此快速筛选调用。
          </p>
        ) : (
          <>
            <div
              ref={tagsListRef}
              style={{ maxHeight: `${tagsHeight}px` }}
              className="space-y-1 overflow-y-auto pr-0.5"
            >
              {allTags.map((t) =>
                navBtn(
                  tagFilter === t.name,
                  () => setTagFilter(tagFilter === t.name ? null : t.name),
                  <Tag className={`w-4 h-4 ${tagFilter === t.name ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"}`} />,
                  t.name,
                  t.count
                )
              )}
            </div>
            <HorizontalSectionResizer
              ariaLabel="调整标签列表高度"
              title="上下拖动调整“标签筛选”区域高度（双击还原默认）"
              onDragStart={() => {
                const measured = tagsListRef.current?.clientHeight ?? tagsHeight;
                dragStartTagsH.current = Math.min(tagsHeight, Math.max(68, measured));
              }}
              onDragDelta={(dy) => {
                setTagsHeight(clampPx(dragStartTagsH.current + dy, 68, 420));
              }}
              onReset={() => setTagsHeight(180)}
            />
          </>
        )}
      </div>

      {/* Cache Status Footer */}
      {cacheStats && (
        <div
          className={`mt-auto px-2 space-y-2 ${
            allTags.length === 0
              ? "pt-3.5 border-t border-[var(--cds-alpha-2)]"
              : "pt-1"
          }`}
        >
          <div className="flex items-center justify-between text-[12.5px] text-[var(--cds-text-muted)]">
            <span className="flex items-center gap-1.5">
              <HardDrive className="w-3.5 h-3.5" />
              预览缓存
            </span>
            <span className="font-mono tabular-nums">{formatMb(cacheStats.total_bytes)}</span>
          </div>
          {cacheStats.file_count > 0 && (
            <button
              type="button"
              onClick={onClearCache}
              className="cds-press w-full h-8 px-2.5 rounded-xl bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[12.5px] text-[var(--cds-text-secondary)] flex items-center justify-center gap-1.5 cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5 shrink-0" />
              <span className="truncate">清理缓存 ({cacheStats.file_count} 项)</span>
            </button>
          )}
        </div>
      )}
    </aside>
  );
}
