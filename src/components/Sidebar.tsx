import { useMemo, useState } from "react";
import {
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Film,
  Folder,
  FolderKanban,
  FolderPlus,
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
  CacheStats,
  ColorLabel,
  HistoryEntry,
  MediaTypeFilter,
  Project,
  StatusFilter,
} from "../types";
import { COLOR_LABELS } from "../utils/labels";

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
  onCreateProject: (name: string) => void;
  onUpdateProjectMeta: (projectId: string, name: string, note: string) => void;
  onDeleteProject: (projectId: string) => void;
  onAddFolderToProject: (projectId: string, path?: string) => void;
  onUpdateProjectFolderNote: (projectId: string, folderPath: string, note: string) => void;
  onRemoveFolderFromProject: (projectId: string, folderPath: string) => void;
  onUpdateHistoryNote: (path: string, note: string) => void;
  onRemoveHistoryEntry: (path: string) => void;
}

function formatMb(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function normPath(p: string): string {
  return p.replace(/[\\/]+$/, "").toLowerCase();
}

function folderBaseName(p: string): string {
  const cleaned = p.replace(/[\\/]+$/, "");
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || p;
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
  onCreateProject,
  onUpdateProjectMeta,
  onDeleteProject,
  onAddFolderToProject,
  onUpdateProjectFolderNote,
  onRemoveFolderFromProject,
  onUpdateHistoryNote,
  onRemoveHistoryEntry,
}: SidebarProps) {
  const [projectsExpanded, setProjectsExpanded] = useState(true);
  const [historyExpanded, setHistoryExpanded] = useState(true);
  const [expandedProjectIds, setExpandedProjectIds] = useState<Record<string, boolean>>({});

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
      [id]: prev[id] === undefined ? false : !prev[id],
    }));
  };

  const isProjectExpanded = (id: string) =>
    expandedProjectIds[id] === undefined ? true : expandedProjectIds[id];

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
      style={{ borderRightWidth: "var(--cds-ring-hairline)" }}
      className="cds-scroll-fade-y bg-surface-1 w-[282px] shrink-0 h-full border-r border-[var(--cds-border)] py-4 px-3 flex flex-col gap-5 overflow-y-auto"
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
          <div className="space-y-1.5 max-h-[172px] overflow-y-auto pr-0.5">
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
                for (const f of proj.folders) {
                  const h = historyMap.get(normPath(f.path));
                  if (h) {
                    projTotal += h.total;
                    projReviewed += h.reviewed;
                  }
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
                              {projTotal > 0 ? ` · ${projReviewed}/${projTotal}` : ""}
                            </div>
                          </div>
                        </button>
                        <div className="shrink-0 flex items-center gap-0.5 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity">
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
                          const hEntry = historyMap.get(pfNorm);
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
                                  <div className="flex items-center justify-between text-[12px]">
                                    <span className="text-[var(--cds-text-muted)] truncate max-w-[100px]">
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
                                <div
                                  className={`group/item rounded-lg px-1.5 py-1 flex items-center gap-1 ${
                                    isFolderActive
                                      ? "bg-[var(--cds-surface-2)] text-[var(--cds-text-primary)]"
                                      : "text-[var(--cds-text-secondary)] hover:bg-[var(--cds-alpha-1)]"
                                  }`}
                                >
                                  <button
                                    type="button"
                                    onClick={() => onOpenFolder(pf.path)}
                                    className="flex-1 min-w-0 text-left flex items-start gap-1.5 cursor-pointer"
                                    title={`${pf.path}${pf.note ? `\n备注: ${pf.note}` : ""}`}
                                  >
                                    <Folder className="w-3.5 h-3.5 shrink-0 mt-0.5 text-sky-400" />
                                    <div className="min-w-0 flex-1">
                                      <div className="text-[13px] font-medium truncate leading-snug">
                                        {displayLabel}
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
                                  <div className="shrink-0 flex items-center gap-0.5 opacity-0 group-hover/item:opacity-100 focus-within:opacity-100 transition-opacity">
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
          <div className="space-y-1.5 max-h-[168px] overflow-y-auto pr-0.5 pb-1">
            {history.length === 0 ? (
              <p className="px-2.5 py-1 text-[12.5px] text-[var(--cds-text-muted)] leading-relaxed">
                打开文件夹审片后会自动保存进度到此处。
              </p>
            ) : (
              history.map((entry) => {
                const hNorm = normPath(entry.path);
                const isActiveH = activeSingleNorm === hNorm;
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
                        <div className="flex items-center justify-between text-[12px]">
                          <span className="text-[var(--cds-text-muted)] truncate max-w-[105px]">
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
                          title={`${entry.path}${entry.note ? `\n备注: ${entry.note}` : ""}`}
                        >
                          <Folder
                            className={`w-3.5 h-3.5 shrink-0 mt-0.5 ${
                              isActiveH ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"
                            }`}
                          />
                          <div className="min-w-0 flex-1">
                            <div className="text-[13.5px] font-medium truncate leading-snug">
                              {displayLabel}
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
                        <div className="shrink-0 flex items-center gap-0.5 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity">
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
      </div>

      {/* Media Type Section */}
      <div className="space-y-1 border-t border-[var(--cds-alpha-2)] pt-3.5">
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
                className="cds-press w-full h-8.5 rounded-xl bg-[var(--cds-status-reject-bg)] hover:bg-rose-600 text-[var(--cds-status-reject)] hover:text-white text-[12.5px] font-medium flex items-center justify-center gap-1.5 cursor-pointer transition-colors"
              >
                <Trash2 className="w-4 h-4" />
                清理已去除 ({stats.reject}) 移入回收站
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

          <div className="flex items-center gap-1 pt-0.5">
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
          allTags.map((t) =>
            navBtn(
              tagFilter === t.name,
              () => setTagFilter(tagFilter === t.name ? null : t.name),
              <Tag className={`w-4 h-4 ${tagFilter === t.name ? "text-[var(--cds-text-accent)]" : "text-[var(--cds-text-muted)]"}`} />,
              t.name,
              t.count
            )
          )
        )}
      </div>

      {/* Cache Status Footer */}
      {cacheStats && (
        <div className="mt-auto pt-3.5 border-t border-[var(--cds-alpha-2)] px-2 space-y-2">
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
              className="cds-press w-full h-8 rounded-xl bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[12.5px] text-[var(--cds-text-secondary)] flex items-center justify-center gap-1.5 cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5" />
              清理缓存 ({cacheStats.file_count} 项)
            </button>
          )}
        </div>
      )}
    </aside>
  );
}
