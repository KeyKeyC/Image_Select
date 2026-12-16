import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  AlertTriangle,
  ArrowDownUp,
  BookOpen,
  Bot,
  Check,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Clock,
  FlipHorizontal2,
  FlipVertical2,
  FolderKanban,
  FolderOpen,
  FolderOutput,
  HardDriveDownload,
  HelpCircle,
  Loader2,
  Moon,
  PanelLeft,
  PanelRight,
  Presentation,
  Redo2,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Search,
  Settings,
  Sparkles,
  Sun,
  Undo2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  AiAssistantModal,
  DEFAULT_AI_CONFIG,
  isAiConfigReady,
  normalizeAiConfig,
} from "./components/AiAssistantModal";
import { ClientPresentationView } from "./components/ClientPresentationView";
import { CompareView } from "./components/CompareView";
import { ContextMenu, type ContextMenuState } from "./components/ContextMenu";
import { ExtractModal, type ExtractScope } from "./components/ExtractModal";
import { Filmstrip } from "./components/Filmstrip";
import {
  clearFocusOverlayCaches,
  FocusImageStage,
  FocusToolbarControls,
  getOrFetchFocusCropUrl,
  type PeakingColor,
  type PeakingSensitivity,
} from "./components/FocusImageStage";
import { GridView } from "./components/GridView";
import { IngestModal } from "./components/IngestModal";
import { InspectorPanel } from "./components/InspectorPanel";
import { CdsButton } from "./components/CdsButton";
import { VerticalPaneResizer } from "./components/ResizeHandle";
import { SegmentedControl } from "./components/SegmentedControl";
import { SettingsModal } from "./components/SettingsModal";
import { ShortcutsModal } from "./components/ShortcutsModal";
import { Sidebar } from "./components/Sidebar";
import { ToggleSwitch } from "./components/ToggleSwitch";
import { TrashConfirmModal } from "./components/TrashConfirmModal";
import { RelocateFolderModal } from "./components/RelocateFolderModal";
import {
  TutorialOverlay,
  type TutorialLiveStatus,
} from "./components/TutorialOverlay";
import {
  clearThumbUrlCache,
  seedHoverPreviewCache,
  seedThumbUrlCache,
} from "./components/MediaThumb";
import {
  buildGridDisplayEntries,
  detectBurstGroups,
} from "./utils/burst";
import { EXPOSURE_BOOST_FILTER, getColorLabelMeta } from "./utils/labels";
import { MOD_KEY } from "./utils/platform";
import {
  applyTransformAction,
  buildCssTransform,
  hasCustomTransform,
  normalizeRotation,
} from "./utils/transform";
import {
  DEFAULT_FOLDER_VIEW_PREFS,
  SORT_KEY_LABELS,
  buildViewScopeKey,
  loadFolderViewPrefs,
  saveFolderViewPrefs,
  sortMediaItems,
} from "./utils/viewPrefs";
import type {
  ActiveSubdirNode,
  AiApplyMode,
  AiBatchResult,
  AiBurstPickResult,
  AiConfig,
  AiProgress,
  AiReviewItemResult,
  CacheStats,
  ColorLabel,
  ExifBatchPayload,
  ExifPatchPayload,
  ExposureBoost,
  ExtractProgress,
  ExtractResult,
  FocusOverlayData,
  FolderLayout,
  GroupByKey,
  HistoryEntry as FolderHistoryEntry,
  IngestPrefs,
  LibraryStore,
  MediaItem,
  MediaStatus,
  MediaTypeFilter,
  PrewarmProgressPayload,
  Project,
  RelocateFolderResult,
  RelocateRequest,
  ScanProgress,
  SharpnessScore,
  SortDir,
  SortKey,
  StatusFilter,
  SubdirEntry,
  SubdirFilter,
  ThemeMode,
  TransformAction,
  TrashResult,
  VideoPreviewBatchPayload,
  ViewMode,
} from "./types";

const RECENT_DIRS_KEY = "image_select_recent_dirs";
const TUTORIAL_DONE_KEY = "image_select_tutorial_done";
const RECURSIVE_KEY = "image_select_recursive";
const SIDEBAR_WIDTH_KEY = "image_select_sidebar_width";
const INSPECTOR_WIDTH_KEY = "image_select_inspector_width";
const DEFAULT_SIDEBAR_W = 296;
const MIN_SIDEBAR_W = 236;
const MAX_SIDEBAR_W = 520;
const DEFAULT_INSPECTOR_W = 324;
const MIN_INSPECTOR_W = 268;
const MAX_INSPECTOR_W = 520;
const MIN_CENTER_W = 360;
const DEFAULT_INGEST_PREFS: IngestPrefs = {
  target_dir: "",
  backup_dir: "",
  enable_backup: false,
  layout: "date_project",
  incremental_skip: true,
  verify_after_copy: false,
  open_after_ingest: true,
  rename_template: "keep_original",
  creator: "",
  rights: "",
  headline: "",
};
const NAME_COLLATOR = new Intl.Collator("zh-CN", {
  numeric: true,
  sensitivity: "base",
});

function buildChangePayloads(
  list: MediaItem[],
  dirtySet: Set<string>,
  fallbackRootDir: string
) {
  return list
    .filter((i) => dirtySet.has(i.id))
    .map((i) => ({
      root_dir: i.root_dir || fallbackRootDir,
      id: i.id,
      dir_path: i.dir_path,
      base_name: i.base_name,
      media_type: i.media_type,
      jpg_path: i.jpg_path,
      raw_path: i.raw_path,
      video_path: i.video_path,
      status: i.status,
      rating: i.rating ?? 0,
      color_label: i.color_label ?? "",
      tags: i.tags,
      description: i.description,
      camera: i.camera ?? null,
      lens: i.lens ?? null,
      focal_length: i.focal_length ?? null,
      date_taken: i.date_taken ?? null,
      modified_ms: i.modified_ms,
      rotation: normalizeRotation(i.rotation),
      flip_h: Boolean(i.flip_h),
      flip_v: Boolean(i.flip_v),
    }));
}

function normPath(p: string): string {
  return p.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
}

function matchesSubdirFilter(itemDirPath: string, filter: SubdirFilter): boolean {
  const d = normPath(itemDirPath);
  const f = normPath(filter.path);
  if (!f) return true;
  if (filter.exact) return d === f;
  return d === f || d.startsWith(`${f}/`);
}

function compareRelPathsNatural(a: string, b: string): number {
  const ap = a.split("/");
  const bp = b.split("/");
  const len = Math.min(ap.length, bp.length);
  for (let i = 0; i < len; i++) {
    const cmp = NAME_COLLATOR.compare(ap[i], bp[i]);
    if (cmp !== 0) return cmp;
  }
  return ap.length - bp.length;
}

function folderBaseName(p: string): string {
  const cleaned = p.replace(/[\\/]+$/, "");
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

interface HistoryEntry {
  id: string;
  prevStatus: MediaStatus;
  nextStatus: MediaStatus;
  prevTags: string[];
  nextTags: string[];
  prevRating?: number;
  nextRating?: number;
  prevColor?: ColorLabel;
  nextColor?: ColorLabel;
  prevDescription?: string;
  nextDescription?: string;
  prevRotation?: number;
  nextRotation?: number;
  prevFlipH?: boolean;
  nextFlipH?: boolean;
  prevFlipV?: boolean;
  nextFlipV?: boolean;
}

const DRAG_DEADZONE = 4;
const MIN_SCALE = 1;
const MAX_SCALE = 5;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function getFormatLabel(item: MediaItem): string {
  if (item.media_type === "video") return "VIDEO";
  if (item.jpg_path && item.raw_path) return "JPG + RAW";
  if (item.raw_path) return "RAW";
  return "JPG";
}

function clamp(val: number, max: number): number {
  return Math.min(max, Math.max(-max, val));
}

export default function App() {
  const [theme, setTheme] = useState<ThemeMode>(() => {
    try {
      const saved = localStorage.getItem("image_select_theme");
      if (saved === "light" || saved === "dark") return saved;
    } catch {}
    return "dark";
  });
  const [showSidebar, setShowSidebar] = useState<boolean>(true);
  const [showInspector, setShowInspector] = useState<boolean>(true);
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem(SIDEBAR_WIDTH_KEY));
      if (Number.isFinite(saved) && saved >= MIN_SIDEBAR_W && saved <= MAX_SIDEBAR_W) {
        return saved;
      }
    } catch {}
    return DEFAULT_SIDEBAR_W;
  });
  const [inspectorWidth, setInspectorWidth] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem(INSPECTOR_WIDTH_KEY));
      if (Number.isFinite(saved) && saved >= MIN_INSPECTOR_W && saved <= MAX_INSPECTOR_W) {
        return saved;
      }
    } catch {}
    return DEFAULT_INSPECTOR_W;
  });
  const [windowWidth, setWindowWidth] = useState<number>(() =>
    typeof window !== "undefined" ? window.innerWidth : 1440
  );
  const dragStartSidebarWRef = useRef<number>(sidebarWidth);
  const dragStartInspectorWRef = useRef<number>(inspectorWidth);
  const [viewMode, setViewMode] = useState<ViewMode>("grid");
  const prevNonSingleViewRef = useRef<"grid" | "compare">("grid");
  useEffect(() => {
    if (viewMode === "grid" || viewMode === "compare") {
      prevNonSingleViewRef.current = viewMode;
    }
  }, [viewMode]);

  const [activePaths, setActivePaths] = useState<string[]>([]);
  const [activeProjectId, setActiveProjectId] = useState<string | null>(null);
  const rootDir = activePaths[0] ?? "";
  const [recursive, setRecursive] = useState<boolean>(() => {
    try {
      const saved = localStorage.getItem(RECURSIVE_KEY);
      if (saved === "false") return false;
    } catch {}
    return true;
  });
  const [subdirFilter, setSubdirFilter] = useState<SubdirFilter | null>(null);
  const subdirFilterRef = useRef<SubdirFilter | null>(subdirFilter);
  subdirFilterRef.current = subdirFilter;
  const [projectSubdirsMap, setProjectSubdirsMap] = useState<
    Record<string, SubdirEntry[]>
  >({});
  const checkedSubdirsSigRef = useRef<string>("");
  const [items, setItems] = useState<MediaItem[]>([]);
  const itemsRef = useRef<MediaItem[]>(items);
  itemsRef.current = items;
  const [loading, setLoading] = useState<boolean>(false);
  const [scanProgress, setScanProgress] = useState<{
    scanned: number;
    dirName: string;
  } | null>(null);
  const [prewarmProgress, setPrewarmProgress] = useState<{
    loaded: number;
    total: number;
    done: boolean;
  } | null>(null);
  const loadSessionRef = useRef<number>(0);
  const prewarmHideTimerRef = useRef<number | null>(null);
  const checkedPathsSigRef = useRef<string>("");
  const [missingPaths, setMissingPaths] = useState<Set<string>>(() => new Set());
  const [relocateRequest, setRelocateRequest] = useState<RelocateRequest | null>(
    null
  );
  const [errorMsg, setErrorMsg] = useState<string>("");
  const [isDragOver, setIsDragOver] = useState<boolean>(false);

  const [typeFilter, setTypeFilter] = useState<MediaTypeFilter>("all");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  const [ratingFilter, setRatingFilter] = useState<number>(0);
  const [colorFilter, setColorFilter] = useState<ColorLabel>("");
  const [cameraFilter, setCameraFilter] = useState<string>("");
  const [lensFilter, setLensFilter] = useState<string>("");
  const [dateFilter, setDateFilter] = useState<string>("");
  const [searchQuery, setSearchQuery] = useState<string>("");
  const [ftsIds, setFtsIds] = useState<Set<string> | null>(null);

  const [sortKey, setSortKey] = useState<SortKey>(DEFAULT_FOLDER_VIEW_PREFS.sortKey);
  const [sortDir, setSortDir] = useState<SortDir>(DEFAULT_FOLDER_VIEW_PREFS.sortDir);
  const [groupBy, setGroupBy] = useState<GroupByKey>(DEFAULT_FOLDER_VIEW_PREFS.groupBy);
  const sortKeyRef = useRef<SortKey>(sortKey);
  sortKeyRef.current = sortKey;
  const sortDirRef = useRef<SortDir>(sortDir);
  sortDirRef.current = sortDir;
  const groupByRef = useRef<GroupByKey>(groupBy);
  groupByRef.current = groupBy;

  const viewScopeKey = useMemo(
    () => buildViewScopeKey(activeProjectId, activePaths, subdirFilter),
    [activeProjectId, activePaths, subdirFilter],
  );
  const viewScopeKeyRef = useRef<string>(viewScopeKey);
  viewScopeKeyRef.current = viewScopeKey;

  useEffect(() => {
    const saved = loadFolderViewPrefs(viewScopeKey);
    setSortKey(saved.sortKey);
    setSortDir(saved.sortDir);
    setGroupBy(saved.groupBy);
    sortKeyRef.current = saved.sortKey;
    sortDirRef.current = saved.sortDir;
    groupByRef.current = saved.groupBy;
  }, [viewScopeKey]);

  const handleChangeSortKey = useCallback((nextSortKey: SortKey) => {
    setSortKey(nextSortKey);
    sortKeyRef.current = nextSortKey;
    saveFolderViewPrefs(viewScopeKeyRef.current, {
      sortKey: nextSortKey,
      sortDir: sortDirRef.current,
      groupBy: groupByRef.current,
    });
  }, []);

  const handleToggleSortDir = useCallback(() => {
    const nextDir: SortDir = sortDirRef.current === "asc" ? "desc" : "asc";
    setSortDir(nextDir);
    sortDirRef.current = nextDir;
    saveFolderViewPrefs(viewScopeKeyRef.current, {
      sortKey: sortKeyRef.current,
      sortDir: nextDir,
      groupBy: groupByRef.current,
    });
  }, []);

  const handleChangeGroupBy = useCallback((nextGroupBy: GroupByKey) => {
    setGroupBy(nextGroupBy);
    groupByRef.current = nextGroupBy;
    saveFolderViewPrefs(viewScopeKeyRef.current, {
      sortKey: sortKeyRef.current,
      sortDir: sortDirRef.current,
      groupBy: nextGroupBy,
    });
  }, []);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;
  const activePathsRef = useRef<string[]>(activePaths);
  activePathsRef.current = activePaths;
  const activeProjectIdRef = useRef<string | null>(activeProjectId);
  activeProjectIdRef.current = activeProjectId;

  const [gridScrollResetKey, setGridScrollResetKey] = useState<number>(0);
  const [gridJumpTrigger, setGridJumpTrigger] = useState<number>(0);
  const [resumePrompt, setResumePrompt] = useState<{
    itemId: string;
    itemName: string;
    index: number;
    total: number;
  } | null>(null);
  const suppressLastPosRef = useRef<boolean>(false);
  const initialAutoIdRef = useRef<string | null>(null);
  const lastPosTimerRef = useRef<number | null>(null);
  const [xmpSyncEnabled, setXmpSyncEnabled] = useState<boolean>(true);
  const [toastMsg, setToastMsg] = useState<string | null>(null);
  const [autoAdvance, setAutoAdvance] = useState<boolean>(true);
  const [rawPreviewMap, setRawPreviewMap] = useState<Record<string, string>>(
    {}
  );
  const [imgLoaded, setImgLoaded] = useState<boolean>(true);
  const [videoUnsupported, setVideoUnsupported] = useState<boolean>(false);

  // Affine Pan/Zoom state
  const [scale, setScale] = useState<number>(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [isDragging, setIsDragging] = useState<boolean>(false);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const justResetZoomAtRef = useRef<number>(0);
  const dragRef = useRef<{
    active: boolean;
    moved: boolean;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
  }>({ active: false, moved: false, startX: 0, startY: 0, origX: 0, origY: 0 });

  // Extract & Ingest & AI modal state
  const [showExtractModal, setShowExtractModal] = useState<boolean>(false);
  const [showIngestModal, setShowIngestModal] = useState<boolean>(false);
  const [showAiModal, setShowAiModal] = useState<boolean>(false);
  const [aiModalInitialTab, setAiModalInitialTab] = useState<
    "review" | "config"
  >("review");
  const [aiRunning, setAiRunning] = useState<boolean>(false);
  const [aiProgress, setAiProgress] = useState<AiProgress | null>(null);
  const [aiResultsMap, setAiResultsMap] = useState<
    Record<string, AiReviewItemResult>
  >({});
  const [aiBurstPick, setAiBurstPick] = useState<AiBurstPickResult | null>(null);
  const [aiBurstLoading, setAiBurstLoading] = useState<boolean>(false);

  // Focus Peaking + AF Point + Zebra + Exposure Preview Boost state
  const [focusAssistOn, setFocusAssistOn] = useState<boolean>(false);
  const [showFocusPeaking, setShowFocusPeaking] = useState<boolean>(true);
  const [showAfBoxes, setShowAfBoxes] = useState<boolean>(true);
  const [peakingColor, setPeakingColor] = useState<PeakingColor>("red");
  const [peakingSensitivity, setPeakingSensitivity] =
    useState<PeakingSensitivity>("medium");
  const [showExposureZebra, setShowExposureZebra] = useState<boolean>(false);
  const [exposureBoost, setExposureBoost] = useState<ExposureBoost>(0);
  const [showLoupe, setShowLoupe] = useState<boolean>(false);
  const [showCloseupStrip, setShowCloseupStrip] = useState<boolean>(false);
  const [closeupUrl, setCloseupUrl] = useState<string | null>(null);
  const [clientMode, setClientMode] = useState<boolean>(false);
  const [pendingTrashItems, setPendingTrashItems] = useState<MediaItem[] | null>(
    null
  );
  const [trashing, setTrashing] = useState<boolean>(false);
  const [burstStackingOn, setBurstStackingOn] = useState<boolean>(false);
  const [onlyShowBursts, setOnlyShowBursts] = useState<boolean>(false);
  const [expandedBursts, setExpandedBursts] = useState<Record<string, boolean>>(
    {}
  );
  const [sharpnessMap, setSharpnessMap] = useState<
    Record<string, SharpnessScore>
  >({});
  const [analyzingSharpness, setAnalyzingSharpness] = useState<boolean>(false);
  const gridColsRef = useRef<number>(4);
  const [activeFocusMeta, setActiveFocusMeta] =
    useState<FocusOverlayData | null>(null);

  const cyclePeakingSensitivity = useCallback(() => {
    setPeakingSensitivity((prev) =>
      prev === "medium" ? "high" : prev === "high" ? "low" : "medium"
    );
  }, []);

  const cycleExposureBoost = useCallback(() => {
    setExposureBoost((prev) => (prev === 0 ? 1 : prev === 1 ? 2 : 0));
  }, []);
  const [extractScope, setExtractScope] = useState<ExtractScope>("keep_all");
  const [extractDir, setExtractDir] = useState<string>("");
  const [extractMode, setExtractMode] = useState<"copy" | "move">("copy");
  const [rawOption, setRawOption] = useState<"both" | "jpg_only" | "raw_only">(
    "both"
  );
  const [folderLayout, setFolderLayout] = useState<FolderLayout>("flat");
  const [cacheStats, setCacheStats] = useState<CacheStats | null>(null);
  const [library, setLibrary] = useState<LibraryStore>({
    history: [],
    projects: [],
  });
  const libraryRef = useRef<LibraryStore>(library);
  const [undoStack, setUndoStack] = useState<HistoryEntry[][]>([]);
  const [redoStack, setRedoStack] = useState<HistoryEntry[][]>([]);
  const [showShortcuts, setShowShortcuts] = useState<boolean>(false);
  const [showSettings, setShowSettings] = useState<boolean>(false);
  const [showTutorial, setShowTutorial] = useState<boolean>(false);
  const [tutorialStep, setTutorialStep] = useState<number>(0);
  const [sampleLoading, setSampleLoading] = useState<boolean>(false);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const [cardMinWidth, setCardMinWidth] = useState<number>(() => {
    try {
      const saved = Number(localStorage.getItem("image_select_card_width"));
      return saved >= 136 && saved <= 260 ? saved : 178;
    } catch {
      return 178;
    }
  });
  const [extracting, setExtracting] = useState<boolean>(false);
  const [extractProgress, setExtractProgress] =
    useState<ExtractProgress | null>(null);
  const [extractResult, setExtractResult] = useState<ExtractResult | null>(
    null
  );

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const tagInputRef = useRef<HTMLInputElement | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const saveLibTimerRef = useRef<number | null>(null);
  const dirtyIdsRef = useRef<Set<string>>(new Set());
  const toastTimerRef = useRef<number | null>(null);
  const latestItemsRef = useRef<MediaItem[]>(items);
  latestItemsRef.current = items;
  const saveTargetRef = useRef<{ rootDir: string; syncXmp: boolean }>({
    rootDir,
    syncXmp: xmpSyncEnabled,
  });
  saveTargetRef.current = { rootDir, syncXmp: xmpSyncEnabled };

  const flushPendingSaves = useCallback(async () => {
    const dirtySet = new Set(dirtyIdsRef.current);
    dirtyIdsRef.current.clear();
    if (saveTimerRef.current) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    if (saveLibTimerRef.current) {
      window.clearTimeout(saveLibTimerRef.current);
      saveLibTimerRef.current = null;
      invoke("save_library", { store: libraryRef.current }).catch((err) =>
        console.error("Failed to flush library:", err)
      );
    }
    if (dirtySet.size > 0) {
      const { rootDir: targetRoot, syncXmp: targetSyncXmp } =
        saveTargetRef.current;
      const changes = buildChangePayloads(
        latestItemsRef.current,
        dirtySet,
        targetRoot
      );
      if (changes.length > 0) {
        try {
          await invoke("save_item_changes", {
            dirPath: targetRoot || null,
            changes,
            syncXmp: targetSyncXmp,
          });
        } catch (err) {
          console.error("Failed to flush changes:", err);
        }
      }
    }
  }, []);

  useEffect(() => {
    const onUnload = () => {
      void flushPendingSaves();
    };
    window.addEventListener("beforeunload", onUnload);
    window.addEventListener("pagehide", onUnload);
    return () => {
      window.removeEventListener("beforeunload", onUnload);
      window.removeEventListener("pagehide", onUnload);
    };
  }, [flushPendingSaves]);

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToastMsg(null), 2600);
  }, []);

  const persistLibrary = useCallback(
    (nextStore: LibraryStore, immediate = true) => {
      libraryRef.current = nextStore;
      setLibrary(nextStore);
      if (saveLibTimerRef.current) {
        window.clearTimeout(saveLibTimerRef.current);
        saveLibTimerRef.current = null;
      }
      if (immediate) {
        invoke("save_library", { store: nextStore }).catch((err) =>
          console.error("Failed to save library:", err)
        );
      } else {
        saveLibTimerRef.current = window.setTimeout(() => {
          saveLibTimerRef.current = null;
          invoke("save_library", { store: libraryRef.current }).catch((err) =>
            console.error("Failed to save library:", err)
          );
        }, 280);
      }
    },
    []
  );

  useEffect(() => {
    invoke<LibraryStore>("load_library")
      .then((store) => {
        let next = store;
        if (store.history.length === 0) {
          try {
            const raw = localStorage.getItem(RECENT_DIRS_KEY);
            const old: string[] = raw ? JSON.parse(raw) : [];
            if (Array.isArray(old) && old.length > 0) {
              next = {
                ...store,
                history: old.map((p, idx) => ({
                  path: p,
                  note: "",
                  total: 0,
                  reviewed: 0,
                  kept: 0,
                  last_opened_ms: Date.now() - idx * 1000,
                })),
              };
              invoke("save_library", { store: next }).catch(() => {});
            }
          } catch {}
        }
        libraryRef.current = next;
        setLibrary(next);

        let doneLocal = false;
        try {
          doneLocal = localStorage.getItem(TUTORIAL_DONE_KEY) === "1";
        } catch {}
        if (!next.tutorial_completed && !doneLocal) {
          setTutorialStep(0);
          setShowTutorial(true);
        }
      })
      .catch(() => {
        try {
          if (localStorage.getItem(TUTORIAL_DONE_KEY) !== "1") {
            setTutorialStep(0);
            setShowTutorial(true);
          }
        } catch {}
      });
  }, []);

  const syncHistoryProgress = useCallback(
    (
      folderPaths: string[],
      mediaItems: MediaItem[],
      updateTimestamp: boolean,
      immediateSave: boolean
    ) => {
      if (folderPaths.length === 0) return;
      const cur = libraryRef.current;
      const now = Date.now();
      const nextHistory = [...cur.history];

      for (const folderPath of folderPaths) {
        const nPath = normPath(folderPath);
        const scoped = mediaItems.filter(
          (i) => normPath(i.root_dir || folderPath) === nPath
        );
        const total = scoped.length;
        const reviewed = scoped.filter((i) => i.status !== "pending").length;
        const kept = scoped.filter((i) => i.status === "keep").length;

        const existingIdx = nextHistory.findIndex(
          (h) => normPath(h.path) === nPath
        );
        const prevNote = existingIdx >= 0 ? nextHistory[existingIdx].note : "";
        const prevTs =
          existingIdx >= 0 ? nextHistory[existingIdx].last_opened_ms : now;
        const prevLastId =
          existingIdx >= 0 ? (nextHistory[existingIdx].last_item_id ?? null) : null;
        const prevLastName =
          existingIdx >= 0 ? (nextHistory[existingIdx].last_item_name ?? null) : null;
        const updatedEntry: FolderHistoryEntry = {
          path: existingIdx >= 0 ? nextHistory[existingIdx].path : folderPath,
          note: prevNote,
          total,
          reviewed,
          kept,
          last_opened_ms: updateTimestamp ? now : prevTs,
          last_item_id: prevLastId,
          last_item_name: prevLastName,
        };
        if (existingIdx >= 0) {
          nextHistory[existingIdx] = updatedEntry;
        } else {
          nextHistory.unshift(updatedEntry);
        }
      }

      nextHistory.sort((a, b) => b.last_opened_ms - a.last_opened_ms);
      persistLibrary({ ...cur, history: nextHistory }, immediateSave);
    },
    [persistLibrary]
  );

  const refreshMissingPaths = useCallback((store: LibraryStore, force = false) => {
    const unique = Array.from(
      new Set(
        [
          ...store.history.map((h) => h.path),
          ...store.projects.flatMap((p) => p.folders.map((f) => f.path)),
        ]
          .map((p) => p.trim())
          .filter(Boolean)
      )
    );
    const sig = unique.map(normPath).sort().join("|");
    if (!force && sig === checkedPathsSigRef.current) return;
    checkedPathsSigRef.current = sig;

    if (unique.length === 0) {
      setMissingPaths(new Set());
      return;
    }
    invoke<Record<string, boolean>>("check_paths_exist", { paths: unique })
      .then((res) => {
        const nextMissing = new Set<string>();
        for (const [p, exists] of Object.entries(res)) {
          if (!exists) nextMissing.add(normPath(p));
        }
        setMissingPaths(nextMissing);
      })
      .catch(() => {});
  }, []);

  const refreshProjectSubdirs = useCallback(
    (store: LibraryStore, force = false) => {
      const unique = Array.from(
        new Set(
          store.projects
            .flatMap((p) => p.folders.map((f) => f.path))
            .map((p) => p.trim())
            .filter(Boolean)
        )
      );
      const sig = unique.map(normPath).sort().join("|");
      if (!force && sig === checkedSubdirsSigRef.current) return;
      checkedSubdirsSigRef.current = sig;

      if (unique.length === 0) {
        setProjectSubdirsMap({});
        return;
      }
      invoke<Record<string, SubdirEntry[]>>("list_subdirectories_batch", {
        paths: unique,
      })
        .then((res) => {
          const nextMap: Record<string, SubdirEntry[]> = {};
          for (const [rawPath, entries] of Object.entries(res)) {
            nextMap[normPath(rawPath)] = entries;
          }
          setProjectSubdirsMap(nextMap);
        })
        .catch(() => {});
    },
    []
  );

  useEffect(() => {
    refreshMissingPaths(library, false);
    refreshProjectSubdirs(library, false);
  }, [library.history, library.projects, refreshMissingPaths, refreshProjectSubdirs]);

  useEffect(() => {
    const onFocus = () => {
      refreshMissingPaths(libraryRef.current, true);
      refreshProjectSubdirs(libraryRef.current, true);
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshMissingPaths, refreshProjectSubdirs]);

  useEffect(() => {
    try {
      localStorage.setItem(RECURSIVE_KEY, String(recursive));
    } catch {}
  }, [recursive]);

  useEffect(() => {
    try {
      localStorage.setItem(SIDEBAR_WIDTH_KEY, String(sidebarWidth));
    } catch {}
  }, [sidebarWidth]);

  useEffect(() => {
    try {
      localStorage.setItem(INSPECTOR_WIDTH_KEY, String(inspectorWidth));
    } catch {}
  }, [inspectorWidth]);

  useEffect(() => {
    const onResize = () => setWindowWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const { effectiveSidebarWidth, effectiveInspectorWidth } = useMemo(() => {
    const available = Math.max(0, windowWidth - MIN_CENTER_W);
    const wantedLeft = showSidebar ? sidebarWidth : 0;
    const wantedRight = showInspector ? inspectorWidth : 0;
    if (wantedLeft + wantedRight <= available || wantedLeft + wantedRight === 0) {
      return {
        effectiveSidebarWidth: wantedLeft,
        effectiveInspectorWidth: wantedRight,
      };
    }
    if (showSidebar && showInspector) {
      const ratio = available / (wantedLeft + wantedRight);
      const clampedLeft = Math.max(180, Math.floor(wantedLeft * ratio));
      const clampedRight = Math.max(180, available - clampedLeft);
      return {
        effectiveSidebarWidth: clampedLeft,
        effectiveInspectorWidth: clampedRight,
      };
    }
    if (showSidebar) {
      return {
        effectiveSidebarWidth: Math.max(180, available),
        effectiveInspectorWidth: 0,
      };
    }
    return {
      effectiveSidebarWidth: 0,
      effectiveInspectorWidth: Math.max(180, available),
    };
  }, [windowWidth, showSidebar, showInspector, sidebarWidth, inspectorWidth]);

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const u1 = await listen<ScanProgress>("scan-progress", (event) => {
        if (disposed || event.payload.session_id !== loadSessionRef.current) return;
        setScanProgress({
          scanned: event.payload.scanned_files,
          dirName: event.payload.dir_name,
        });
      });
      if (disposed) {
        u1();
        return;
      }
      unlisteners.push(u1);

      const u2 = await listen<PrewarmProgressPayload>(
        "prewarm-progress",
        (event) => {
          if (disposed || event.payload.session_id !== loadSessionRef.current) {
            return;
          }
          if (event.payload.thumb_entries.length > 0) {
            seedThumbUrlCache(event.payload.thumb_entries);
          }
          if (prewarmHideTimerRef.current) {
            window.clearTimeout(prewarmHideTimerRef.current);
            prewarmHideTimerRef.current = null;
          }
          if (event.payload.total <= 0) {
            setPrewarmProgress(null);
            return;
          }
          setPrewarmProgress({
            loaded: event.payload.loaded,
            total: event.payload.total,
            done: event.payload.done,
          });
          if (event.payload.done) {
            prewarmHideTimerRef.current = window.setTimeout(() => {
              setPrewarmProgress(null);
              prewarmHideTimerRef.current = null;
            }, 1600);
          }
        }
      );
      if (disposed) {
        u2();
        return;
      }
      unlisteners.push(u2);

      const u3 = await listen<ExifBatchPayload>("exif-batch-ready", (event) => {
        if (disposed || event.payload.session_id !== loadSessionRef.current) return;
        const patchMap = new Map<string, ExifPatchPayload>();
        for (const p of event.payload.patches) {
          patchMap.set(p.id, p);
        }
        if (patchMap.size === 0) return;
        setItems((prev) =>
          prev.map((item) => {
            const patch = patchMap.get(item.id);
            if (!patch) return item;
            return {
              ...item,
              camera: patch.camera ?? item.camera ?? null,
              lens: patch.lens ?? item.lens ?? null,
              focal_length: patch.focal_length ?? item.focal_length ?? null,
              date_taken: patch.date_taken ?? item.date_taken ?? null,
            };
          })
        );
      });
      if (disposed) {
        u3();
        return;
      }
      unlisteners.push(u3);

      const u4 = await listen<VideoPreviewBatchPayload>(
        "video-preview-ready",
        (event) => {
          if (disposed || event.payload.session_id !== loadSessionRef.current) {
            return;
          }
          if (event.payload.entries.length > 0) {
            seedHoverPreviewCache(event.payload.entries);
          }
        }
      );
      if (disposed) {
        u4();
        return;
      }
      unlisteners.push(u4);
    };

    setup();
      return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
      if (prewarmHideTimerRef.current) {
        window.clearTimeout(prewarmHideTimerRef.current);
        prewarmHideTimerRef.current = null;
      }
      if (lastPosTimerRef.current) {
        window.clearTimeout(lastPosTimerRef.current);
        lastPosTimerRef.current = null;
      }
    };
  }, []);

  const commitLastPosition = useCallback(
    (
      itemId: string,
      itemName: string,
      paths: string[],
      projId: string | null,
      immediate: boolean
    ) => {
      if (!itemId || paths.length === 0) return;
      const cur = libraryRef.current;
      if (projId) {
        const idx = cur.projects.findIndex((p) => p.id === projId);
        if (idx < 0) return;
        const existing = cur.projects[idx];
        if (
          existing.last_item_id === itemId &&
          existing.last_item_name === itemName
        ) {
          return;
        }
        const nextProjects = cur.projects.map((p) =>
          p.id === projId
            ? { ...p, last_item_id: itemId, last_item_name: itemName }
            : p
        );
        persistLibrary({ ...cur, projects: nextProjects }, immediate);
      } else if (paths.length === 1) {
        const targetNorm = normPath(paths[0]);
        const idx = cur.history.findIndex((h) => normPath(h.path) === targetNorm);
        if (idx < 0) return;
        const existing = cur.history[idx];
        if (
          existing.last_item_id === itemId &&
          existing.last_item_name === itemName
        ) {
          return;
        }
        const nextHistory = cur.history.map((h) =>
          normPath(h.path) === targetNorm
            ? { ...h, last_item_id: itemId, last_item_name: itemName }
            : h
        );
        persistLibrary({ ...cur, history: nextHistory }, immediate);
      }
    },
    [persistLibrary]
  );

  useEffect(() => {
    if (!selectedId || activePaths.length === 0) return;
    if (suppressLastPosRef.current) {
      if (selectedId === initialAutoIdRef.current) {
        return;
      }
      suppressLastPosRef.current = false;
      setResumePrompt(null);
    }
    const targetItem = itemsRef.current.find((i) => i.id === selectedId);
    if (!targetItem) return;

    if (lastPosTimerRef.current) {
      window.clearTimeout(lastPosTimerRef.current);
      lastPosTimerRef.current = null;
    }
    const snapPaths = [...activePaths];
    const snapProjId = activeProjectId;
    const snapName = targetItem.base_name;
    lastPosTimerRef.current = window.setTimeout(() => {
      lastPosTimerRef.current = null;
      commitLastPosition(selectedId, snapName, snapPaths, snapProjId, false);
    }, 350);
  }, [selectedId, activePaths, activeProjectId, commitLastPosition]);

  useEffect(() => {
    const root = document.documentElement;
    root.classList.add("cds-root");
    root.setAttribute("data-mode", theme);
    root.setAttribute("data-theme", theme);
    root.setAttribute("data-density", "comfortable");
    root.setAttribute("data-platform", "desktop");
    root.classList.toggle("dark", theme === "dark");
    try {
      localStorage.setItem("image_select_theme", theme);
    } catch {}
  }, [theme]);

  useEffect(() => {
    const syncActive = () => {
      document.documentElement.setAttribute(
        "data-window-active",
        document.hasFocus() ? "true" : "false"
      );
    };
    syncActive();
    window.addEventListener("focus", syncActive);
    window.addEventListener("blur", syncActive);
    return () => {
      window.removeEventListener("focus", syncActive);
      window.removeEventListener("blur", syncActive);
    };
  }, []);

  const resetZoom = useCallback(() => {
    setScale(1);
    setPan({ x: 0, y: 0 });
  }, []);

  // SQLite FTS5 Search query
  useEffect(() => {
    const q = searchQuery.trim();
    if (!q || activePaths.length === 0) {
      setFtsIds(null);
      return;
    }
    const timer = window.setTimeout(() => {
      invoke<string[]>("search_fts", { dirPaths: activePaths, query: q })
        .then((ids) => setFtsIds(new Set(ids)))
        .catch(() => setFtsIds(null));
    }, 100);
    return () => window.clearTimeout(timer);
  }, [searchQuery, activePaths]);

  // Listen to extract-progress and ai-review-progress events
  useEffect(() => {
    let unlistenExtract: (() => void) | undefined;
    let unlistenAi: (() => void) | undefined;
    listen<ExtractProgress>("extract-progress", (ev) => {
      setExtractProgress(ev.payload);
    }).then((fn) => {
      unlistenExtract = fn;
    });
    listen<AiProgress>("ai-review-progress", (ev) => {
      setAiProgress(ev.payload);
    }).then((fn) => {
      unlistenAi = fn;
    });
    return () => {
      unlistenExtract?.();
      unlistenAi?.();
    };
  }, []);

  const scopedItems = useMemo(() => {
    if (!subdirFilter) return items;
    return items.filter((i) => matchesSubdirFilter(i.dir_path, subdirFilter));
  }, [items, subdirFilter]);

  const { liveSubdirStatsMap, activeSubdirs } = useMemo(() => {
    const statsMap: Record<
      string,
      { total: number; reviewed: number; kept: number; direct: number; samplePath: string }
    > = {};

    const bump = (key: string, samplePath: string, item: MediaItem, isDirect: boolean) => {
      let entry = statsMap[key];
      if (!entry) {
        entry = { total: 0, reviewed: 0, kept: 0, direct: 0, samplePath };
        statsMap[key] = entry;
      }
      entry.total += 1;
      if (item.status !== "pending") entry.reviewed += 1;
      if (item.status === "keep") entry.kept += 1;
      if (isDirect) entry.direct += 1;
    };

    for (const item of items) {
      const rootRaw = (item.root_dir || activePaths[0] || "").replace(/[\\/]+$/, "");
      const rootN = normPath(rootRaw);
      const dirClean = item.dir_path.replace(/[\\/]+$/, "");
      const dirN = normPath(dirClean);
      bump(dirN, dirClean, item, true);

      if (rootN && dirN !== rootN && dirN.startsWith(`${rootN}/`)) {
        let cur = dirClean;
        while (cur) {
          const sepIdx = Math.max(cur.lastIndexOf("\\"), cur.lastIndexOf("/"));
          if (sepIdx <= 0) break;
          const parent = cur.slice(0, sepIdx);
          const pNorm = normPath(parent);
          if (pNorm !== rootN && !pNorm.startsWith(`${rootN}/`)) break;
          bump(pNorm, parent, item, false);
          if (pNorm === rootN) break;
          cur = parent;
        }
      }
    }

    const nodes: ActiveSubdirNode[] = [];
    const multiRoot = activePaths.length > 1;

    for (const rawRoot of activePaths) {
      const rootClean = rawRoot.replace(/[\\/]+$/, "");
      const rootN = normPath(rootClean);
      const rootStat = statsMap[rootN] ?? {
        total: 0,
        reviewed: 0,
        kept: 0,
        direct: 0,
        samplePath: rootClean,
      };

      const children: ActiveSubdirNode[] = [];
      for (const [k, st] of Object.entries(statsMap)) {
        if (!k.startsWith(`${rootN}/`)) continue;
        const origClean = st.samplePath.replace(/[\\/]+$/, "");
        const rel = origClean
          .slice(rootClean.length)
          .replace(/^[\\/]+/, "")
          .replace(/\\/g, "/");
        if (!rel) continue;
        const parts = rel.split("/").filter(Boolean);
        children.push({
          path: st.samplePath,
          name: parts[parts.length - 1] || rel,
          rel_path: rel,
          depth: multiRoot ? parts.length + 1 : parts.length,
          total: st.total,
          reviewed: st.reviewed,
          kept: st.kept,
        });
      }
      children.sort((a, b) => compareRelPathsNatural(a.rel_path, b.rel_path));

      if (multiRoot) {
        if (rootStat.total > 0 || children.length > 0) {
          nodes.push({
            path: rootClean,
            name: folderBaseName(rootClean),
            rel_path: ".",
            depth: 1,
            total: rootStat.total,
            reviewed: rootStat.reviewed,
            kept: rootStat.kept,
          });
          nodes.push(...children);
        }
      } else if (children.length > 0) {
        if (rootStat.direct > 0) {
          const directItems = items.filter((i) => normPath(i.dir_path) === rootN);
          nodes.push({
            path: rootClean,
            name: "根目录（直属文件）",
            rel_path: ".",
            depth: 1,
            total: directItems.length,
            reviewed: directItems.filter((i) => i.status !== "pending").length,
            kept: directItems.filter((i) => i.status === "keep").length,
            exact: true,
          });
        }
        nodes.push(...children);
      }
    }

    const plainStatsMap: Record<
      string,
      { total: number; reviewed: number; kept: number; direct: number }
    > = {};
    for (const [k, v] of Object.entries(statsMap)) {
      plainStatsMap[k] = {
        total: v.total,
        reviewed: v.reviewed,
        kept: v.kept,
        direct: v.direct,
      };
    }

    return { liveSubdirStatsMap: plainStatsMap, activeSubdirs: nodes };
  }, [items, activePaths]);

  const cameraOptions = useMemo(() => {
    const set = new Set<string>();
    for (const item of scopedItems) {
      if (item.camera?.trim()) set.add(item.camera.trim());
    }
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  }, [scopedItems]);

  const lensOptions = useMemo(() => {
    const set = new Set<string>();
    for (const item of scopedItems) {
      const label = item.lens?.trim() || item.focal_length?.trim();
      if (label) set.add(label);
    }
    return Array.from(set).sort((a, b) => NAME_COLLATOR.compare(a, b));
  }, [scopedItems]);

  const dateOptions = useMemo(() => {
    const set = new Set<string>();
    for (const item of scopedItems) {
      const raw = item.date_taken?.trim();
      if (raw && raw.length >= 10) {
        set.add(raw.slice(0, 10).replace(/:/g, "-"));
      }
    }
    return Array.from(set).sort((a, b) => b.localeCompare(a));
  }, [scopedItems]);

  const resetAllFilters = useCallback(() => {
    setSubdirFilter(null);
    setTypeFilter("all");
    setStatusFilter("all");
    setTagFilter(null);
    setRatingFilter(0);
    setColorFilter("");
    setCameraFilter("");
    setLensFilter("");
    setDateFilter("");
    setSearchQuery("");
  }, []);

  const handleSelectSubdirFilter = useCallback(
    (next: SubdirFilter | null) => {
      setSubdirFilter(next);
      const curList = itemsRef.current;
      const subset = sortMediaItems(
        next ? curList.filter((i) => matchesSubdirFilter(i.dir_path, next)) : curList,
        sortKeyRef.current,
        sortDirRef.current
      );
      if (subset.length > 0 && (!selectedIdRef.current || !subset.some((i) => i.id === selectedIdRef.current))) {
        setSelectedId(subset[0].id);
        setSelectedIds([subset[0].id]);
        resetZoom();
      }
      setGridScrollResetKey((k) => k + 1);
    },
    [resetZoom]
  );

  const filteredItems = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const list = scopedItems.filter((item) => {
      if (typeFilter !== "all" && item.media_type !== typeFilter) return false;
      if (statusFilter !== "all" && item.status !== statusFilter) return false;
      if (tagFilter && !item.tags.includes(tagFilter)) return false;
      if (ratingFilter > 0 && (item.rating ?? 0) < ratingFilter) return false;
      if (colorFilter !== "" && (item.color_label ?? "") !== colorFilter) {
        return false;
      }
      if (cameraFilter && item.camera?.trim() !== cameraFilter) return false;
      if (lensFilter) {
        const label = item.lens?.trim() || item.focal_length?.trim() || "";
        if (label !== lensFilter) return false;
      }
      if (dateFilter) {
        const dt = item.date_taken?.trim().slice(0, 10).replace(/:/g, "-") ?? "";
        if (dt !== dateFilter) return false;
      }
      if (q) {
        if (ftsIds) {
          if (!ftsIds.has(item.id)) return false;
        } else {
          const hay = `${item.base_name} ${item.tags.join(" ")} ${
            item.description
          }`.toLowerCase();
          if (!hay.includes(q)) return false;
        }
      }
      return true;
    });

    return sortMediaItems(list, sortKey, sortDir);
  }, [
    scopedItems,
    typeFilter,
    statusFilter,
    tagFilter,
    ratingFilter,
    colorFilter,
    cameraFilter,
    lensFilter,
    dateFilter,
    searchQuery,
    ftsIds,
    sortKey,
    sortDir,
  ]);

  const burstInfo = useMemo(() => detectBurstGroups(items), [items]);

  const displayGridEntries = useMemo(
    () =>
      buildGridDisplayEntries(
        filteredItems,
        burstStackingOn,
        expandedBursts,
        burstInfo.byItemId,
        sharpnessMap,
        onlyShowBursts,
      ),
    [filteredItems, burstStackingOn, expandedBursts, burstInfo.byItemId, sharpnessMap, onlyShowBursts]
  );

  const visibleBurstGroupCount = useMemo(() => {
    const filteredSet = new Set(filteredItems.map((i) => i.id));
    return burstInfo.groups.filter(
      (g) => g.items.filter((m) => filteredSet.has(m.id)).length >= 2
    ).length;
  }, [burstInfo.groups, filteredItems]);

  const activeIndex = useMemo(() => {
    if (filteredItems.length === 0) return -1;
    const idx = filteredItems.findIndex((i) => i.id === selectedId);
    return idx >= 0 ? idx : 0;
  }, [filteredItems, selectedId]);

  const activeItem = activeIndex >= 0 ? filteredItems[activeIndex] : null;

  const selectedIdSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const selectedItemsList = useMemo(
    () => items.filter((i) => selectedIdSet.has(i.id)),
    [items, selectedIdSet]
  );

  const compareItems = useMemo(() => {
    if (selectedIds.length >= 2) {
      return filteredItems.filter((i) => selectedIdSet.has(i.id));
    }
    if (activeIndex >= 0 && activeIndex + 1 < filteredItems.length) {
      return [filteredItems[activeIndex], filteredItems[activeIndex + 1]];
    }
    return activeItem ? [activeItem] : [];
  }, [selectedIds.length, selectedIdSet, filteredItems, activeIndex, activeItem]);

  const stats = useMemo(() => {
    let images = 0;
    let videos = 0;
    let keep = 0;
    let reject = 0;
    let pending = 0;
    for (const item of scopedItems) {
      if (item.media_type === "image") images++;
      else videos++;
      if (item.status === "keep") keep++;
      else if (item.status === "reject") reject++;
      else pending++;
    }
    return { total: scopedItems.length, images, videos, keep, reject, pending };
  }, [scopedItems]);

  const allKeepCount = useMemo(
    () => items.filter((i) => i.status === "keep").length,
    [items]
  );

  const allTags = useMemo(() => {
    const map = new Map<string, number>();
    for (const item of scopedItems) {
      for (const t of item.tags) {
        map.set(t, (map.get(t) ?? 0) + 1);
      }
    }
    return Array.from(map.entries())
      .map(([name, count]) => ({ name, count }))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  }, [scopedItems]);

  const refreshCacheStats = useCallback(() => {
    invoke<CacheStats>("get_cache_stats")
      .then(setCacheStats)
      .catch(() => {});
  }, []);

  useEffect(() => {
    refreshCacheStats();
  }, [refreshCacheStats]);

  const handleClearCache = useCallback(async () => {
    try {
      await invoke("clear_cache");
      clearThumbUrlCache();
      clearFocusOverlayCaches();
      setRawPreviewMap({});
      refreshCacheStats();
      showToast("预览缓存已清理");
    } catch (err) {
      showToast(String(err));
    }
  }, [refreshCacheStats, showToast]);

  const loadDirectories = useCallback(
    async (
      dirPaths: string[],
      isRecursive: boolean,
      projectId: string | null = null,
      focusFile?: string | null,
      initialSubdirFilter?: SubdirFilter | null
    ) => {
      if (lastPosTimerRef.current) {
        window.clearTimeout(lastPosTimerRef.current);
        lastPosTimerRef.current = null;
      }
      if (
        !suppressLastPosRef.current &&
        selectedIdRef.current &&
        activePathsRef.current.length > 0
      ) {
        const prevItem = itemsRef.current.find(
          (i) => i.id === selectedIdRef.current
        );
        if (prevItem) {
          commitLastPosition(
            prevItem.id,
            prevItem.base_name,
            activePathsRef.current,
            activeProjectIdRef.current,
            true
          );
        }
      }
      suppressLastPosRef.current = false;
      initialAutoIdRef.current = null;
      setResumePrompt(null);

      await flushPendingSaves();
      const sessionId = ++loadSessionRef.current;
      invoke("cancel_folder_prewarm").catch(() => {});
      if (prewarmHideTimerRef.current) {
        window.clearTimeout(prewarmHideTimerRef.current);
        prewarmHideTimerRef.current = null;
      }
      setPrewarmProgress(null);
      setScanProgress(null);

      const cleaned = Array.from(
        new Set(dirPaths.map((d) => d.trim()).filter(Boolean))
      );
      if (cleaned.length === 0) {
        setActivePaths([]);
        setActiveProjectId(projectId);
        setSubdirFilter(null);
        setItems([]);
        setSelectedId(null);
        setSelectedIds([]);
        setErrorMsg("");
        return;
      }

      const projObj = projectId
        ? libraryRef.current.projects.find((p) => p.id === projectId)
        : null;

      try {
        const existMap = await invoke<Record<string, boolean>>("check_paths_exist", {
          paths: cleaned,
        });
        if (sessionId !== loadSessionRef.current) return;
        const missing = cleaned.filter((p) => existMap[p] === false);
        const valid = cleaned.filter((p) => existMap[p] !== false);
        if (missing.length > 0) {
          setMissingPaths((prev) => {
            const next = new Set(prev);
            for (const m of missing) next.add(normPath(m));
            for (const v of valid) next.delete(normPath(v));
            return next;
          });
          setRelocateRequest({
            mode: projectId ? "project" : "single",
            missingPaths: missing,
            validPaths: valid,
            projectId,
            projectName: projObj?.name ?? null,
            focusFile,
          });
          return;
        }
      } catch {
        // Proceed cleanly to scan if existence probe fails
      }

      const targetScopeKey = buildViewScopeKey(
        projectId,
        cleaned,
        initialSubdirFilter ?? null,
      );
      const targetPrefs = loadFolderViewPrefs(targetScopeKey);
      setSortKey(targetPrefs.sortKey);
      setSortDir(targetPrefs.sortDir);
      setGroupBy(targetPrefs.groupBy);
      sortKeyRef.current = targetPrefs.sortKey;
      sortDirRef.current = targetPrefs.sortDir;
      groupByRef.current = targetPrefs.groupBy;

      setActivePaths(cleaned);
      setActiveProjectId(projectId);
      setSubdirFilter(initialSubdirFilter ?? null);
      setLoading(true);
      setErrorMsg("");
      try {
        const scanned = await invoke<MediaItem[]>("scan_folders", {
          dirPaths: cleaned,
          recursive: isRecursive,
          sessionId,
        });
        if (sessionId !== loadSessionRef.current) return;
        setItems(scanned);
        const ordered = sortMediaItems(
          scanned,
          sortKeyRef.current,
          sortDirRef.current
        );
        const hasInitialMatch = Boolean(
          initialSubdirFilter &&
            ordered.some((i) => matchesSubdirFilter(i.dir_path, initialSubdirFilter))
        );
        const effectiveOrdered =
          hasInitialMatch && initialSubdirFilter
            ? ordered.filter((i) =>
                matchesSubdirFilter(i.dir_path, initialSubdirFilter)
              )
            : ordered;
        let initialId =
          effectiveOrdered.length > 0
            ? effectiveOrdered[0].id
            : ordered.length > 0
            ? ordered[0].id
            : null;
        let matchedFocus = false;
        if (focusFile) {
          const found = ordered.find(
            (i) =>
              i.jpg_path === focusFile ||
              i.raw_path === focusFile ||
              i.video_path === focusFile
          );
          if (found) {
            initialId = found.id;
            matchedFocus = true;
          }
        }

        // Resolve resume candidate BEFORE syncHistoryProgress updates libraryRef
        let candidateResume: {
          itemId: string;
          itemName: string;
          index: number;
          total: number;
        } | null = null;
        if (!matchedFocus && !hasInitialMatch && ordered.length > 1) {
          const prevHistEntry =
            !projectId && cleaned.length === 1
              ? libraryRef.current.history.find(
                  (h) => normPath(h.path) === normPath(cleaned[0])
                )
              : undefined;
          const savedLastId = projectId
            ? (projObj?.last_item_id ?? null)
            : (prevHistEntry?.last_item_id ?? null);
          const savedLastName = projectId
            ? (projObj?.last_item_name ?? null)
            : (prevHistEntry?.last_item_name ?? null);
          const reviewedCount = ordered.filter((i) => i.status !== "pending").length;
          const wasReviewedFolder =
            reviewedCount > 0 || (prevHistEntry?.reviewed ?? 0) > 0;

          let targetIdx = -1;
          if (savedLastId) {
            targetIdx = ordered.findIndex(
              (i) =>
                i.id === savedLastId ||
                i.id.toLowerCase() === savedLastId.toLowerCase()
            );
          }
          if (targetIdx < 0 && savedLastName) {
            targetIdx = ordered.findIndex((i) => i.base_name === savedLastName);
          }
          if (targetIdx < 0 && wasReviewedFolder && reviewedCount > 0) {
            let lastRevIdx = -1;
            for (let idx = ordered.length - 1; idx >= 0; idx--) {
              if (ordered[idx].status !== "pending") {
                lastRevIdx = idx;
                break;
              }
            }
            if (lastRevIdx >= 0) {
              targetIdx =
                lastRevIdx + 1 < ordered.length ? lastRevIdx + 1 : lastRevIdx;
            }
          }

          if (targetIdx > 0 && ordered[targetIdx].id !== initialId) {
            candidateResume = {
              itemId: ordered[targetIdx].id,
              itemName: ordered[targetIdx].base_name,
              index: targetIdx,
              total: ordered.length,
            };
          }
        }

        if (candidateResume) {
          suppressLastPosRef.current = true;
          setResumePrompt(candidateResume);
        } else {
          suppressLastPosRef.current = false;
          setResumePrompt(null);
        }

        initialAutoIdRef.current = initialId;
        setSelectedId(initialId);
        setSelectedIds(initialId ? [initialId] : []);
        setGridScrollResetKey((k) => k + 1);

        const pathSep = cleaned[0].includes("\\") ? "\\" : "/";
        const parentDir = cleaned[0].replace(/[\\/][^\\/]+$/, "");
        setExtractDir(
          projObj
            ? `${parentDir ? `${parentDir}${pathSep}` : pathSep}${projObj.name}_Selected`
            : `${cleaned[0]}_Selected`
        );
        setSubdirFilter(hasInitialMatch && initialSubdirFilter ? initialSubdirFilter : null);
        setTypeFilter("all");
        setStatusFilter("all");
        setSearchQuery("");
        setTagFilter(null);
        setRatingFilter(0);
        setColorFilter("");
        setCameraFilter("");
        setLensFilter("");
        setDateFilter("");
        setExpandedBursts({});
        setSharpnessMap({});
        setAiResultsMap({});
        setAiBurstPick(null);
        setBurstStackingOn(false);
        setOnlyShowBursts(false);
        setUndoStack([]);
        setRedoStack([]);
        resetZoom();

        syncHistoryProgress(cleaned, scanned, true, true);

        if (scanned.length > 0) {
          const prioritizedScanned =
            hasInitialMatch && initialSubdirFilter
              ? [
                  ...scanned.filter((i) =>
                    matchesSubdirFilter(i.dir_path, initialSubdirFilter)
                  ),
                  ...scanned.filter(
                    (i) => !matchesSubdirFilter(i.dir_path, initialSubdirFilter)
                  ),
                ]
              : scanned;
          const prewarmItems = prioritizedScanned.map((i) => ({
            id: i.id,
            root_dir: i.root_dir,
            media_type: i.media_type,
            jpg_path: i.jpg_path,
            raw_path: i.raw_path,
            video_path: i.video_path,
            needs_exif:
              (i.media_type === "image" &&
                !i.camera &&
                !i.lens &&
                !i.focal_length &&
                !i.date_taken) ||
              (i.media_type === "video" && (!i.camera || !i.date_taken)),
          }));
          invoke("start_folder_prewarm", {
            sessionId,
            items: prewarmItems,
          }).catch(() => {});
        }

        // Low-priority RAW preview prefetch for first 8 RAW-only items
        const rawPrefetch = scanned
          .filter((i) => i.media_type === "image" && !i.jpg_path && i.raw_path)
          .slice(0, 8)
          .map((i) => i.raw_path as string);
        if (rawPrefetch.length > 0) {
          invoke("prefetch_raw_previews", { paths: rawPrefetch }).catch(
            () => {}
          );
        }
        refreshCacheStats();
      } catch (err) {
        if (sessionId === loadSessionRef.current) {
          setItems([]);
          setErrorMsg(String(err));
        }
      } finally {
        if (sessionId === loadSessionRef.current) {
          setLoading(false);
          setScanProgress(null);
        }
      }
    },
    [resetZoom, refreshCacheStats, syncHistoryProgress, flushPendingSaves, commitLastPosition]
  );

  const loadDirectory = useCallback(
    async (dir: string, isRecursive: boolean, focusFile?: string | null) => {
      await loadDirectories([dir], isRecursive, null, focusFile);
    },
    [loadDirectories]
  );

  // Native Drag-and-Drop folder/file open (supports single or multiple folders)
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    getCurrentWebview()
      .onDragDropEvent(async (event) => {
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setIsDragOver(true);
        } else if (event.payload.type === "leave") {
          setIsDragOver(false);
        } else if (event.payload.type === "drop") {
          setIsDragOver(false);
          const droppedPaths = event.payload.paths ?? [];
          if (droppedPaths.length === 0) return;
          try {
            const targets = await Promise.all(
              droppedPaths.map((p) =>
                invoke<{ dir_path: string; focus_file: string | null }>(
                  "resolve_drop_path",
                  { path: p }
                )
              )
            );
            const dirs = Array.from(new Set(targets.map((t) => t.dir_path)));
            const focusFile =
              targets.length === 1 ? targets[0].focus_file : null;
            await loadDirectories(dirs, recursive, null, focusFile);
          } catch (err) {
            showToast(String(err));
          }
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => {
      unlisten?.();
    };
  }, [loadDirectories, recursive, showToast]);

  const handleOpenFolder = async () => {
    const selected = await invoke<string | null>("pick_folder", {
      title: "选择要审片的图片/视频文件夹",
    });
    if (selected) {
      await loadDirectory(selected, recursive);
    }
  };

  const handleOpenProject = useCallback(
    async (projectId: string, initialSubdirPath?: string | null) => {
      const proj = libraryRef.current.projects.find((p) => p.id === projectId);
      if (!proj) return;
      if (proj.folders.length === 0) {
        setActiveProjectId(proj.id);
        setActivePaths([]);
        setSubdirFilter(null);
        setItems([]);
        setErrorMsg("");
        showToast(`项目「${proj.name}」暂无文件夹，请在左侧“添加文件夹”`);
        return;
      }
      if (initialSubdirPath) {
        if (!recursive) {
          setRecursive(true);
        }
        const nextFilter: SubdirFilter = {
          path: initialSubdirPath,
          exact: false,
        };
        if (
          activeProjectIdRef.current === projectId &&
          recursive &&
          activePathsRef.current.length > 0
        ) {
          const curF = subdirFilterRef.current;
          if (
            curF &&
            !curF.exact &&
            normPath(curF.path) === normPath(initialSubdirPath)
          ) {
            handleSelectSubdirFilter(null);
          } else {
            handleSelectSubdirFilter(nextFilter);
          }
          return;
        }
        await loadDirectories(
          proj.folders.map((f) => f.path),
          true,
          proj.id,
          null,
          nextFilter
        );
        return;
      }
      if (
        activeProjectIdRef.current === projectId &&
        activePathsRef.current.length > 0
      ) {
        if (subdirFilterRef.current !== null) {
          handleSelectSubdirFilter(null);
        }
        return;
      }
      await loadDirectories(
        proj.folders.map((f) => f.path),
        recursive,
        proj.id
      );
    },
    [loadDirectories, handleSelectSubdirFilter, recursive, showToast]
  );

  const handleCreateProject = useCallback(
    (name: string) => {
      const proj: Project = {
        id: `proj_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
        name,
        note: "",
        folders: [],
        created_ms: Date.now(),
      };
      const cur = libraryRef.current;
      persistLibrary({ ...cur, projects: [proj, ...cur.projects] }, true);
      showToast(`已创建项目「${name}」`);
    },
    [persistLibrary, showToast]
  );

  const handleUpdateProjectMeta = useCallback(
    (projectId: string, name: string, note: string) => {
      const cur = libraryRef.current;
      persistLibrary(
        {
          ...cur,
          projects: cur.projects.map((p) =>
            p.id === projectId ? { ...p, name, note } : p
          ),
        },
        true
      );
      showToast("已更新项目名称/备注");
    },
    [persistLibrary, showToast]
  );

  const handleDeleteProject = useCallback(
    (projectId: string) => {
      const cur = libraryRef.current;
      persistLibrary(
        {
          ...cur,
          projects: cur.projects.filter((p) => p.id !== projectId),
        },
        true
      );
      if (activeProjectId === projectId) {
        setActiveProjectId(null);
        setActivePaths([]);
        setSubdirFilter(null);
        setItems([]);
      }
      showToast("已删除项目（原文件夹与文件不受影响）");
    },
    [persistLibrary, activeProjectId, showToast]
  );

  const handleAddFolderToProject = useCallback(
    async (projectId: string, folderPath?: string) => {
      let targetPath = folderPath;
      if (!targetPath) {
        const picked = await invoke<string | null>("pick_folder", {
          title: "选择要加入项目的文件夹",
        });
        if (!picked) return;
        targetPath = picked;
      }
      const cur = libraryRef.current;
      const proj = cur.projects.find((p) => p.id === projectId);
      if (!proj) return;
      const targetNorm = normPath(targetPath);
      if (proj.folders.some((f) => normPath(f.path) === targetNorm)) {
        showToast("该文件夹已在项目中");
        return;
      }
      const updatedProjects = cur.projects.map((p) =>
        p.id === projectId
          ? {
              ...p,
              folders: [...p.folders, { path: targetPath!, note: "" }],
            }
          : p
      );
      const nextStore: LibraryStore = { ...cur, projects: updatedProjects };
      persistLibrary(nextStore, true);
      refreshProjectSubdirs(nextStore, true);
      invoke<Record<string, SubdirEntry[]>>("list_subdirectories_batch", {
        paths: [targetPath],
      })
        .then((res) => {
          const subs = res[targetPath!] ?? [];
          if (subs.length > 0) {
            showToast(`已加入项目「${proj.name}」（自动识别 ${subs.length} 个子目录）`);
          } else {
            showToast(`已加入项目「${proj.name}」`);
          }
        })
        .catch(() => {
          showToast(`已加入项目「${proj.name}」`);
        });

      if (activeProjectId === projectId) {
        const nextFolders = [
          ...proj.folders.map((f) => f.path),
          targetPath,
        ];
        await loadDirectories(nextFolders, recursive, projectId);
      }
    },
    [persistLibrary, refreshProjectSubdirs, activeProjectId, loadDirectories, recursive, showToast]
  );

  const handleUpdateProjectFolderNote = useCallback(
    (projectId: string, folderPath: string, note: string) => {
      const cur = libraryRef.current;
      const targetNorm = normPath(folderPath);
      persistLibrary(
        {
          ...cur,
          projects: cur.projects.map((p) =>
            p.id === projectId
              ? {
                  ...p,
                  folders: p.folders.map((f) =>
                    normPath(f.path) === targetNorm ? { ...f, note } : f
                  ),
                }
              : p
          ),
        },
        true
      );
      showToast(note ? `已设置备注「${note}」（原目录未改名）` : "已清除文件夹备注");
    },
    [persistLibrary, showToast]
  );

  const handleRemoveFolderFromProject = useCallback(
    async (projectId: string, folderPath: string) => {
      const cur = libraryRef.current;
      const targetNorm = normPath(folderPath);
      let remaining: string[] = [];
      persistLibrary(
        {
          ...cur,
          projects: cur.projects.map((p) => {
            if (p.id !== projectId) return p;
            const nextF = p.folders.filter((f) => normPath(f.path) !== targetNorm);
            remaining = nextF.map((f) => f.path);
            return { ...p, folders: nextF };
          }),
        },
        true
      );
      showToast("已从项目中移出文件夹");
      if (activeProjectId === projectId) {
        if (remaining.length === 0) {
          setActivePaths([]);
          setSubdirFilter(null);
          setItems([]);
        } else {
          await loadDirectories(remaining, recursive, projectId);
        }
      }
    },
    [persistLibrary, activeProjectId, loadDirectories, recursive, showToast]
  );

  const handleUpdateHistoryNote = useCallback(
    (path: string, note: string) => {
      const cur = libraryRef.current;
      const targetNorm = normPath(path);
      persistLibrary(
        {
          ...cur,
          history: cur.history.map((h) =>
            normPath(h.path) === targetNorm ? { ...h, note } : h
          ),
        },
        true
      );
      showToast(note ? `已设置备注「${note}」（原目录未改名）` : "已清除文件夹备注");
    },
    [persistLibrary, showToast]
  );

  const handleRemoveHistoryEntry = useCallback(
    (path: string) => {
      const cur = libraryRef.current;
      const targetNorm = normPath(path);
      persistLibrary(
        {
          ...cur,
          history: cur.history.filter((h) => normPath(h.path) !== targetNorm),
        },
        true
      );
    },
    [persistLibrary]
  );

  const persistChanges = useCallback(
    (nextItems: MediaItem[], changedIds: string[]) => {
      if (activePaths.length === 0 || changedIds.length === 0) return;
      latestItemsRef.current = nextItems;
      syncHistoryProgress(activePaths, nextItems, false, false);
      for (const id of changedIds) dirtyIdsRef.current.add(id);

      if (saveTimerRef.current) {
        window.clearTimeout(saveTimerRef.current);
      }
      saveTimerRef.current = window.setTimeout(async () => {
        saveTimerRef.current = null;
        const dirtySet = new Set(dirtyIdsRef.current);
        dirtyIdsRef.current.clear();
        const changes = buildChangePayloads(nextItems, dirtySet, rootDir);

        if (changes.length === 0) return;
        try {
          await invoke("save_item_changes", {
            dirPath: rootDir || null,
            changes,
            syncXmp: xmpSyncEnabled,
          });
        } catch (err) {
          console.error("Failed to save state:", err);
        }
      }, 280);
    },
    [activePaths, rootDir, xmpSyncEnabled, syncHistoryProgress]
  );

  const resolvePreviewSrc = useCallback(
    (item: MediaItem): string | null => {
      if (item.media_type === "video" && item.video_path) {
        return convertFileSrc(item.video_path);
      }
      if (item.jpg_path) {
        return convertFileSrc(item.jpg_path);
      }
      if (item.raw_path && rawPreviewMap[item.raw_path]) {
        return convertFileSrc(rawPreviewMap[item.raw_path]);
      }
      return null;
    },
    [rawPreviewMap]
  );

  // Extract full embedded JPEG for RAW-only items in single/compare view
  useEffect(() => {
    let targets: MediaItem[] = [];
    if (viewMode === "single" && activeIndex >= 0) {
      targets = [
        filteredItems[activeIndex],
        filteredItems[activeIndex + 1],
        filteredItems[activeIndex - 1],
      ].filter(Boolean);
    } else if (viewMode === "compare") {
      targets = compareItems;
    }

    for (const item of targets) {
      if (
        item.media_type === "image" &&
        !item.jpg_path &&
        item.raw_path &&
        !rawPreviewMap[item.raw_path]
      ) {
        const rawPath = item.raw_path;
        invoke<string>("get_raw_preview", { rawPath })
          .then((cachedPath) => {
            setRawPreviewMap((prev) =>
              prev[rawPath] ? prev : { ...prev, [rawPath]: cachedPath }
            );
          })
          .catch((e) => console.warn("RAW preview error:", e));
      }
    }
  }, [viewMode, activeIndex, filteredItems, compareItems, rawPreviewMap]);

  // Preload adjacent JPGs in single view
  useEffect(() => {
    if (viewMode !== "single" || activeIndex < 0) return;
    const neighbors = [
      filteredItems[activeIndex + 1],
      filteredItems[activeIndex + 2],
      filteredItems[activeIndex - 1],
    ];
    for (const n of neighbors) {
      if (n && n.media_type === "image" && n.jpg_path) {
        const img = new Image();
        img.src = convertFileSrc(n.jpg_path);
      }
    }
  }, [viewMode, activeIndex, filteredItems]);

  // Prefetch next RAW previews in background when stepping through Single View
  useEffect(() => {
    if (viewMode !== "single" || activeIndex < 0) return;
    const lookahead = filteredItems
      .slice(activeIndex + 2, activeIndex + 8)
      .filter((i) => i.media_type === "image" && !i.jpg_path && i.raw_path && !rawPreviewMap[i.raw_path])
      .map((i) => i.raw_path as string);
    if (lookahead.length > 0) {
      invoke("prefetch_raw_previews", { paths: lookahead }).catch(() => {});
    }
  }, [viewMode, activeIndex, filteredItems, rawPreviewMap]);

  // Fetch 1:1 native pixel focus close-up crop strip when toggled ON in Single View
  useEffect(() => {
    if (
      viewMode !== "single" ||
      !showCloseupStrip ||
      !activeItem ||
      activeItem.media_type !== "image" ||
      (!activeItem.jpg_path && !activeItem.raw_path)
    ) {
      setCloseupUrl(null);
      return;
    }
    let cancelled = false;
    getOrFetchFocusCropUrl(activeItem.jpg_path, activeItem.raw_path)
      .then((url) => {
        if (!cancelled) setCloseupUrl(url);
      })
      .catch(() => {
        if (!cancelled) setCloseupUrl(null);
      });
    return () => {
      cancelled = true;
    };
  }, [viewMode, showCloseupStrip, activeItem]);

  const goRelative = useCallback(
    (delta: number) => {
      if (filteredItems.length === 0) return;
      const nextIdx = Math.max(
        0,
        Math.min(filteredItems.length - 1, activeIndex + delta)
      );
      const nextId = filteredItems[nextIdx].id;
      setSelectedId(nextId);
      setSelectedIds([nextId]);
      resetZoom();
    },
    [filteredItems, activeIndex, resetZoom]
  );

  const moveGridSelection = useCallback(
    (delta: number) => {
      if (displayGridEntries.length === 0) return;
      const curIdx = displayGridEntries.findIndex(
        (e) =>
          e.item.id === selectedId ||
          e.burstMembers.some((m) => m.id === selectedId)
      );
      const baseIdx = curIdx >= 0 ? curIdx : 0;
      const nextIdx = Math.max(
        0,
        Math.min(displayGridEntries.length - 1, baseIdx + delta)
      );
      const targetId = displayGridEntries[nextIdx].item.id;
      setSelectedId(targetId);
      setSelectedIds([targetId]);
    },
    [displayGridEntries, selectedId]
  );

  const handleAnalyzeBurstSharpness = useCallback(async () => {
    const candidates = burstInfo.groups.flatMap((g) => g.items);
    const list = candidates.length > 0 ? candidates : filteredItems.filter((i) => i.media_type === "image");
    const pending = list
      .filter((i) => !sharpnessMap[i.id])
      .slice(0, 80)
      .map((i) => ({
        id: i.id,
        jpg_path: i.jpg_path,
        raw_path: i.raw_path,
      }));
    if (pending.length === 0) {
      showToast("所有连拍画面的清晰度已分析完成");
      return;
    }
    setAnalyzingSharpness(true);
    try {
      const scores = await invoke<SharpnessScore[]>("analyze_sharpness_batch", {
        items: pending,
      });
      setSharpnessMap((prev) => {
        const next = { ...prev };
        for (const s of scores) next[s.id] = s;
        return next;
      });
      showToast(
        burstInfo.groups.length > 0
          ? `已完成 ${scores.length} 张照片锐度评分，👑 已标注各连拍最佳清晰帧`
          : `已完成 ${scores.length} 张照片锐度分析`
      );
    } catch (err) {
      showToast(`锐度分析失败: ${String(err)}`);
    } finally {
      setAnalyzingSharpness(false);
    }
  }, [burstInfo.groups, filteredItems, sharpnessMap, showToast]);

  const handleCompareBurst = useCallback(
    (members: MediaItem[]) => {
      if (members.length < 2) return;
      setSelectedIds(members.map((m) => m.id));
      setSelectedId(members[0].id);
      setViewMode("compare");
      const missing = members
        .filter((i) => !sharpnessMap[i.id])
        .map((i) => ({ id: i.id, jpg_path: i.jpg_path, raw_path: i.raw_path }));
      if (missing.length > 0) {
        invoke<SharpnessScore[]>("analyze_sharpness_batch", { items: missing })
          .then((scores) => {
            setSharpnessMap((prev) => {
              const next = { ...prev };
              for (const s of scores) next[s.id] = s;
              return next;
            });
          })
          .catch(() => {});
      }
    },
    [sharpnessMap]
  );

  const handleApplyAiResults = useCallback(
    (results: AiReviewItemResult[]) => {
      const validMap = new Map(
        results.filter((r) => !r.error).map((r) => [r.id, r])
      );
      if (validMap.size === 0) return;

      const latestItems = itemsRef.current;
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];

      const nextItems = latestItems.map((item) => {
        const res = validMap.get(item.id);
        if (!res) return item;

        const nextRating =
          res.rating >= 1 && res.rating <= 5 ? res.rating : item.rating ?? 0;
        const nextStatus: MediaStatus =
          res.recommended_status === "keep" ||
          res.recommended_status === "reject"
            ? res.recommended_status
            : item.status;

        const tagSet = new Set(item.tags);
        for (const t of res.tags) {
          const clean = t.trim();
          if (clean) tagSet.add(clean);
        }
        const nextTags = Array.from(tagSet);

        const issueText =
          res.issues.length > 0 ? ` (${res.issues.join("、")})` : "";
        const aiLine = `[AI] ${res.summary}${issueText}`.trim();
        let nextDescription = item.description;
        if (!item.description.trim()) {
          nextDescription = aiLine;
        } else if (!item.description.includes("[AI]")) {
          nextDescription = `${item.description.trim()}\n${aiLine}`;
        }

        const tagsChanged =
          nextTags.length !== item.tags.length ||
          nextTags.some((t, idx) => t !== item.tags[idx]);
        if (
          nextRating === (item.rating ?? 0) &&
          nextStatus === item.status &&
          !tagsChanged &&
          nextDescription === item.description
        ) {
          return item;
        }

        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus,
          prevTags: item.tags,
          nextTags,
          prevRating: item.rating ?? 0,
          nextRating,
          prevDescription: item.description,
          nextDescription,
        });
        changedIds.push(item.id);
        return {
          ...item,
          status: nextStatus,
          rating: nextRating,
          tags: nextTags,
          description: nextDescription,
        };
      });

      if (entries.length > 0) {
        setUndoStack((prev) => [...prev.slice(-49), entries]);
        setRedoStack([]);
        setItems(nextItems);
        persistChanges(nextItems, changedIds);
        showToast(`已将 ${entries.length} 项 AI 建议应用到图库（${MOD_KEY}+Z 可撤销）`);
      } else {
        showToast("当前建议内容与图库一致");
      }
    },
    [persistChanges, showToast]
  );

  const handleRunAiBatch = useCallback(
    async (targets: MediaItem[], applyMode: AiApplyMode) => {
      const cfg = normalizeAiConfig(libraryRef.current.ai_config ?? DEFAULT_AI_CONFIG);
      const reviewTargets = targets.filter(
        (i) => i.media_type === "image" || i.media_type === "video"
      );
      if (reviewTargets.length === 0) {
        showToast("暂无可分析的图片或视频素材");
        return;
      }
      setAiRunning(true);
      setAiProgress(null);
      try {
        const res = await invoke<AiBatchResult>("ai_review_batch", {
          config: cfg,
          items: reviewTargets.map((i) => ({
            id: i.id,
            base_name: i.base_name,
            media_type: i.media_type,
            jpg_path: i.jpg_path,
            raw_path: i.raw_path,
            video_path: i.video_path,
            sharpness_score: sharpnessMap[i.id]?.score ?? null,
          })),
        });
        setAiResultsMap((prev) => {
          const next = { ...prev };
          for (const row of res.results) {
            next[row.id] = row;
          }
          return next;
        });

        if (applyMode === "auto_apply" && res.succeeded > 0) {
          handleApplyAiResults(res.results);
        } else if (res.cancelled) {
          showToast(`已中止 AI 分析（已完成 ${res.succeeded} 项）`);
        } else if (res.failed > 0 && res.succeeded === 0) {
          const firstErr = res.results.find((r) => r.error)?.error || "接口返回异常";
          showToast(`AI 分析失败: ${firstErr}`);
        } else {
          showToast(
            `AI 评片完成：成功 ${res.succeeded} 项${res.failed > 0 ? `，失败 ${res.failed} 项` : ""}`
          );
        }
      } catch (err) {
        showToast(`AI 调用失败: ${String(err)}`);
      } finally {
        setAiRunning(false);
      }
    },
    [sharpnessMap, handleApplyAiResults, showToast]
  );

  const handleRunAiBurstPick = useCallback(
    async (targets: MediaItem[]) => {
      const cfg = libraryRef.current.ai_config ?? DEFAULT_AI_CONFIG;
      if (!isAiConfigReady(cfg)) {
        setAiModalInitialTab("config");
        setShowAiModal(true);
        showToast("请先配置 AI 模型接口后再使用 AI 连拍优选");
        return;
      }
      const images = targets.filter((i) => i.media_type === "image").slice(0, 6);
      if (images.length < 2) return;
      setAiBurstLoading(true);
      try {
        const res = await invoke<AiBurstPickResult>("ai_pick_best_in_burst", {
          config: cfg,
          items: images.map((i) => ({
            id: i.id,
            base_name: i.base_name,
            jpg_path: i.jpg_path,
            raw_path: i.raw_path,
            sharpness_score: sharpnessMap[i.id]?.score ?? null,
          })),
        });
        setAiBurstPick(res);
        const winner = images.find((i) => i.id === res.best_id);
        showToast(
          winner
            ? `🤖 AI 优选推荐：${winner.base_name}`
            : "已完成 AI 连拍优选"
        );
      } catch (err) {
        showToast(`AI 连拍优选失败: ${String(err)}`);
      } finally {
        setAiBurstLoading(false);
      }
    },
    [sharpnessMap, showToast]
  );

  const pushUndo = useCallback((entries: HistoryEntry[]) => {
    if (entries.length === 0) return;
    setUndoStack((prev) => [...prev.slice(-49), entries]);
    setRedoStack([]);
  }, []);

  const handleUndo = useCallback(() => {
    if (undoStack.length === 0) return;
    const batch = undoStack[undoStack.length - 1];
    const map = new Map(batch.map((e) => [e.id, e]));
    const nextItems = items.map((item) => {
      const entry = map.get(item.id);
      return entry
        ? {
            ...item,
            status: entry.prevStatus,
            tags: entry.prevTags,
            rating: entry.prevRating !== undefined ? entry.prevRating : item.rating,
            color_label:
              entry.prevColor !== undefined ? entry.prevColor : item.color_label,
            description:
              entry.prevDescription !== undefined
                ? entry.prevDescription
                : item.description,
            rotation:
              entry.prevRotation !== undefined ? entry.prevRotation : item.rotation,
            flip_h:
              entry.prevFlipH !== undefined ? entry.prevFlipH : item.flip_h,
            flip_v:
              entry.prevFlipV !== undefined ? entry.prevFlipV : item.flip_v,
          }
        : item;
    });
    setItems(nextItems);
    setUndoStack((prev) => prev.slice(0, -1));
    setRedoStack((prev) => [...prev, batch]);
    persistChanges(
      nextItems,
      batch.map((e) => e.id)
    );
    showToast("已撤销上一步操作");
  }, [undoStack, items, persistChanges, showToast]);

  const handleRedo = useCallback(() => {
    if (redoStack.length === 0) return;
    const batch = redoStack[redoStack.length - 1];
    const map = new Map(batch.map((e) => [e.id, e]));
    const nextItems = items.map((item) => {
      const entry = map.get(item.id);
      return entry
        ? {
            ...item,
            status: entry.nextStatus,
            tags: entry.nextTags,
            rating: entry.nextRating !== undefined ? entry.nextRating : item.rating,
            color_label:
              entry.nextColor !== undefined ? entry.nextColor : item.color_label,
            description:
              entry.nextDescription !== undefined
                ? entry.nextDescription
                : item.description,
            rotation:
              entry.nextRotation !== undefined ? entry.nextRotation : item.rotation,
            flip_h:
              entry.nextFlipH !== undefined ? entry.nextFlipH : item.flip_h,
            flip_v:
              entry.nextFlipV !== undefined ? entry.nextFlipV : item.flip_v,
          }
        : item;
    });
    setItems(nextItems);
    setRedoStack((prev) => prev.slice(0, -1));
    setUndoStack((prev) => [...prev, batch]);
    persistChanges(
      nextItems,
      batch.map((e) => e.id)
    );
    showToast("已重做操作");
  }, [redoStack, items, persistChanges, showToast]);

  const updateItemsStatus = useCallback(
    (targetIds: string[], status: MediaStatus, shouldAdvance: boolean) => {
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const nextItems = items.map((item) => {
        if (!idSet.has(item.id) || item.status === status) return item;
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: status,
          prevTags: item.tags,
          nextTags: item.tags,
        });
        return { ...item, status };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, targetIds);
      }

      if (shouldAdvance && autoAdvance && status !== "pending") {
        if (activeIndex >= 0 && activeIndex + 1 < filteredItems.length) {
          const nextId = filteredItems[activeIndex + 1].id;
          setSelectedId(nextId);
          setSelectedIds([nextId]);
          resetZoom();
        }
      }
    },
    [
      items,
      pushUndo,
      persistChanges,
      autoAdvance,
      activeIndex,
      filteredItems,
      resetZoom,
    ]
  );

  const updateItemsRating = useCallback(
    (targetIds: string[], rating: number) => {
      const clamped = Math.max(0, Math.min(5, rating));
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const nextItems = items.map((item) => {
        if (!idSet.has(item.id) || (item.rating ?? 0) === clamped) return item;
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags: item.tags,
          prevRating: item.rating ?? 0,
          nextRating: clamped,
        });
        return { ...item, rating: clamped };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, targetIds);
      }
    },
    [items, pushUndo, persistChanges]
  );

  const updateItemsColorLabel = useCallback(
    (targetIds: string[], color: ColorLabel) => {
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const nextItems = items.map((item) => {
        if (!idSet.has(item.id) || (item.color_label ?? "") === color) {
          return item;
        }
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags: item.tags,
          prevColor: item.color_label ?? "",
          nextColor: color,
        });
        return { ...item, color_label: color };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, targetIds);
      }
    },
    [items, pushUndo, persistChanges]
  );

  const updateItemsTransform = useCallback(
    (targetIds: string[], action: TransformAction) => {
      const labels: Record<TransformAction, string> = {
        cw90: "顺时针旋转 90°",
        ccw90: "逆时针旋转 90°",
        rot180: "旋转 180°",
        flipH: "左右水平翻转",
        flipV: "上下垂直翻转",
        reset: "已还原方向",
      };
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      const nextItems = items.map((item) => {
        if (!idSet.has(item.id)) return item;
        const prevRot = normalizeRotation(item.rotation);
        const prevFH = Boolean(item.flip_h);
        const prevFV = Boolean(item.flip_v);
        const next = applyTransformAction(item, action);
        if (
          prevRot === next.rotation &&
          prevFH === next.flip_h &&
          prevFV === next.flip_v
        ) {
          return item;
        }
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags: item.tags,
          prevRotation: prevRot,
          nextRotation: next.rotation,
          prevFlipH: prevFH,
          nextFlipH: next.flip_h,
          prevFlipV: prevFV,
          nextFlipV: next.flip_v,
        });
        changedIds.push(item.id);
        return {
          ...item,
          rotation: next.rotation,
          flip_h: next.flip_h,
          flip_v: next.flip_v,
        };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, changedIds);
        showToast(
          changedIds.length > 1
            ? `已为 ${changedIds.length} 项应用：${labels[action]}`
            : labels[action]
        );
      }
    },
    [items, pushUndo, persistChanges, showToast]
  );

  const handleCommitComparePick = useCallback(
    (keepId: string, rejectIds: string[]) => {
      const rejectSet = new Set(rejectIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      let keepName = "";
      const nextItems = items.map((item) => {
        if (item.id === keepId) {
          keepName = item.base_name;
          if (item.status !== "keep") {
            entries.push({
              id: item.id,
              prevStatus: item.status,
              nextStatus: "keep",
              prevTags: item.tags,
              nextTags: item.tags,
            });
            changedIds.push(item.id);
            return { ...item, status: "keep" as MediaStatus };
          }
          return item;
        }
        if (rejectSet.has(item.id) && item.status !== "reject") {
          entries.push({
            id: item.id,
            prevStatus: item.status,
            nextStatus: "reject",
            prevTags: item.tags,
            nextTags: item.tags,
          });
          changedIds.push(item.id);
          return { ...item, status: "reject" as MediaStatus };
        }
        return item;
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, changedIds);
        setSelectedId(keepId);
        showToast(`已保留 ${keepName || "选中照片"}，其余 ${rejectIds.length} 张标记为去除`);
      } else if (keepName) {
        setSelectedId(keepId);
        showToast(`${keepName} 已为保留，其余照片已为去除状态`);
      }
    },
    [items, pushUndo, persistChanges, showToast]
  );

  const handleConfirmTrash = useCallback(async () => {
    if (!pendingTrashItems || pendingTrashItems.length === 0) return;
    setTrashing(true);
    try {
      await flushPendingSaves();
      const targets = pendingTrashItems.map((i) => ({
        id: i.id,
        root_dir: i.root_dir || rootDir,
        dir_path: i.dir_path,
        jpg_path: i.jpg_path,
        raw_path: i.raw_path,
        video_path: i.video_path,
      }));
      const res = await invoke<TrashResult>("move_items_to_trash", { targets });
      const trashedSet = new Set(res.trashed_ids);
      const remaining = items.filter((i) => !trashedSet.has(i.id));
      setItems(remaining);
      setSelectedIds((prev) => prev.filter((id) => !trashedSet.has(id)));
      setSelectedId((prev) =>
        prev && !trashedSet.has(prev) ? prev : remaining[0]?.id ?? null
      );
      if (
        statusFilter === "reject" &&
        remaining.length > 0 &&
        remaining.every((i) => i.status !== "reject")
      ) {
        setStatusFilter("all");
      }
      syncHistoryProgress(activePaths, remaining, false, true);
      setPendingTrashItems(null);
      if (res.errors.length > 0) {
        showToast(`部分移入回收站失败 (${res.errors.length})：${res.errors[0]}`);
      } else {
        showToast(
          `已将 ${res.trashed_ids.length} 组素材（${res.trashed_files} 个文件）移入回收站`
        );
      }
    } catch (err) {
      showToast(`移入回收站失败: ${String(err)}`);
    } finally {
      setTrashing(false);
    }
  }, [
    pendingTrashItems,
    flushPendingSaves,
    rootDir,
    items,
    statusFilter,
    activePaths,
    syncHistoryProgress,
    showToast,
  ]);

  const handleAddTag = useCallback(
    (ids: string[], tag: string) => {
      const idSet = new Set(ids);
      const entries: HistoryEntry[] = [];
      const nextItems = items.map((item) => {
        if (!idSet.has(item.id) || item.tags.includes(tag)) return item;
        const nextTags = [...item.tags, tag];
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags,
        });
        return { ...item, tags: nextTags };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, ids);
      }
    },
    [items, pushUndo, persistChanges]
  );

  const handleRemoveTag = useCallback(
    (id: string, tag: string) => {
      const entries: HistoryEntry[] = [];
      const nextItems = items.map((item) => {
        if (item.id !== id || !item.tags.includes(tag)) return item;
        const nextTags = item.tags.filter((t) => t !== tag);
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags,
        });
        return { ...item, tags: nextTags };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItems(nextItems);
        persistChanges(nextItems, [id]);
      }
    },
    [items, pushUndo, persistChanges]
  );

  const handleChangeDescription = useCallback(
    (id: string, description: string) => {
      const nextItems = items.map((item) =>
        item.id === id ? { ...item, description } : item
      );
      setItems(nextItems);
      persistChanges(nextItems, [id]);
    },
    [items, persistChanges]
  );

  const handleGridSelect = useCallback(
    (id: string, e: MouseEvent) => {
      if (e.shiftKey && selectedId) {
        const start = filteredItems.findIndex((i) => i.id === selectedId);
        const end = filteredItems.findIndex((i) => i.id === id);
        if (start >= 0 && end >= 0) {
          const [lo, hi] = start <= end ? [start, end] : [end, start];
          setSelectedIds(filteredItems.slice(lo, hi + 1).map((i) => i.id));
          return;
        }
      }
      if (e.ctrlKey || e.metaKey) {
        setSelectedIds((prev) =>
          prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]
        );
        setSelectedId(id);
        return;
      }
      setSelectedId(id);
      setSelectedIds([id]);
    },
    [selectedId, filteredItems]
  );

  const handleCopyFiles = useCallback(
    async (targetItems: MediaItem[]) => {
      const paths = targetItems
        .map((i) => i.jpg_path || i.raw_path || i.video_path)
        .filter((p): p is string => Boolean(p));
      if (paths.length === 0) return;
      try {
        await invoke("copy_files_to_clipboard", { paths });
        showToast(
          `已复制 ${paths.length} 个文件到剪贴板，可直接 ${MOD_KEY}+V 粘贴`
        );
      } catch (err) {
        showToast(`复制失败: ${String(err)}`);
      }
    },
    [showToast]
  );

  const handleRevealFile = useCallback((path: string) => {
    invoke("reveal_in_explorer", { path }).catch((e) =>
      console.error("Reveal failed:", e)
    );
  }, []);

  const clampPanForScale = useCallback(
    (nextX: number, nextY: number, nextScale: number) => {
      if (!viewportRef.current || !imgRef.current || nextScale <= 1.02) {
        return { x: 0, y: 0 };
      }
      const vp = viewportRef.current.getBoundingClientRect();
      const baseW = imgRef.current.offsetWidth;
      const baseH = imgRef.current.offsetHeight;
      const maxTx = Math.max(0, (baseW * nextScale - vp.width) / 2);
      const maxTy = Math.max(0, (baseH * nextScale - vp.height) / 2);
      return { x: clamp(nextX, maxTx), y: clamp(nextY, maxTy) };
    },
    []
  );

  const applyAnchorZoom = useCallback(
    (targetScale: number, clientX?: number, clientY?: number) => {
      const clampedScale = Math.min(MAX_SCALE, Math.max(MIN_SCALE, targetScale));
      if (clampedScale <= 1.02) {
        resetZoom();
        return;
      }
      if (!viewportRef.current) {
        setScale(clampedScale);
        return;
      }
      const vp = viewportRef.current.getBoundingClientRect();
      const centerX = vp.left + vp.width / 2;
      const centerY = vp.top + vp.height / 2;
      const offsetX = clientX !== undefined ? clientX - centerX : 0;
      const offsetY = clientY !== undefined ? clientY - centerY : 0;
      const ratio = clampedScale / scale;
      const rawX = offsetX - (offsetX - pan.x) * ratio;
      const rawY = offsetY - (offsetY - pan.y) * ratio;

      setScale(clampedScale);
      setPan(clampPanForScale(rawX, rawY, clampedScale));
    },
    [scale, pan, clampPanForScale, resetZoom]
  );

  useEffect(() => {
    try {
      localStorage.setItem("image_select_card_width", String(cardMinWidth));
    } catch {}
  }, [cardMinWidth]);

  const handleOpenContextMenu = useCallback(
    (item: MediaItem, e: MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const inSelection = selectedIdSet.has(item.id);
      const targetIds =
        inSelection && selectedIds.length > 1 ? selectedIds : [item.id];
      if (!inSelection) {
        setSelectedId(item.id);
        setSelectedIds([item.id]);
      }
      const targetSet = new Set(targetIds);
      const targetItems = items.filter((i) => targetSet.has(i.id));
      setContextMenu({
        x: e.clientX,
        y: e.clientY,
        item,
        targetIds,
        targetItems,
      });
    },
    [selectedIds, items]
  );

  const handleCopyPath = useCallback(
    async (path: string) => {
      try {
        await navigator.clipboard.writeText(path);
        showToast("已复制文件路径");
      } catch {
        showToast(path);
      }
    },
    [showToast]
  );

  // Global keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (showSettings) {
        if (e.key === "Escape") setShowSettings(false);
        return;
      }
      if (showTutorial && tutorialStep === 0) {
        return;
      }
      if (showShortcuts) {
        if (e.key === "Escape" || e.key === "?") setShowShortcuts(false);
        return;
      }
      if (showExtractModal) {
        if (e.key === "Escape" && !extracting) setShowExtractModal(false);
        return;
      }
      if (pendingTrashItems) {
        if (e.key === "Escape" && !trashing) setPendingTrashItems(null);
        return;
      }
      if (showIngestModal || showAiModal) {
        return;
      }
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
        if (e.key === "Escape") {
          (e.target as HTMLElement).blur();
        }
        return;
      }

      if (clientMode) {
        if (e.key === "Tab" || e.key === "Escape") {
          e.preventDefault();
          setClientMode(false);
        } else if (e.key === "ArrowRight") {
          e.preventDefault();
          goRelative(1);
        } else if (e.key === "ArrowLeft") {
          e.preventDefault();
          goRelative(-1);
        } else if (
          (e.key === "p" || e.key === "P" || e.key === "1") &&
          activeItem
        ) {
          e.preventDefault();
          updateItemsStatus(
            [activeItem.id],
            activeItem.status === "keep" ? "pending" : "keep",
            false
          );
        }
        return;
      }

      if (e.key === "Tab" && filteredItems.length > 0) {
        e.preventDefault();
        setClientMode(true);
        return;
      }

      if (e.key === "?" || (e.shiftKey && e.key === "/")) {
        e.preventDefault();
        setShowShortcuts(true);
        return;
      }

      if (e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const starTargetIds =
          selectedIds.length > 1
            ? selectedIds
            : activeItem
            ? [activeItem.id]
            : [];
        const codeMatch = /^Digit([0-5])$/.exec(e.code);
        if (codeMatch && starTargetIds.length > 0) {
          e.preventDefault();
          const num = Number(codeMatch[1]);
          updateItemsRating(starTargetIds, num);
          showToast(num === 0 ? "已清除星级" : `已设为 ${num}★`);
          return;
        }
      }

      if (e.key === "Escape") {
        if (viewMode === "single") {
          if (scale > 1.05) {
            e.preventDefault();
            resetZoom();
            return;
          }
          if (selectedIds.length > 1) {
            e.preventDefault();
            setSelectedIds(activeItem ? [activeItem.id] : []);
            return;
          }
          e.preventDefault();
          setViewMode(prevNonSingleViewRef.current);
          return;
        }
        if (selectedIds.length > 1) {
          e.preventDefault();
          setSelectedIds(activeItem ? [activeItem.id] : []);
          return;
        }
        if (viewMode === "compare") {
          e.preventDefault();
          setViewMode("grid");
          return;
        }
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) handleRedo();
        else handleUndo();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y") {
        e.preventDefault();
        handleRedo();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        if (filteredItems.length > 0) {
          e.preventDefault();
          setSelectedIds(filteredItems.map((i) => i.id));
        }
        return;
      }

      const selectedList = selectedItemsList;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") {
        const targets =
          selectedList.length > 0 ? selectedList : activeItem ? [activeItem] : [];
        if (targets.length > 0) {
          e.preventDefault();
          handleCopyFiles(targets);
        }
        return;
      }

      if (e.ctrlKey || e.metaKey || e.altKey) {
        return;
      }

      const actionTargetIds =
        selectedIds.length > 1
          ? selectedIds
          : activeItem
          ? [activeItem.id]
          : [];
      const isBatch = selectedIds.length > 1;

      switch (e.key) {
        case "ArrowRight":
          e.preventDefault();
          if (viewMode === "grid") moveGridSelection(1);
          else goRelative(1);
          break;
        case "ArrowLeft":
          e.preventDefault();
          if (viewMode === "grid") moveGridSelection(-1);
          else goRelative(-1);
          break;
        case "ArrowDown":
          if (viewMode === "grid") {
            e.preventDefault();
            moveGridSelection(Math.max(1, gridColsRef.current));
          }
          break;
        case "ArrowUp":
          if (viewMode === "grid") {
            e.preventDefault();
            moveGridSelection(-Math.max(1, gridColsRef.current));
          }
          break;
        case "Enter":
          if (viewMode === "grid" && activeItem) {
            e.preventDefault();
            setViewMode("single");
            resetZoom();
          }
          break;
        case "p":
        case "P":
        case "1":
          if (actionTargetIds.length > 0) {
            e.preventDefault();
            updateItemsStatus(
              actionTargetIds,
              "keep",
              !isBatch && viewMode === "single"
            );
          }
          break;
        case "x":
        case "X":
        case "2":
          if (actionTargetIds.length > 0) {
            e.preventDefault();
            updateItemsStatus(
              actionTargetIds,
              "reject",
              !isBatch && viewMode === "single"
            );
          }
          break;
        case "u":
        case "U":
        case "0":
          if (actionTargetIds.length > 0) {
            e.preventDefault();
            updateItemsStatus(actionTargetIds, "pending", false);
          }
          break;
        case "t":
        case "T":
          e.preventDefault();
          if (!showInspector) setShowInspector(true);
          setTimeout(() => tagInputRef.current?.focus(), 40);
          break;
        case "g":
        case "G":
          e.preventDefault();
          setViewMode((m) => (m === "grid" ? "single" : "grid"));
          break;
        case "c":
        case "C":
          e.preventDefault();
          setViewMode((m) => (m === "compare" ? "grid" : "compare"));
          break;
        case "z":
        case "Z":
          if (viewMode === "single" && activeItem?.media_type === "image") {
            e.preventDefault();
            if (scale > 1.05) resetZoom();
            else applyAnchorZoom(2.2);
          }
          break;
        case "f":
        case "F":
          e.preventDefault();
          setFocusAssistOn((prev) => {
            const next = !prev;
            if (viewMode === "grid") {
              showToast(
                next
                  ? "已开启合焦辅助（进入大图或对比视图可见）"
                  : "已关闭合焦辅助"
              );
            }
            return next;
          });
          break;
        case "j":
        case "J":
          e.preventDefault();
          setShowExposureZebra((prev) => {
            const next = !prev;
            if (viewMode === "grid") {
              showToast(
                next
                  ? "已开启高光/暗部曝光斑马纹（进入大图或对比视图可见）"
                  : "已关闭曝光斑马纹"
              );
            }
            return next;
          });
          break;
        case "e":
        case "E":
          if (viewMode !== "grid") {
            e.preventDefault();
            setExposureBoost((prev) => {
              const next: ExposureBoost = prev === 0 ? 1 : prev === 1 ? 2 : 0;
              showToast(
                next === 0
                  ? "曝光预览已还原 (0 EV)"
                  : `暗部临时提亮 +${next} EV（不改变原图）`
              );
              return next;
            });
          }
          break;
        case "r":
        case "R":
          if (!e.ctrlKey && !e.metaKey && !e.altKey && actionTargetIds.length > 0) {
            e.preventDefault();
            updateItemsTransform(actionTargetIds, e.shiftKey ? "ccw90" : "cw90");
          }
          break;
        case "l":
        case "L":
          e.preventDefault();
          setShowLoupe((prev) => {
            const next = !prev;
            if (next && scale > 1.02) resetZoom();
            if (viewMode !== "single") {
              showToast(
                next ? "已开启放大镜（进入大图精审悬停可用）" : "已关闭放大镜"
              );
            }
            return next;
          });
          break;
        case "k":
        case "K":
          e.preventDefault();
          setShowCloseupStrip((prev) => {
            const next = !prev;
            if (viewMode !== "single") {
              showToast(
                next
                  ? "已开启 1:1 焦点特写小窗（进入大图精审可见）"
                  : "已关闭焦点特写小窗"
              );
            }
            return next;
          });
          break;
        case " ":
          if (
            viewMode === "single" &&
            activeItem?.media_type === "video" &&
            videoRef.current
          ) {
            e.preventDefault();
            if (videoRef.current.paused) videoRef.current.play();
            else videoRef.current.pause();
          }
          break;
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    showSettings,
    showTutorial,
    tutorialStep,
    showShortcuts,
    showExtractModal,
    pendingTrashItems,
    trashing,
    clientMode,
    showIngestModal,
    extracting,
    goRelative,
    moveGridSelection,
    activeItem,
    filteredItems,
    selectedIds,
    selectedItemsList,
    handleCopyFiles,
    handleUndo,
    handleRedo,
    updateItemsStatus,
    updateItemsRating,
    updateItemsTransform,
    showToast,
    viewMode,
    showInspector,
    scale,
    resetZoom,
    applyAnchorZoom,
  ]);

  const handleChooseExtractDir = async () => {
    const selected = await invoke<string | null>("pick_folder", {
      title: "选择提取目标文件夹",
    });
    if (selected) setExtractDir(selected);
  };

  const filteredKeepItems = useMemo(
    () => filteredItems.filter((i) => i.status === "keep"),
    [filteredItems]
  );

  const activeScopeInfo = useMemo(() => {
    if (activeProjectId) {
      const p = library.projects.find((x) => x.id === activeProjectId);
      if (p) {
        return {
          isProject: true,
          title: p.name,
          subtitle: p.note || `${p.folders.length} 个文件夹`,
        };
      }
    }
    if (activePaths.length === 1) {
      const n = normPath(activePaths[0]);
      const h = library.history.find((x) => normPath(x.path) === n);
      const base = folderBaseName(activePaths[0]);
      return {
        isProject: false,
        title: h?.note?.trim() || base,
        subtitle: h?.note?.trim() ? base : activePaths[0],
      };
    }
    return null;
  }, [activeProjectId, activePaths, library]);

  const markTutorialDone = useCallback(() => {
    try {
      localStorage.setItem(TUTORIAL_DONE_KEY, "1");
    } catch {}
    persistLibrary({ ...libraryRef.current, tutorial_completed: true }, true);
  }, [persistLibrary]);

  const handleSkipTutorial = useCallback(() => {
    markTutorialDone();
    setShowTutorial(false);
    showToast("已跳过教程，可在右上角「设置」中随时重新打开");
  }, [markTutorialDone, showToast]);

  const handleLoadSamples = useCallback(
    async (resetState: boolean, nextStep?: number) => {
      setSampleLoading(true);
      try {
        const sampleDir = await invoke<string>("ensure_tutorial_samples", {
          resetState,
        });
        await loadDirectories([sampleDir], false, null);
        setViewMode("grid");
        setShowSidebar(true);
        setShowInspector(true);
        if (nextStep !== undefined) {
          setTutorialStep(nextStep);
        } else {
          showToast("已载入自带无版权示例图库（6 组素材）");
        }
      } catch (err) {
        showToast(String(err));
      } finally {
        setSampleLoading(false);
      }
    },
    [loadDirectories, showToast]
  );

  const handleStartTutorial = useCallback(() => {
    setTutorialStep(0);
    setShowTutorial(true);
  }, []);

  const handleTutorialStepChange = useCallback(
    (nextStep: number) => {
      setTutorialStep(nextStep);
      if (nextStep === 1 || nextStep === 2) {
        setShowSidebar(true);
        setViewMode("grid");
      } else if (nextStep === 3) {
        setShowInspector(true);
        if (viewMode === "compare") setViewMode("grid");
      } else if (nextStep === 4) {
        const sharp =
          items.find((i) => i.base_name.includes("02_建筑网格")) ?? items[0];
        if (sharp) {
          setSelectedId(sharp.id);
          setSelectedIds([sharp.id]);
        }
        setViewMode("single");
        resetZoom();
      } else if (nextStep === 5) {
        const sharp = items.find((i) => i.base_name.includes("02_建筑网格"));
        const blur = items.find((i) => i.base_name.includes("03_建筑网格"));
        if (sharp && blur) {
          setSelectedId(sharp.id);
          setSelectedIds([sharp.id, blur.id]);
        } else if (filteredItems.length >= 2) {
          setSelectedId(filteredItems[0].id);
          setSelectedIds([filteredItems[0].id, filteredItems[1].id]);
        }
        setViewMode("compare");
      } else if (nextStep === 6) {
        setShowInspector(true);
        const target =
          items.find((i) => i.base_name.includes("06_标准色彩")) ??
          items.find((i) => i.base_name.includes("01_金色山峦")) ??
          items[0];
        if (target) {
          setSelectedId(target.id);
          setSelectedIds([target.id]);
        }
        setViewMode("single");
        resetZoom();
      } else if (nextStep === 7) {
        setShowInspector(true);
      }
    },
    [items, filteredItems, viewMode, resetZoom]
  );

  const handleFinishTutorialKeep = useCallback(() => {
    markTutorialDone();
    setShowTutorial(false);
    showToast("新手教程已完成！可继续使用例图练习或打开本地文件夹");
  }, [markTutorialDone, showToast]);

  const handleFinishTutorialClear = useCallback(() => {
    markTutorialDone();
    setShowTutorial(false);
    setActivePaths([]);
    setActiveProjectId(null);
    setSubdirFilter(null);
    setItems([]);
    setSelectedId(null);
    setSelectedIds([]);
    setErrorMsg("");
    showToast("新手教程已完成！选择或拖入文件夹即可开始审片");
  }, [markTutorialDone, showToast]);

  const tutorialLiveStatus: TutorialLiveStatus = useMemo(
    () => ({
      multiSelected: selectedIds.length >= 2,
      hasMarked: stats.keep + stats.reject > 0,
      hasTagged: allTags.length > 0,
      isZoomed: scale > 1.05,
    }),
    [selectedIds.length, stats.keep, stats.reject, allTags.length, scale]
  );

  const handleRunExtract = async () => {
    const targets =
      extractScope === "keep_all"
        ? items.filter((i) => i.status === "keep")
        : extractScope === "filtered_keep"
        ? filteredKeepItems
        : filteredItems;
    if (targets.length === 0 || !extractDir) return;
    setExtracting(true);
    setExtractProgress(null);
    setExtractResult(null);
    try {
      const res = await invoke<ExtractResult>("extract_kept_files", {
        items: targets.map((k) => ({
          root_dir: k.root_dir || rootDir,
          dir_path: k.dir_path,
          jpg_path: k.jpg_path,
          raw_path: k.raw_path,
          video_path: k.video_path,
          tags: k.tags,
        })),
        rootDir,
        targetDir: extractDir,
        mode: extractMode,
        rawOption,
        folderLayout,
      });
      setExtractResult(res);
      if (extractMode === "move" && activePaths.length > 0) {
        await loadDirectories(activePaths, recursive, activeProjectId);
      }
    } catch (err) {
      setExtractResult({
        extracted_images: 0,
        extracted_raws: 0,
        extracted_videos: 0,
        cancelled: false,
        errors: [String(err)],
      });
    } finally {
      setExtracting(false);
    }
  };

  const handleCancelExtract = () => {
    invoke("cancel_extract").catch(() => {});
  };

  const activePreviewSrc = activeItem ? resolvePreviewSrc(activeItem) : null;
  const isZoomed = scale > 1.05;
  const isBatchSelected = selectedIds.length > 1;
  const actionTargetIds = isBatchSelected
    ? selectedIds
    : activeItem
    ? [activeItem.id]
    : [];

  useEffect(() => {
    setVideoUnsupported(false);
    setActiveFocusMeta(null);
    if (viewMode === "single" && activePreviewSrc) {
      setImgLoaded(
        Boolean(imgRef.current?.complete && imgRef.current?.naturalWidth > 0)
      );
    }
  }, [viewMode, activePreviewSrc, activeItem?.id]);

  // Live UI Control Bridge listener for Option 2 MCP (`image-select --mcp`)
  const mcpUiHandlerRef = useRef<
    (action: string, args: Record<string, unknown>) => Promise<unknown>
  >(async () => null);

  mcpUiHandlerRef.current = async (action, args) => {
    const buildSnapshot = () => {
      const curItems = latestItemsRef.current;
      const keptCount = curItems.filter((i) => i.status === "keep").length;
      const rejectedCount = curItems.filter((i) => i.status === "reject").length;
      return {
        active_paths: activePaths,
        active_project_id: activeProjectId,
        view_mode: viewMode,
        selected_id: selectedId,
        selected_ids: selectedIds,
        status_filter: statusFilter,
        type_filter: typeFilter,
        tag_filter: tagFilter,
        search_query: searchQuery,
        total_items: curItems.length,
        filtered_items_count: filteredItems.length,
        kept_count: keptCount,
        rejected_count: rejectedCount,
        pending_count: curItems.length - keptCount - rejectedCount,
        focus_assist: focusAssistOn,
        exposure_clipping: showExposureZebra,
      };
    };

    switch (action) {
      case "get_ui_state":
        return buildSnapshot();

      case "open_folder": {
        const dirPath = String(args.dir_path ?? "").trim();
        if (!dirPath) throw new Error("缺少 dir_path");
        const rec =
          args.recursive === undefined ? recursive : Boolean(args.recursive);
        const focusFile =
          typeof args.focus_file === "string" ? args.focus_file : null;
        await loadDirectories([dirPath], rec, null, focusFile);
        return {
          opened: dirPath,
          total: latestItemsRef.current.length,
          selected_id: latestItemsRef.current[0]?.id ?? null,
        };
      }

      case "open_project": {
        const projId = String(args.project_id ?? "").trim();
        if (!projId) throw new Error("缺少 project_id");
        handleOpenProject(projId);
        return { opened_project_id: projId };
      }

      case "set_ui_view": {
        if (
          args.view_mode === "grid" ||
          args.view_mode === "single" ||
          args.view_mode === "compare"
        ) {
          setViewMode(args.view_mode);
        }
        if (
          args.status_filter === "all" ||
          args.status_filter === "pending" ||
          args.status_filter === "keep" ||
          args.status_filter === "reject"
        ) {
          setStatusFilter(args.status_filter);
        }
        if (
          args.type_filter === "all" ||
          args.type_filter === "image" ||
          args.type_filter === "video"
        ) {
          setTypeFilter(args.type_filter);
        }
        if (args.tag_filter !== undefined) {
          setTagFilter(
            typeof args.tag_filter === "string" && args.tag_filter.trim()
              ? args.tag_filter.trim()
              : null
          );
        }
        if (typeof args.search_query === "string") {
          setSearchQuery(args.search_query);
        }
        if (typeof args.focus_assist === "boolean") {
          setFocusAssistOn(args.focus_assist);
        }
        if (typeof args.exposure_clipping === "boolean") {
          setShowExposureZebra(args.exposure_clipping);
        }
        if (Array.isArray(args.selected_ids)) {
          const nextSel = args.selected_ids.filter(
            (x): x is string => typeof x === "string"
          );
          setSelectedIds(nextSel);
          const nextActive =
            typeof args.active_id === "string"
              ? args.active_id
              : nextSel[0] ?? null;
          setSelectedId(nextActive);
          resetZoom();
        } else if (typeof args.active_id === "string" && args.active_id.trim()) {
          setSelectedId(args.active_id);
          setSelectedIds([args.active_id]);
          resetZoom();
        }
        showToast("已同步 Agent 视图定位");
        return { applied: true, snapshot: buildSnapshot() };
      }

      case "update_items": {
        const rawUpdates = Array.isArray(args.updates) ? args.updates : [];
        const updateMap = new Map<string, Record<string, unknown>>();
        for (const row of rawUpdates) {
          if (row && typeof row === "object" && typeof (row as { id?: unknown }).id === "string") {
            updateMap.set((row as { id: string }).id, row as Record<string, unknown>);
          }
        }
        if (updateMap.size === 0) {
          return { updated: 0, updated_ids: [] };
        }

        const curItems = latestItemsRef.current;
        const entries: HistoryEntry[] = [];
        const changedIds: string[] = [];

        const nextItems = curItems.map((item) => {
          const upd = updateMap.get(item.id);
          if (!upd) return item;

          const nextStatus: MediaStatus =
            upd.status === "keep" ||
            upd.status === "reject" ||
            upd.status === "pending"
              ? upd.status
              : item.status;
          const nextRating =
            typeof upd.rating === "number"
              ? Math.max(0, Math.min(5, Math.round(upd.rating)))
              : item.rating ?? 0;
          const nextColor: ColorLabel =
            upd.color_label === "" ||
            upd.color_label === "red" ||
            upd.color_label === "yellow" ||
            upd.color_label === "green" ||
            upd.color_label === "blue" ||
            upd.color_label === "purple"
              ? upd.color_label
              : item.color_label ?? "";
          const nextDesc =
            typeof upd.description === "string"
              ? upd.description
              : item.description;

          let nextTags = Array.isArray(upd.tags)
            ? Array.from(
                new Set(
                  upd.tags
                    .filter((t): t is string => typeof t === "string")
                    .map((t) => t.trim().replace(/^#+/, "").trim())
                    .filter(Boolean)
                )
              )
            : [...item.tags];

          if (Array.isArray(upd.add_tags)) {
            for (const rawT of upd.add_tags) {
              if (typeof rawT !== "string") continue;
              const clean = rawT.trim().replace(/^#+/, "").trim();
              if (clean && !nextTags.includes(clean)) nextTags.push(clean);
            }
          }
          if (Array.isArray(upd.remove_tags)) {
            const remSet = new Set(
              upd.remove_tags
                .filter((t): t is string => typeof t === "string")
                .map((t) => t.trim().replace(/^#+/, "").trim())
            );
            nextTags = nextTags.filter((t) => !remSet.has(t));
          }

          entries.push({
            id: item.id,
            prevStatus: item.status,
            nextStatus,
            prevTags: item.tags,
            nextTags,
            prevRating: item.rating ?? 0,
            nextRating,
            prevColor: item.color_label ?? "",
            nextColor,
            prevDescription: item.description,
            nextDescription: nextDesc,
          });
          changedIds.push(item.id);
          return {
            ...item,
            status: nextStatus,
            rating: nextRating,
            color_label: nextColor,
            tags: nextTags,
            description: nextDesc,
          };
        });

        if (changedIds.length > 0) {
          pushUndo(entries);
          setItems(nextItems);
          persistChanges(nextItems, changedIds);
          await flushPendingSaves();
          showToast(`Agent 已更新 ${changedIds.length} 项素材（${MOD_KEY}+Z 可撤销）`);
        }
        return { updated: changedIds.length, updated_ids: changedIds };
      }

      case "undo_redo": {
        const dir = args.direction === "redo" ? "redo" : "undo";
        if (dir === "redo") handleRedo();
        else handleUndo();
        return { direction: dir, executed: true };
      }

      default:
        throw new Error(`未知桌面控制指令: ${action}`);
    }
  };

  useEffect(() => {
    let unlistenMcp: (() => void) | undefined;
    listen<{ request_id: string; action: string; args?: Record<string, unknown> }>(
      "mcp-ui-command",
      async (ev) => {
        const { request_id, action, args } = ev.payload;
        try {
          const payload = await mcpUiHandlerRef.current(action, args ?? {});
          await invoke("mcp_bridge_reply", {
            requestId: request_id,
            ok: true,
            payload: payload ?? null,
          });
        } catch (err) {
          await invoke("mcp_bridge_reply", {
            requestId: request_id,
            ok: false,
            payload: String(err),
          });
        }
      }
    ).then((fn) => {
      unlistenMcp = fn;
    });
    return () => {
      unlistenMcp?.();
    };
  }, []);

  return (
    <div className="relative flex flex-col h-screen w-screen overflow-hidden bg-[var(--cds-surface-0)] text-[var(--cds-text-primary)]">
      {/* Drag-and-Drop Overlay */}
      {isDragOver && (
        <div
          className="fixed inset-0 z-50 bg-[var(--cds-accent-subtle)] backdrop-blur-[2px] flex items-center justify-center pointer-events-none"
          style={{
            boxShadow: "var(--cds-shadow-drop-glow)",
          }}
        >
          <div className="liquid-glass px-6 py-4 rounded-2xl flex items-center gap-3 text-sm font-medium text-[var(--cds-text-primary)]">
            <FolderOpen className="w-5 h-5 text-[var(--cds-text-accent)]" />
            <span>松开鼠标导入文件夹或素材</span>
          </div>
        </div>
      )}

      {/* Unified Desktop Header Strip (CDS Toolbar) */}
      <header
        data-cds="Toolbar"
        style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
        className="h-[56px] shrink-0 border-b border-[var(--cds-border)] bg-surface-1 px-3.5 flex items-center justify-between gap-2 z-30"
      >
        {/* Leading Group: Sidebar toggle + Import sources */}
        <div className="flex items-center gap-1.5 shrink-0">
          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="切换左侧边栏"
            onClick={() => setShowSidebar((s) => !s)}
            className={
              showSidebar
                ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)]"
                : ""
            }
            icon={<PanelLeft className="w-4 h-4" />}
          />

          <CdsButton
            variant="secondary"
            size="md"
            onClick={handleOpenFolder}
            icon={<FolderOpen className="w-4 h-4 text-[var(--cds-text-accent)]" />}
          >
            打开文件夹
          </CdsButton>

          <CdsButton
            variant="ghost"
            size="md"
            onClick={() => setShowIngestModal(true)}
            title="从 SD / CFexpress 等存储卡一键拷入本地硬盘并直接审片"
            icon={<HardDriveDownload className="w-4 h-4 text-[var(--cds-text-accent)] shrink-0" />}
          >
            <span className="hidden xl:inline">一键拷卡</span>
          </CdsButton>

          <div className="shrink-0 pl-2 border-l border-[var(--cds-alpha-2)] hidden lg:block">
            <ToggleSwitch
              checked={recursive}
              onChange={(next) => {
                setRecursive(next);
                if (activePaths.length > 0) {
                  loadDirectories(activePaths, next, activeProjectId);
                }
              }}
              label="子目录"
            />
          </div>

          {activeScopeInfo && (
            <div
              className="hidden 2xl:flex items-center gap-1.5 px-3 h-8 rounded-full bg-[var(--cds-alpha-1)] max-w-[180px]"
              title={`${activeScopeInfo.title} · ${activeScopeInfo.subtitle}`}
            >
              {activeScopeInfo.isProject && (
                <FolderKanban className="w-3.5 h-3.5 text-[var(--cds-text-accent)] shrink-0" />
              )}
              <span className="text-[12.5px] font-medium text-[var(--cds-text-primary)] truncate">
                {activeScopeInfo.title}
              </span>
            </div>
          )}
        </div>

        {/* Center Group: View Switcher + Sort + Search */}
        <div className="flex items-center gap-1.5 min-w-0 flex-1 justify-center">
          <SegmentedControl<ViewMode>
            ariaLabel="视图模式切换"
            value={viewMode}
            onChange={setViewMode}
            className="w-[252px] xl:w-[270px] shrink-0"
            tabs={[
              { id: "grid", label: "网格相册" },
              { id: "single", label: "大图精审" },
              { id: "compare", label: "并排对比" },
            ]}
          />

          <div
            className="flex items-center h-9 rounded-full bg-[var(--cds-fill-secondary)] px-1.5 gap-0.5 shrink-0"
            style={{ boxShadow: "inset 0 0 0 var(--cds-ring-hairline) var(--cds-alpha-2)" }}
          >
            <select
              aria-label="排序依据"
              value={sortKey}
              onChange={(e) => handleChangeSortKey(e.target.value as SortKey)}
              className="bg-transparent text-[13px] text-[var(--cds-text-secondary)] outline-none cursor-pointer pl-1.5 pr-0.5 h-8 rounded-full"
            >
              {(Object.keys(SORT_KEY_LABELS) as SortKey[]).map((k) => (
                <option key={k} value={k}>
                  {SORT_KEY_LABELS[k]}
                </option>
              ))}
            </select>
            <button
              type="button"
              aria-label="切换升序降序"
              onClick={handleToggleSortDir}
              className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer"
              title={sortDir === "asc" ? "当前升序" : "当前降序"}
            >
              <ArrowDownUp className="w-3.5 h-3.5" />
            </button>
          </div>

          <div className="relative flex-1 min-w-[88px] max-w-[220px]">
            <Search className="w-4 h-4 text-[var(--cds-text-muted)] absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="搜文件名 / 标签…"
              className="w-full h-9 pl-9 pr-8 rounded-full bg-[var(--cds-fill-secondary)] text-[13.5px] text-[var(--cds-text-primary)] placeholder:text-[var(--cds-text-muted)] transition-colors hover:bg-[var(--cds-fill-secondary-hover)]"
              style={{ boxShadow: "inset 0 0 0 var(--cds-ring-hairline) var(--cds-alpha-2)" }}
            />
            {searchQuery && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={() => setSearchQuery("")}
                className="w-6 h-6 rounded-full absolute right-1 top-1/2 -translate-y-1/2 flex items-center justify-center text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] hover:bg-[var(--cds-alpha-1)] cursor-pointer"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}
          </div>
        </div>

        {/* Trailing Group: History + Utilities + AI + Inspector + Single Primary CTA */}
        <div className="flex items-center gap-1 shrink-0">
          <div className="hidden xl:flex items-center gap-0.5 pr-1 border-r border-[var(--cds-alpha-2)]">
            <CdsButton
              variant="ghost"
              size="iconSm"
              aria-label="撤销"
              disabled={undoStack.length === 0}
              onClick={handleUndo}
              title={`撤销 (${MOD_KEY}+Z)`}
              icon={<Undo2 className="w-3.5 h-3.5" />}
            />
            <CdsButton
              variant="ghost"
              size="iconSm"
              aria-label="重做"
              disabled={redoStack.length === 0}
              onClick={handleRedo}
              title={`重做 (${MOD_KEY}+Shift+Z)`}
              icon={<Redo2 className="w-3.5 h-3.5" />}
            />
          </div>

          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="快捷键速查"
            onClick={() => setShowShortcuts(true)}
            title="快捷键速查 (?)"
            icon={<HelpCircle className="w-4 h-4" />}
          />

          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="软件设置"
            onClick={() => setShowSettings(true)}
            title="软件设置与新手教程"
            className={showSettings ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)]" : ""}
            icon={<Settings className="w-4 h-4" />}
          />

          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="切换浅色/深色外观"
            onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
            title={theme === "dark" ? "切换浅色外观" : "切换暗黑模式"}
            icon={theme === "dark" ? <Sun className="w-4 h-4" /> : <Moon className="w-4 h-4" />}
          />

          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="客户选片模式"
            disabled={filteredItems.length === 0}
            onClick={() => setClientMode(true)}
            title="客户沉浸式选片演示模式 (Tab)"
            icon={<Presentation className="w-4 h-4" />}
          />

          <CdsButton
            variant="onContent"
            size="md"
            aria-label="AI 视觉审片助手"
            onClick={() => {
              const cfg = libraryRef.current.ai_config ?? DEFAULT_AI_CONFIG;
              setAiModalInitialTab(isAiConfigReady(cfg) ? "review" : "config");
              setShowAiModal(true);
            }}
            title="AI 视觉大模型智能审片 / 自动打标 / 连拍优选"
            className={`!px-2.5 text-[var(--cds-text-primary)] ${showAiModal ? "ring-1 ring-[var(--cds-fill-accent)]" : ""}`}
            icon={<Bot className="w-3.5 h-3.5 text-[var(--cds-text-primary)]" />}
            indicator={
              aiRunning ? (
                <span className="cds-status-dot" data-kind="running" />
              ) : isAiConfigReady(library.ai_config ?? DEFAULT_AI_CONFIG) ? (
                <span className="cds-status-dot" data-kind="ready" />
              ) : undefined
            }
          >
            <span className="hidden 2xl:inline">AI 审片</span>
          </CdsButton>

          <CdsButton
            variant="ghost"
            size="icon"
            aria-label="切换右侧属性检查器"
            onClick={() => setShowInspector((s) => !s)}
            className={showInspector ? "bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)]" : ""}
            icon={<PanelRight className="w-4 h-4" />}
          />

          <CdsButton
            variant={stats.keep > 0 || allKeepCount > 0 ? "accent" : "secondary"}
            size="md"
            data-tour="extract-btn"
            disabled={allKeepCount === 0 && filteredItems.length === 0}
            onClick={() => {
              setExtractResult(null);
              setExtractProgress(null);
              if (allKeepCount === 0 && filteredItems.length > 0) {
                setExtractScope("filtered_all");
              } else {
                setExtractScope("keep_all");
              }
              setShowExtractModal(true);
            }}
            className="ml-0.5 tabular-nums"
            icon={<FolderOutput className="w-3.5 h-3.5" />}
          >
            提取文件 ({stats.keep})
          </CdsButton>
        </div>
      </header>

      {/* Razor-thin Global Review Progress Bar */}
      {stats.total > 0 && (
        <div
          className="h-[2px] w-full bg-[var(--cds-alpha-1)] flex shrink-0"
          title={`已审核 ${stats.keep + stats.reject} / ${stats.total}（保留 ${stats.keep} · 去除 ${stats.reject}）`}
        >
          <div
            className="h-full bg-emerald-500 transition-all duration-200"
            style={{ width: `${(stats.keep / stats.total) * 100}%` }}
          />
          <div
            className="h-full bg-rose-500/80 transition-all duration-200"
            style={{ width: `${(stats.reject / stats.total) * 100}%` }}
          />
        </div>
      )}

      {/* Main 3-Column Split View */}
      <div className="flex-1 flex min-h-0 overflow-hidden relative">
        {/* Left Sidebar */}
        {showSidebar && (
          <>
            <Sidebar
              width={effectiveSidebarWidth}
              typeFilter={typeFilter}
            setTypeFilter={setTypeFilter}
            statusFilter={statusFilter}
            setStatusFilter={setStatusFilter}
            tagFilter={tagFilter}
            setTagFilter={setTagFilter}
            ratingFilter={ratingFilter}
            setRatingFilter={setRatingFilter}
            colorFilter={colorFilter}
            setColorFilter={setColorFilter}
            cameraFilter={cameraFilter}
            setCameraFilter={setCameraFilter}
            lensFilter={lensFilter}
            setLensFilter={setLensFilter}
            dateFilter={dateFilter}
            setDateFilter={setDateFilter}
            cameraOptions={cameraOptions}
            lensOptions={lensOptions}
            dateOptions={dateOptions}
            onResetFilters={resetAllFilters}
            onTrashRejected={() => {
              const rej = scopedItems.filter((i) => i.status === "reject");
              if (rej.length > 0) setPendingTrashItems(rej);
            }}
            stats={stats}
            allTags={allTags}
            cacheStats={cacheStats}
            onClearCache={handleClearCache}
            activePaths={activePaths}
            activeProjectId={activeProjectId}
            projects={library.projects}
            history={library.history}
            onOpenFolder={(p) => loadDirectory(p, recursive)}
            onOpenProject={(pId) => handleOpenProject(pId)}
            onOpenProjectSubdir={(pId, subPath) => handleOpenProject(pId, subPath)}
            subdirFilter={subdirFilter}
            onSelectSubdirFilter={handleSelectSubdirFilter}
            projectSubdirsMap={projectSubdirsMap}
            liveSubdirStatsMap={liveSubdirStatsMap}
            activeSubdirs={activeSubdirs}
            allItemsCount={items.length}
            onCreateProject={handleCreateProject}
            onUpdateProjectMeta={handleUpdateProjectMeta}
            onDeleteProject={handleDeleteProject}
            onAddFolderToProject={handleAddFolderToProject}
            onUpdateProjectFolderNote={handleUpdateProjectFolderNote}
            onRemoveFolderFromProject={handleRemoveFolderFromProject}
            onUpdateHistoryNote={handleUpdateHistoryNote}
            onRemoveHistoryEntry={handleRemoveHistoryEntry}
            missingPaths={missingPaths}
            onRelocateFolder={(path, projId) => {
              const pObj = projId
                ? libraryRef.current.projects.find((pr) => pr.id === projId)
                : null;
              setRelocateRequest({
                mode: "single",
                missingPaths: [path],
                validPaths: [],
                projectId: projId ?? null,
                projectName: pObj?.name ?? null,
              });
            }}
          />
            <VerticalPaneResizer
              ariaLabel="调整左侧边栏宽度"
              title="左右拖动调整左侧边栏宽度（双击还原默认）"
              onDragStart={() => {
                dragStartSidebarWRef.current = effectiveSidebarWidth;
              }}
              onDragDelta={(dx) => {
                const maxAllowed = Math.min(
                  MAX_SIDEBAR_W,
                  Math.max(
                    MIN_SIDEBAR_W,
                    windowWidth - MIN_CENTER_W - (showInspector ? effectiveInspectorWidth : 0)
                  )
                );
                setSidebarWidth(
                  Math.max(
                    MIN_SIDEBAR_W,
                    Math.min(maxAllowed, Math.round(dragStartSidebarWRef.current + dx))
                  )
                );
              }}
              onReset={() => setSidebarWidth(DEFAULT_SIDEBAR_W)}
            />
          </>
        )}

        {/* Center Stage */}
        <div
          data-cds="Page"
          data-tour="stage"
          className="bg-surface-0 flex-1 h-full flex flex-col min-w-0 relative"
        >
          {!loading &&
            !errorMsg &&
            items.length > 0 &&
            prewarmProgress &&
            prewarmProgress.total > 0 && (
              <div
                style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
                className="shrink-0 h-8 px-4 border-b border-[var(--cds-border)] bg-surface-1 flex items-center gap-3 z-20"
              >
                <div className="flex items-center gap-1.5 text-[12px] text-[var(--cds-text-secondary)] shrink-0">
                  {prewarmProgress.done ? (
                    <CheckCircle2 className="w-3.5 h-3.5 text-emerald-500" />
                  ) : (
                    <Loader2 className="w-3.5 h-3.5 text-[var(--cds-text-accent)] animate-spin" />
                  )}
                  <span className="font-medium">
                    {prewarmProgress.done ? "预览加载完成" : "正在加载照片预览"}
                  </span>
                </div>
                <div className="flex-1 max-w-[360px] h-1.5 rounded-full bg-[var(--cds-alpha-1)] overflow-hidden">
                  <div
                    className={`h-full rounded-full transition-all duration-150 ${
                      prewarmProgress.done
                        ? "bg-emerald-500"
                        : "bg-[var(--cds-fill-accent)]"
                    }`}
                    style={{
                      width: `${Math.min(
                        100,
                        Math.round(
                          (prewarmProgress.loaded / prewarmProgress.total) * 100
                        )
                      )}%`,
                    }}
                  />
                </div>
                <span className="font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)] shrink-0">
                  {prewarmProgress.loaded}/{prewarmProgress.total}（
                  {Math.min(
                    100,
                    Math.round(
                      (prewarmProgress.loaded / prewarmProgress.total) * 100
                    )
                  )}
                  %）
                </span>
              </div>
            )}

          {!loading &&
            !errorMsg &&
            items.length > 0 &&
            subdirFilter && (() => {
              const subNorm = normPath(subdirFilter.path);
              const matchedNode = activeSubdirs.find(
                (s) =>
                  Boolean(s.exact) === Boolean(subdirFilter.exact) &&
                  normPath(s.path) === subNorm
              );
              const displaySubLabel = subdirFilter.exact
                ? "根目录（直属文件）"
                : matchedNode && matchedNode.rel_path !== "."
                ? matchedNode.rel_path
                : folderBaseName(subdirFilter.path);
              return (
                <div
                  style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
                  className="shrink-0 h-8 px-4 border-b border-[var(--cds-border)] bg-surface-1 flex items-center justify-between gap-3 z-20"
                >
                  <div className="flex items-center gap-2 min-w-0 text-[12.5px] text-[var(--cds-text-secondary)]">
                    <FolderOpen className="w-3.5 h-3.5 text-[var(--cds-text-accent)] shrink-0" />
                    <span className="truncate">
                      当前子目录：
                      <strong className="text-[var(--cds-text-primary)] font-medium mx-1">
                        {displaySubLabel}
                      </strong>
                      <span className="font-mono tabular-nums text-[var(--cds-text-muted)]">
                        ({scopedItems.length} 项)
                      </span>
                    </span>
                  </div>
                  <CdsButton
                    variant="ghost"
                    size="xs"
                    onClick={() => handleSelectSubdirFilter(null)}
                  >
                    查看全部 ({items.length})
                  </CdsButton>
                </div>
              );
            })()}

          {!loading &&
            !errorMsg &&
            items.length > 0 &&
            resumePrompt && (
              <div
                style={{ borderBottomWidth: "var(--cds-ring-hairline)" }}
                className="shrink-0 h-9 px-4 border-b border-[var(--cds-border)] bg-surface-1 flex items-center justify-between gap-3 z-20"
              >
                <div className="flex items-center gap-2 min-w-0 text-[12.5px] text-[var(--cds-text-secondary)]">
                  <Clock className="w-3.5 h-3.5 text-[var(--cds-text-accent)] shrink-0" />
                  <span className="truncate">
                    上次审片位置：
                    <strong className="font-mono text-[var(--cds-text-primary)] font-medium mx-1">
                      {resumePrompt.itemName}
                    </strong>
                    <span className="font-mono tabular-nums text-[var(--cds-text-muted)]">
                      （第 {resumePrompt.index + 1}/{resumePrompt.total} 张）
                    </span>
                    ，是否回到上次位置？
                  </span>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <CdsButton
                    variant="accent"
                    size="xs"
                    onClick={() => {
                      const target = resumePrompt;
                      if (!target) return;
                      suppressLastPosRef.current = false;
                      setSelectedId(target.itemId);
                      setSelectedIds([target.itemId]);
                      setGridJumpTrigger((n) => n + 1);
                      setResumePrompt(null);
                    }}
                  >
                    是，回到上次位置
                  </CdsButton>
                  <CdsButton
                    variant="ghost"
                    size="xs"
                    onClick={() => {
                      suppressLastPosRef.current = false;
                      setResumePrompt(null);
                      if (activeItem) {
                        commitLastPosition(
                          activeItem.id,
                          activeItem.base_name,
                          activePaths,
                          activeProjectId,
                          false
                        );
                      }
                    }}
                  >
                    留在第一张
                  </CdsButton>
                </div>
              </div>
            )}

          {loading ? (
            <div className="flex-1 flex items-center justify-center p-6 bg-surface-0">
              <div className="cds-dialog-surface bg-surface-2 w-80 rounded-2xl p-6 flex flex-col items-center gap-3.5">
                <div className="w-10 h-10 rounded-full border-2 border-[var(--cds-alpha-2)] border-t-[var(--cds-fill-accent)] animate-spin" />
                <div className="text-[13px] font-medium text-[var(--cds-text-primary)] text-center">
                  {scanProgress && scanProgress.scanned > 0
                    ? `正在扫描「${scanProgress.dirName}」… 已发现 ${scanProgress.scanned} 项`
                    : "正在扫描文件夹…"}
                </div>
                <div className="w-full h-1.5 rounded-full bg-[var(--cds-alpha-1)] overflow-hidden">
                  <div className="w-1/3 h-full rounded-full bg-[var(--cds-fill-accent)] cds-progress-bar" />
                </div>
              </div>
            </div>
          ) : errorMsg ? (
            <div className="flex-1 flex items-center justify-center text-sm text-rose-500">
              {errorMsg}
            </div>
          ) : items.length === 0 ? (
            /* Welcome Card (CDS Editorial Card — Claude Voice Serif + Elevated Surface-2) */
            <div className="flex-1 flex items-center justify-center p-6 bg-surface-0 overflow-y-auto cds-scroll-fade-y">
              <div
                data-cds="Surface"
                className="w-full max-w-[540px] rounded-3xl bg-surface-2 p-8 text-center space-y-6"
                style={{ boxShadow: "var(--cds-shadow-popover)" }}
              >
                <div className="w-13 h-13 mx-auto rounded-2xl bg-[var(--cds-alpha-1)] flex items-center justify-center">
                  <Sparkles className="w-6.5 h-6.5 text-[var(--cds-text-brand)]" />
                </div>
                <div className="space-y-2">
                  <h1 className="font-voice text-[28px] font-semibold text-[var(--cds-text-primary)] leading-tight">
                    Image Select 极速审片台
                  </h1>
                  <p className="text-[14.5px] text-[var(--cds-text-secondary)] leading-relaxed max-w-[430px] mx-auto">
                    支持 JPG + RAW 自动成对与视频混审、合焦与曝光检测、并排对比及 AI 智能初筛。
                  </p>
                </div>
                <div className="space-y-2.5">
                  <CdsButton
                    variant="primary"
                    size="lg"
                    onClick={handleOpenFolder}
                    className="w-full"
                    icon={<FolderOpen className="w-4.5 h-4.5" />}
                  >
                    选择或拖入文件夹
                  </CdsButton>
                  <div className="grid grid-cols-3 gap-2.5">
                    <CdsButton
                      variant="secondary"
                      size="md"
                      onClick={() => setShowIngestModal(true)}
                      icon={<HardDriveDownload className="w-4 h-4 text-[var(--cds-text-accent)]" />}
                    >
                      一键拷卡
                    </CdsButton>
                    <CdsButton
                      variant="secondary"
                      size="md"
                      onClick={handleStartTutorial}
                      icon={<BookOpen className="w-4 h-4 text-[var(--cds-text-accent)]" />}
                    >
                      新手教程
                    </CdsButton>
                    <CdsButton
                      variant="secondary"
                      size="md"
                      isLoading={sampleLoading}
                      onClick={() => handleLoadSamples(false)}
                      icon={<Sparkles className="w-4 h-4 text-[var(--cds-text-accent)]" />}
                    >
                      {sampleLoading ? "载入中" : "自带例图"}
                    </CdsButton>
                  </div>
                </div>

                {library.projects.length > 0 && (
                  <div className="pt-4 border-t border-[var(--cds-alpha-2)] text-left space-y-2.5">
                    <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-[var(--cds-text-muted)]">
                      <FolderKanban className="w-4 h-4 text-[var(--cds-text-accent)]" />
                      <span>我的项目</span>
                    </div>
                    <div className="flex flex-wrap gap-2">
                      {library.projects.slice(0, 6).map((proj) => (
                        <CdsButton
                          key={proj.id}
                          variant="secondary"
                          size="sm"
                          onClick={() => handleOpenProject(proj.id)}
                          title={proj.note || proj.name}
                          className="max-w-full"
                          icon={<FolderKanban className="w-3.5 h-3.5 text-[var(--cds-status-warn)] shrink-0" />}
                        >
                          <span className="truncate">{proj.name}</span>
                          <span className="font-mono text-[12px] text-[var(--cds-text-muted)] ml-1 tabular-nums">
                            ({proj.folders.length})
                          </span>
                        </CdsButton>
                      ))}
                    </div>
                  </div>
                )}

                {library.history.length > 0 && (
                  <div className="pt-4 border-t border-[var(--cds-alpha-2)] text-left space-y-2">
                    <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-[var(--cds-text-muted)]">
                      <Clock className="w-4 h-4" />
                      <span>最近审片记录</span>
                    </div>
                    <div className="space-y-1.5">
                      {library.history.slice(0, 5).map((entry) => {
                        const base = folderBaseName(entry.path);
                        const isMiss = missingPaths.has(normPath(entry.path));
                        return (
                          <button
                            key={entry.path}
                            type="button"
                            onClick={() => loadDirectory(entry.path, recursive)}
                            title={
                              isMiss
                                ? `${entry.path}\n⚠ 原路径已移动或失效，点击重新选择文件夹`
                                : entry.path
                            }
                            className="cds-press w-full px-3 h-10 rounded-xl bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-left text-[13.5px] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] flex items-center justify-between gap-2 cursor-pointer"
                          >
                            <span className="flex items-center gap-2 min-w-0">
                              {isMiss && (
                                <AlertTriangle className="w-3.5 h-3.5 shrink-0 text-[var(--cds-status-warn)]" />
                              )}
                              <span className="truncate font-medium">
                                {entry.note.trim() ? `${entry.note} (${base})` : base}
                              </span>
                              {isMiss && (
                                <span className="shrink-0 px-1.5 py-0.5 rounded text-[10.5px] font-medium bg-[var(--cds-status-warn-bg)] text-[var(--cds-status-warn)]">
                                  路径失效
                                </span>
                              )}
                            </span>
                            {entry.total > 0 && (
                              <span className="font-mono text-[12px] tabular-nums text-[var(--cds-text-muted)] shrink-0">
                                {entry.reviewed}/{entry.total} · ✓{entry.kept}
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}

                <div className="pt-4 border-t border-[var(--cds-alpha-2)] flex flex-wrap justify-center gap-2 text-[12px] text-[var(--cds-text-muted)]">
                  <span className="px-2.5 py-1 rounded-md bg-[var(--cds-alpha-1)]">
                    P / 1 保留
                  </span>
                  <span className="px-2.5 py-1 rounded-md bg-[var(--cds-alpha-1)]">
                    X / 2 去除
                  </span>
                  <span className="px-2.5 py-1 rounded-md bg-[var(--cds-alpha-1)]">
                    Shift+1~5 星级
                  </span>
                  <span className="px-2.5 py-1 rounded-md bg-[var(--cds-alpha-1)]">
                    C 并排对比
                  </span>
                  <span className="px-2.5 py-1 rounded-md bg-[var(--cds-alpha-1)]">
                    Tab 客户选片
                  </span>
                </div>
              </div>
            </div>
          ) : filteredItems.length === 0 ? (
            <div className="flex-1 flex flex-col items-center justify-center gap-2.5 text-[15px] text-[var(--cds-text-muted)]">
              <span>当前筛选或搜索条件下没有匹配的素材</span>
              <button
                type="button"
                onClick={resetAllFilters}
                className="text-[13.5px] text-[var(--cds-text-accent)] hover:underline cursor-pointer"
              >
                重置全部筛选条件
              </button>
            </div>
          ) : viewMode === "grid" ? (
            <div className="relative flex-1 min-h-0 flex flex-col">
              <GridView
                items={filteredItems}
                displayEntries={displayGridEntries}
                totalCount={items.length}
                burstGroupCount={visibleBurstGroupCount}
                burstStackingOn={burstStackingOn}
                onToggleBurstStacking={() =>
                  setBurstStackingOn((v) => {
                    if (v) setOnlyShowBursts(false);
                    return !v;
                  })
                }
                onlyShowBursts={onlyShowBursts}
                onToggleOnlyShowBursts={() => setOnlyShowBursts((v) => !v)}
                sortKey={sortKey}
                sortDir={sortDir}
                groupBy={groupBy}
                onChangeSortKey={handleChangeSortKey}
                onToggleSortDir={handleToggleSortDir}
                onChangeGroupBy={handleChangeGroupBy}
                onToggleBurstExpand={(burstId) =>
                  setExpandedBursts((prev) => ({
                    ...prev,
                    [burstId]: !prev[burstId],
                  }))
                }
                onCompareBurst={handleCompareBurst}
                onAnalyzeBurstSharpness={handleAnalyzeBurstSharpness}
                analyzingSharpness={analyzingSharpness}
                hasSharpnessScores={Object.keys(sharpnessMap).length > 0}
                gridColsRef={gridColsRef}
                selectedId={activeItem?.id ?? null}
                selectedIds={selectedIds}
                cardMinWidth={cardMinWidth}
                setCardMinWidth={setCardMinWidth}
                onSelect={handleGridSelect}
                onSelectAll={() =>
                  setSelectedIds(filteredItems.map((i) => i.id))
                }
                onSelectIds={(ids) => {
                  if (ids.length > 0) {
                    setSelectedId(ids[0]);
                    setSelectedIds(ids);
                  }
                }}
                onInvertSelection={() => {
                  const current = new Set(selectedIds);
                  setSelectedIds(
                    filteredItems
                      .filter((i) => !current.has(i.id))
                      .map((i) => i.id)
                  );
                }}
                onOpenSingle={(id) => {
                  setSelectedId(id);
                  setSelectedIds([id]);
                  setViewMode("single");
                  resetZoom();
                }}
                onSetStatus={(id, status) =>
                  updateItemsStatus([id], status, false)
                }
                onContextMenu={handleOpenContextMenu}
                scrollResetKey={gridScrollResetKey}
                jumpTrigger={gridJumpTrigger}
              />

              {isBatchSelected && (
                <div className="liquid-glass-clear absolute bottom-4 left-1/2 -translate-x-1/2 z-20 w-max max-w-[calc(100%-24px)] overflow-x-auto whitespace-nowrap flex items-center gap-2 px-3.5 h-11 rounded-full">
                  <span className="text-[13px] font-medium text-[var(--cds-text-primary)] pr-2 border-r border-[var(--cds-alpha-2)] tabular-nums shrink-0">
                    已选 {selectedIds.length} 项
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      updateItemsStatus(actionTargetIds, "keep", false)
                    }
                    className="cds-press h-8 px-3.5 rounded-full text-[13px] font-medium bg-emerald-600 hover:bg-emerald-500 text-white flex items-center gap-1.5 cursor-pointer shrink-0"
                  >
                    <Check className="w-4 h-4" /> 保留 (P)
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      updateItemsStatus(actionTargetIds, "pending", false)
                    }
                    className="cds-press h-8 px-3 rounded-full text-[13px] bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] flex items-center gap-1.5 cursor-pointer shrink-0"
                  >
                    <RotateCcw className="w-3.5 h-3.5" /> 重置
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      updateItemsStatus(actionTargetIds, "reject", false)
                    }
                    className="cds-press h-8 px-3.5 rounded-full text-[13px] font-medium bg-rose-600 hover:bg-rose-500 text-white flex items-center gap-1.5 cursor-pointer shrink-0"
                  >
                    <X className="w-4 h-4" /> 去除 (X)
                  </button>
                  <button
                    type="button"
                    onClick={() => setViewMode("compare")}
                    className="cds-btn-squish h-8 px-3 rounded-full text-[13px] bg-[var(--cds-accent-subtle)] hover:bg-[var(--cds-fill-accent)] hover:text-white text-[var(--cds-text-accent)] font-medium cursor-pointer shrink-0 transition-colors"
                  >
                    对比 (C)
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setSelectedIds(activeItem ? [activeItem.id] : [])
                    }
                    className="cds-press h-8 px-2.5 rounded-full text-[13px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer shrink-0"
                  >
                    取消 (Esc)
                  </button>
                </div>
              )}
            </div>
          ) : viewMode === "compare" ? (
            <CompareView
              items={compareItems}
              resolvePreviewSrc={resolvePreviewSrc}
              focusAssistOn={focusAssistOn}
              onToggleFocusAssist={() => setFocusAssistOn((v) => !v)}
              showFocusPeaking={showFocusPeaking}
              onTogglePeaking={() => setShowFocusPeaking((v) => !v)}
              showAfBoxes={showAfBoxes}
              onToggleAfBoxes={() => setShowAfBoxes((v) => !v)}
              peakingColor={peakingColor}
              onChangeColor={setPeakingColor}
              peakingSensitivity={peakingSensitivity}
              onCycleSensitivity={cyclePeakingSensitivity}
              showExposureZebra={showExposureZebra}
              onToggleExposureZebra={() => setShowExposureZebra((v) => !v)}
              exposureBoost={exposureBoost}
              onCycleExposureBoost={cycleExposureBoost}
              sharpnessMap={sharpnessMap}
              aiBurstPick={aiBurstPick}
              aiBurstLoading={aiBurstLoading}
              onAiPickBurst={handleRunAiBurstPick}
              onSetStatus={(id, status) =>
                updateItemsStatus([id], status, false)
              }
              onCommitComparePick={handleCommitComparePick}
              hotkeysEnabled={
                !showSettings &&
                !showShortcuts &&
                !showExtractModal &&
                !showIngestModal &&
                !showAiModal &&
                !pendingTrashItems &&
                !relocateRequest &&
                !clientMode
              }
              onOpenSingle={(id) => {
                setSelectedId(id);
                setSelectedIds([id]);
                setViewMode("single");
                resetZoom();
              }}
            />
          ) : (
            /* Single Lightbox View */
            <>
              <main
                ref={viewportRef}
                onContextMenu={(e) => {
                  if (activeItem) handleOpenContextMenu(activeItem, e);
                }}
                className="flex-1 relative flex items-center justify-center bg-[var(--cds-surface-canvas)] overflow-hidden"
              >
                {activeItem && (
                  <>
                    {/* Responsive Single View Top Bar (never collides across narrow windows) */}
                    <div className="absolute top-3 inset-x-4 z-10 flex flex-wrap items-start justify-between gap-2 pointer-events-none">
                      {/* Metadata Pill */}
                      <div className="liquid-glass-clear pointer-events-auto flex items-center gap-2 px-3.5 h-9 rounded-full text-[13px] max-w-full overflow-hidden">
                        <span
                          className={`shrink-0 inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full text-[12px] font-medium ${
                            activeItem.status === "keep"
                              ? "bg-emerald-500/20 text-emerald-500 border border-emerald-500/35"
                              : activeItem.status === "reject"
                              ? "bg-rose-500/20 text-rose-500 border border-rose-500/35"
                              : "bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)]"
                          }`}
                        >
                          {activeItem.status === "keep" ? (
                            <Check className="w-3.5 h-3.5" />
                          ) : activeItem.status === "reject" ? (
                            <X className="w-3.5 h-3.5" />
                          ) : null}
                          {activeItem.status === "keep"
                            ? "保留"
                            : activeItem.status === "reject"
                            ? "去除"
                            : "未审"}
                        </span>
                        <span className="shrink-0 px-2 py-0.5 rounded-md bg-[var(--cds-alpha-1)] text-[var(--cds-text-secondary)] font-mono text-[12px]">
                          {getFormatLabel(activeItem)}
                        </span>
                        <span className="text-[var(--cds-text-primary)] font-medium truncate min-w-0 flex-1 max-w-[200px]">
                          {activeItem.base_name}
                        </span>
                        {getColorLabelMeta(activeItem.color_label) && (
                          <span
                            title={`色标: ${getColorLabelMeta(activeItem.color_label)!.name}`}
                            className={`shrink-0 w-3 h-3 rounded-full ${getColorLabelMeta(activeItem.color_label)!.bgClass} ring-1 ring-white/40`}
                          />
                        )}
                        {activeItem.rating > 0 && (
                          <span className="shrink-0 text-amber-500 font-medium tabular-nums">
                            ★{activeItem.rating}
                          </span>
                        )}
                        <span className="shrink-0 font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums">
                          {formatBytes(activeItem.file_size)}
                        </span>
                        <span className="shrink-0 font-mono text-[12px] text-[var(--cds-text-muted)] tabular-nums border-l border-[var(--cds-alpha-2)] pl-2">
                          {activeIndex + 1} / {filteredItems.length}
                        </span>
                      </div>

                      {/* Focus Assist + Loupe + CloseUp + Zebra + Exposure Boost + Rotate/Flip + Zoom Controls */}
                      <div className="pointer-events-auto flex flex-wrap items-center justify-end gap-1.5 ml-auto max-w-full">
                        {activeItem.media_type === "image" && (
                          <FocusToolbarControls
                            focusAssistOn={focusAssistOn}
                            onToggleFocusAssist={() => setFocusAssistOn((v) => !v)}
                            showFocusPeaking={showFocusPeaking}
                            onTogglePeaking={() => setShowFocusPeaking((v) => !v)}
                            showAfBoxes={showAfBoxes}
                            onToggleAfBoxes={() => setShowAfBoxes((v) => !v)}
                            peakingColor={peakingColor}
                            onChangeColor={setPeakingColor}
                            peakingSensitivity={peakingSensitivity}
                            onCycleSensitivity={cyclePeakingSensitivity}
                            showExposureZebra={showExposureZebra}
                            onToggleExposureZebra={() =>
                              setShowExposureZebra((v) => !v)
                            }
                            exposureBoost={exposureBoost}
                            onCycleExposureBoost={cycleExposureBoost}
                            showLoupe={showLoupe}
                            onToggleLoupe={() => {
                              setShowLoupe((v) => {
                                const next = !v;
                                if (next && scale > 1.02) resetZoom();
                                return next;
                              });
                            }}
                            showCloseupStrip={showCloseupStrip}
                            onToggleCloseupStrip={() =>
                              setShowCloseupStrip((v) => !v)
                            }
                            sourceBadge={
                              activeFocusMeta && activeFocusMeta.boxes.length > 0
                                ? activeFocusMeta.source || "AF"
                                : null
                            }
                          />
                        )}
                        <div className="liquid-glass-clear flex items-center gap-0.5 px-1.5 h-9 rounded-full shrink-0">
                          <button
                            type="button"
                            title="逆时针旋转 90° (Shift+R)"
                            onClick={() => updateItemsTransform([activeItem.id], "ccw90")}
                            className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                          >
                            <RotateCcw className="w-3.5 h-3.5" />
                          </button>
                          <button
                            type="button"
                            title="顺时针旋转 90° (R)"
                            onClick={() => updateItemsTransform([activeItem.id], "cw90")}
                            className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)] cursor-pointer"
                          >
                            <RotateCw className="w-3.5 h-3.5" />
                          </button>
                          <button
                            type="button"
                            title="左右水平翻转"
                            onClick={() => updateItemsTransform([activeItem.id], "flipH")}
                            className={`cds-press w-7 h-7 rounded-full flex items-center justify-center cursor-pointer transition-colors ${
                              activeItem.flip_h
                                ? "bg-[var(--cds-fill-accent)] text-white"
                                : "hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
                            }`}
                          >
                            <FlipHorizontal2 className="w-3.5 h-3.5" />
                          </button>
                          <button
                            type="button"
                            title="上下垂直翻转"
                            onClick={() => updateItemsTransform([activeItem.id], "flipV")}
                            className={`cds-press w-7 h-7 rounded-full flex items-center justify-center cursor-pointer transition-colors ${
                              activeItem.flip_v
                                ? "bg-[var(--cds-fill-accent)] text-white"
                                : "hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] hover:text-[var(--cds-text-primary)]"
                            }`}
                          >
                            <FlipVertical2 className="w-3.5 h-3.5" />
                          </button>
                          {hasCustomTransform(activeItem) && (
                            <button
                              type="button"
                              title="还原旋转与翻转"
                              onClick={() => updateItemsTransform([activeItem.id], "reset")}
                              className="cds-press w-7 h-7 rounded-full hover:bg-[var(--cds-alpha-2)] flex items-center justify-center text-[var(--cds-text-accent)] cursor-pointer"
                            >
                              <RefreshCw className="w-3.5 h-3.5" />
                            </button>
                          )}
                        </div>
                        {activeItem.media_type === "image" && (
                          <button
                            type="button"
                            onClick={() =>
                              isZoomed ? resetZoom() : applyAnchorZoom(2.2)
                            }
                            className="liquid-glass-clear cds-press flex items-center gap-1.5 px-3.5 h-9 rounded-full text-[13px] text-[var(--cds-text-primary)] cursor-pointer shrink-0"
                          >
                            {isZoomed ? (
                              <>
                                <ZoomOut className="w-4 h-4" />
                                <span className="font-mono tabular-nums">
                                  {Math.round(scale * 100)}% (Z)
                                </span>
                              </>
                            ) : (
                              <>
                                <ZoomIn className="w-4 h-4" />
                                <span>放大 (Z)</span>
                              </>
                            )}
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Media Content */}
                    {activeItem.media_type === "video" ? (
                      activePreviewSrc ? (
                        <div className="relative flex flex-col items-center justify-center max-h-[calc(100%-72px)] max-w-[92%]">
                          <video
                            ref={videoRef}
                            key={activeItem.id}
                            src={activePreviewSrc}
                            controls
                            autoPlay
                            onLoadedMetadata={(e) => {
                              if (e.currentTarget.videoWidth === 0) {
                                setVideoUnsupported(true);
                              }
                            }}
                            onError={() => setVideoUnsupported(true)}
                            style={{
                              transform: buildCssTransform(
                                activeItem.rotation,
                                activeItem.flip_h,
                                activeItem.flip_v
                              ),
                            }}
                            className="max-h-full max-w-full rounded-xl shadow-2xl outline-none"
                          />
                          {videoUnsupported && (
                            <div className="liquid-glass mt-3 px-4 py-2.5 rounded-xl flex items-center gap-3 text-xs">
                              <span className="text-[var(--cds-text-secondary)]">
                                该视频编码（如 Sony 10-bit 4:2:2 XAVC S）不被系统 WebView 解码支持
                              </span>
                              <button
                                type="button"
                                onClick={() => {
                                  if (activeItem.video_path) {
                                    invoke("open_with_default_app", {
                                      path: activeItem.video_path,
                                    }).catch(() => {});
                                  }
                                }}
                                className="cds-btn-squish h-7 px-3 rounded-lg bg-[var(--cds-fill-primary)] hover:bg-[var(--cds-fill-primary-hover)] text-[var(--cds-on-primary)] font-medium cursor-pointer shrink-0"
                              >
                                用系统默认播放器打开
                              </button>
                            </div>
                          )}
                        </div>
                      ) : (
                        <div className="text-[var(--cds-text-muted)] text-sm">
                          无法加载视频
                        </div>
                      )
                    ) : activePreviewSrc ? (
                      <div
                        className={`w-full h-full flex items-center justify-center overflow-hidden ${
                          isZoomed
                            ? isDragging
                              ? "cursor-grabbing"
                              : "cursor-grab"
                            : "cursor-zoom-in"
                        }`}
                        onWheel={(e) => {
                          e.preventDefault();
                          const factor = Math.exp(-e.deltaY * 0.0025);
                          applyAnchorZoom(scale * factor, e.clientX, e.clientY);
                        }}
                        onMouseDown={(e) => {
                          if (e.button !== 0 || !isZoomed) return;
                          dragRef.current = {
                            active: true,
                            moved: false,
                            startX: e.clientX,
                            startY: e.clientY,
                            origX: pan.x,
                            origY: pan.y,
                          };
                          setIsDragging(true);
                        }}
                        onMouseMove={(e) => {
                          if (!dragRef.current.active) return;
                          const dx = e.clientX - dragRef.current.startX;
                          const dy = e.clientY - dragRef.current.startY;
                          if (
                            !dragRef.current.moved &&
                            Math.hypot(dx, dy) < DRAG_DEADZONE
                          ) {
                            return;
                          }
                          dragRef.current.moved = true;
                          setPan(
                            clampPanForScale(
                              dragRef.current.origX + dx,
                              dragRef.current.origY + dy,
                              scale
                            )
                          );
                        }}
                        onMouseUp={(e) => {
                          const wasActive = dragRef.current.active;
                          const wasMoved = dragRef.current.moved;
                          dragRef.current.active = false;
                          setIsDragging(false);
                          if (e.button !== 0 || !wasActive || wasMoved || !isZoomed) {
                            return;
                          }
                          if ((e.target as HTMLElement).closest("button")) return;
                          const imgRect = imgRef.current?.getBoundingClientRect();
                          if (
                            imgRect &&
                            e.clientX >= imgRect.left &&
                            e.clientX <= imgRect.right &&
                            e.clientY >= imgRect.top &&
                            e.clientY <= imgRect.bottom
                          ) {
                            justResetZoomAtRef.current = performance.now();
                            resetZoom();
                          }
                        }}
                        onMouseLeave={() => {
                          dragRef.current.active = false;
                          setIsDragging(false);
                        }}
                        onDoubleClick={(e) => {
                          if (performance.now() - justResetZoomAtRef.current < 350) {
                            return;
                          }
                          if (isZoomed) resetZoom();
                          else applyAnchorZoom(2.4, e.clientX, e.clientY);
                        }}
                      >
                        {!imgLoaded && (
                          <div className="absolute inset-0 flex flex-col items-center justify-center gap-2 pointer-events-none">
                            <Loader2 className="w-6 h-6 text-[var(--cds-text-accent)] animate-spin" />
                            <span className="text-[12.5px] text-[var(--cds-text-muted)]">
                              正在加载高清预览…
                            </span>
                          </div>
                        )}
                        <FocusImageStage
                          key={activeItem.id}
                          src={activePreviewSrc}
                          alt={activeItem.base_name}
                          jpgPath={activeItem.jpg_path}
                          rawPath={activeItem.raw_path}
                          scale={scale}
                          pan={pan}
                          dragging={isDragging}
                          rotation={normalizeRotation(activeItem.rotation)}
                          flipH={Boolean(activeItem.flip_h)}
                          flipV={Boolean(activeItem.flip_v)}
                          showFocusPeaking={focusAssistOn && showFocusPeaking}
                          peakingColor={peakingColor}
                          peakingSensitivity={peakingSensitivity}
                          showAfBoxes={focusAssistOn && showAfBoxes}
                          showExposureZebra={showExposureZebra}
                          exposureBoost={exposureBoost}
                          showLoupe={showLoupe && !isZoomed}
                          imgRefExternal={imgRef}
                          wrapperClassName="relative w-full h-full flex items-center justify-center"
                          imgClassName="max-h-[calc(100%-72px)] max-w-[92%] object-contain rounded-sm"
                          onLoad={() => setImgLoaded(true)}
                          onError={() => setImgLoaded(true)}
                          onFocusMetaResolved={setActiveFocusMeta}
                        />
                      </div>
                    ) : (
                      <div className="flex flex-col items-center gap-2 text-[var(--cds-text-muted)] text-sm">
                        <Loader2 className="w-6 h-6 text-[var(--cds-text-accent)] animate-spin" />
                        <span>正在提取 RAW 内嵌预览图…</span>
                      </div>
                    )}

                    {/* Floating 1:1 Subject/AF Close-Up Strip */}
                    {showCloseupStrip &&
                      activeItem.media_type === "image" &&
                      closeupUrl && (
                        <div
                          className="liquid-glass absolute bottom-18 right-4 z-20 w-48 rounded-xl overflow-hidden pointer-events-none"
                          style={{ boxShadow: "var(--cds-shadow-popover)" }}
                        >
                          <div className="px-3 py-1.5 bg-black/80 flex items-center justify-between text-[12px] text-white/95">
                            <span className="font-medium">1:1 焦点特写</span>
                            <span className="text-[11px] text-emerald-400 font-mono">
                              1:1 PIXEL
                            </span>
                          </div>
                          <div className="relative aspect-square w-full bg-black">
                            <img
                              src={closeupUrl}
                              alt="焦点特写"
                              style={
                                EXPOSURE_BOOST_FILTER[exposureBoost]
                                  ? { filter: EXPOSURE_BOOST_FILTER[exposureBoost] }
                                  : undefined
                              }
                              className="w-full h-full object-cover"
                            />
                            <div className="absolute inset-0 flex items-center justify-center">
                              <div className="w-4 h-4 rounded-full border border-emerald-400/80" />
                            </div>
                          </div>
                        </div>
                      )}

                    {/* Bottom Floating Action Dock */}
                    <div className="liquid-glass-clear absolute bottom-4 left-1/2 -translate-x-1/2 z-10 w-max max-w-[calc(100%-24px)] overflow-x-auto whitespace-nowrap flex items-center gap-2 px-3 h-11 rounded-full">
                      <button
                        type="button"
                        aria-label="上一张"
                        onClick={() => goRelative(-1)}
                        disabled={activeIndex <= 0}
                        className="cds-press w-8 h-8 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-2)] disabled:opacity-30 cursor-pointer"
                      >
                        <ChevronLeft className="w-4.5 h-4.5" />
                      </button>

                      {isBatchSelected && (
                        <span className="text-[12.5px] font-medium text-[var(--cds-text-accent)] px-1.5 tabular-nums">
                          已选 {selectedIds.length} 项
                        </span>
                      )}

                      <button
                        type="button"
                        onClick={() =>
                          updateItemsStatus(
                            actionTargetIds,
                            "keep",
                            !isBatchSelected
                          )
                        }
                        className={`cds-press h-8 px-3.5 rounded-full text-[13px] font-medium flex items-center gap-1.5 cursor-pointer ${
                          !isBatchSelected && activeItem.status === "keep"
                            ? "bg-emerald-600 text-white"
                            : "bg-[var(--cds-alpha-1)] hover:bg-emerald-600/20 text-emerald-500"
                        }`}
                      >
                        <Check className="w-4 h-4" /> 保留 (P)
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          updateItemsStatus(actionTargetIds, "pending", false)
                        }
                        className="cds-press h-8 px-3 rounded-full text-[13px] bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-secondary)] flex items-center gap-1.5 cursor-pointer"
                      >
                        <RotateCcw className="w-3.5 h-3.5" /> 重置
                      </button>

                      <button
                        type="button"
                        onClick={() =>
                          updateItemsStatus(
                            actionTargetIds,
                            "reject",
                            !isBatchSelected
                          )
                        }
                        className={`cds-press h-8 px-3.5 rounded-full text-[13px] font-medium flex items-center gap-1.5 cursor-pointer ${
                          !isBatchSelected && activeItem.status === "reject"
                            ? "bg-rose-600 text-white"
                            : "bg-[var(--cds-alpha-1)] hover:bg-rose-600/20 text-rose-500"
                        }`}
                      >
                        <X className="w-4 h-4" /> 去除 (X)
                      </button>

                      <button
                        type="button"
                        aria-label="下一张"
                        onClick={() => goRelative(1)}
                        disabled={activeIndex >= filteredItems.length - 1}
                        className="cds-press w-8 h-8 rounded-full flex items-center justify-center hover:bg-[var(--cds-alpha-2)] disabled:opacity-30 cursor-pointer"
                      >
                        <ChevronRight className="w-4.5 h-4.5" />
                      </button>

                      <button
                        type="button"
                        onClick={() => setAutoAdvance((a) => !a)}
                        title="打标后自动跳下一张"
                        className={`cds-btn-squish h-8 px-3 rounded-full text-[12.5px] border-l border-[var(--cds-border)] ml-0.5 cursor-pointer ${
                          autoAdvance
                            ? "text-[var(--cds-text-accent)] font-medium"
                            : "text-[var(--cds-text-muted)]"
                        }`}
                      >
                        {autoAdvance ? "自动下一张: 开" : "自动下一张: 关"}
                      </button>
                    </div>
                  </>
                )}
              </main>

              {/* Bottom Virtualized Filmstrip */}
              <Filmstrip
                items={filteredItems}
                activeId={activeItem?.id ?? null}
                activeIndex={activeIndex}
                selectedIds={selectedIds}
                onSelectItem={(id, e) => {
                  handleGridSelect(id, e);
                  if (!e.ctrlKey && !e.metaKey && !e.shiftKey) {
                    resetZoom();
                  }
                }}
                onContextMenu={handleOpenContextMenu}
              />
            </>
          )}
        </div>

        {/* Right Inspector Panel */}
        {showInspector && (
          <>
            <VerticalPaneResizer
              ariaLabel="调整右侧属性面板宽度"
              title="左右拖动调整右侧属性检查器宽度（双击还原默认）"
              onDragStart={() => {
                dragStartInspectorWRef.current = effectiveInspectorWidth;
              }}
              onDragDelta={(dx) => {
                const maxAllowed = Math.min(
                  MAX_INSPECTOR_W,
                  Math.max(
                    MIN_INSPECTOR_W,
                    windowWidth - MIN_CENTER_W - (showSidebar ? effectiveSidebarWidth : 0)
                  )
                );
                setInspectorWidth(
                  Math.max(
                    MIN_INSPECTOR_W,
                    Math.min(maxAllowed, Math.round(dragStartInspectorWRef.current - dx))
                  )
                );
              }}
              onReset={() => setInspectorWidth(DEFAULT_INSPECTOR_W)}
            />
            <InspectorPanel
              width={effectiveInspectorWidth}
              item={activeItem}
            selectedItems={selectedItemsList}
            tagInputRef={tagInputRef}
            suggestedTags={allTags.map((t) => t.name)}
            xmpSyncEnabled={xmpSyncEnabled}
            onToggleXmpSync={setXmpSyncEnabled}
            onSetStatus={(ids, status) => updateItemsStatus(ids, status, false)}
            onSetRating={updateItemsRating}
            onSetColorLabel={updateItemsColorLabel}
            onTransformItems={updateItemsTransform}
            onTrashItems={(list) => {
              if (list.length > 0) setPendingTrashItems(list);
            }}
            onAddTag={handleAddTag}
            onRemoveTag={handleRemoveTag}
            onChangeDescription={handleChangeDescription}
            onRevealFile={handleRevealFile}
            onCopyFiles={handleCopyFiles}
            onClearSelection={() =>
              setSelectedIds(activeItem ? [activeItem.id] : [])
            }
            aiResult={activeItem ? aiResultsMap[activeItem.id] ?? null : null}
            aiRunning={aiRunning}
            onTriggerAiReview={(list) => {
              const cfg = libraryRef.current.ai_config ?? DEFAULT_AI_CONFIG;
              if (!isAiConfigReady(cfg)) {
                setAiModalInitialTab("config");
                setShowAiModal(true);
                showToast("请先配置 AI 模型接口或本地 Ollama");
                return;
              }
              handleRunAiBatch(list, cfg.apply_mode);
            }}
            onApplyAiResult={(res) => handleApplyAiResults([res])}
            onOpenAiModal={() => {
              setAiModalInitialTab("review");
              setShowAiModal(true);
            }}
          />
          </>
        )}
      </div>

      {toastMsg && (
        <div className="liquid-glass fixed bottom-6 left-1/2 -translate-x-1/2 z-50 px-5 h-10 rounded-full flex items-center text-[13.5px] font-medium text-[var(--cds-text-primary)] pointer-events-none">
          {toastMsg}
        </div>
      )}

      {contextMenu && (
        <ContextMenu
          menu={contextMenu}
          onClose={() => setContextMenu(null)}
          onSetStatus={(ids, status) => updateItemsStatus(ids, status, false)}
          onSetRating={updateItemsRating}
          onSetColorLabel={updateItemsColorLabel}
          onTransformItems={updateItemsTransform}
          onTrashItems={(list) => {
            if (list.length > 0) setPendingTrashItems(list);
          }}
          onOpenSingle={(id) => {
            setSelectedId(id);
            setSelectedIds([id]);
            setViewMode("single");
            resetZoom();
          }}
          onCompare={() => setViewMode("compare")}
          onCopyFiles={handleCopyFiles}
          onCopyPath={handleCopyPath}
          onRevealFile={handleRevealFile}
        />
      )}

      {showShortcuts && (
        <ShortcutsModal onClose={() => setShowShortcuts(false)} />
      )}

      {showSettings && (
        <SettingsModal
          theme={theme}
          setTheme={setTheme}
          autoAdvance={autoAdvance}
          setAutoAdvance={setAutoAdvance}
          xmpSyncEnabled={xmpSyncEnabled}
          setXmpSyncEnabled={setXmpSyncEnabled}
          recursive={recursive}
          onToggleRecursive={(next) => {
            setRecursive(next);
            if (activePaths.length > 0) {
              loadDirectories(activePaths, next, activeProjectId);
            }
          }}
          cacheStats={cacheStats}
          onClearCache={handleClearCache}
          onStartTutorial={handleStartTutorial}
          onLoadSamples={() => handleLoadSamples(true)}
          onOpenAiConfig={() => {
            setAiModalInitialTab("config");
            setShowAiModal(true);
          }}
          onClose={() => setShowSettings(false)}
        />
      )}

      {showExtractModal && (
        <ExtractModal
          keepCount={allKeepCount}
          filteredKeepCount={filteredKeepItems.length}
          filteredCount={filteredItems.length}
          extractScope={extractScope}
          setExtractScope={setExtractScope}
          extractDir={extractDir}
          setExtractDir={setExtractDir}
          extractMode={extractMode}
          setExtractMode={setExtractMode}
          rawOption={rawOption}
          setRawOption={setRawOption}
          folderLayout={folderLayout}
          setFolderLayout={setFolderLayout}
          extracting={extracting}
          progress={extractProgress}
          extractResult={extractResult}
          onChooseDir={handleChooseExtractDir}
          onExtract={handleRunExtract}
          onCancelExtract={handleCancelExtract}
          onOpenExtractDir={() => {
            if (extractDir) {
              invoke("open_with_default_app", { path: extractDir }).catch((e) =>
                showToast(String(e))
              );
            }
          }}
          onClose={() => setShowExtractModal(false)}
        />
      )}

      {showIngestModal && (
        <IngestModal
          prefs={library.ingest_prefs ?? DEFAULT_INGEST_PREFS}
          onUpdatePrefs={(nextPrefs) =>
            persistLibrary(
              { ...libraryRef.current, ingest_prefs: nextPrefs },
              false
            )
          }
          onOpenFolderAfterIngest={(dir) => {
            setRecursive(true);
            loadDirectories([dir], true, null);
          }}
          onShowToast={showToast}
          onClose={() => setShowIngestModal(false)}
        />
      )}

      {showAiModal && (
        <AiAssistantModal
          config={library.ai_config ?? DEFAULT_AI_CONFIG}
          onUpdateConfig={(nextAiCfg: AiConfig) =>
            persistLibrary(
              { ...libraryRef.current, ai_config: nextAiCfg },
              false
            )
          }
          selectedItems={(selectedItemsList.length > 0
            ? selectedItemsList
            : activeItem
            ? [activeItem]
            : []
          ).filter((i) => i.media_type === "image" || i.media_type === "video")}
          filteredItems={filteredItems.filter(
            (i) => i.media_type === "image" || i.media_type === "video"
          )}
          compareBurstImages={compareItems.filter(
            (i) => i.media_type === "image"
          )}
          running={aiRunning}
          progress={aiProgress}
          aiResultsMap={aiResultsMap}
          burstPickResult={aiBurstPick}
          burstRunning={aiBurstLoading}
          onRunBatch={handleRunAiBatch}
          onCancelBatch={() => invoke("cancel_ai_review").catch(() => {})}
          onApplyResults={handleApplyAiResults}
          onRunBurstPick={handleRunAiBurstPick}
          onFocusItem={(id) => {
            setSelectedId(id);
            setSelectedIds([id]);
          }}
          initialTab={aiModalInitialTab}
          onClose={() => setShowAiModal(false)}
        />
      )}

      {relocateRequest && (
        <RelocateFolderModal
          request={relocateRequest}
          history={library.history}
          onClose={() => setRelocateRequest(null)}
          onRelocatedPath={(oldPath: string, res: RelocateFolderResult) => {
            libraryRef.current = res.updated_library;
            setLibrary(res.updated_library);
            refreshMissingPaths(res.updated_library, true);
            refreshProjectSubdirs(res.updated_library, true);
            showToast(
              res.migrated_db_rows > 0
                ? `已重定向文件夹，完整迁移 ${res.migrated_db_rows} 条审片记录`
                : "已重定向至新文件夹路径"
            );

            const oldN = normPath(oldPath);
            const nextMissing = relocateRequest.missingPaths.filter(
              (p) => normPath(p) !== oldN
            );
            const nextValid = Array.from(
              new Set([...relocateRequest.validPaths, res.new_path])
            );
            if (nextMissing.length === 0) {
              const targetProjectId =
                relocateRequest.mode === "project"
                  ? relocateRequest.projectId
                  : null;
              const targetFocus = relocateRequest.focusFile;
              setRelocateRequest(null);
              loadDirectories(
                nextValid,
                recursive,
                targetProjectId,
                targetFocus
              );
            } else {
              setRelocateRequest({
                ...relocateRequest,
                missingPaths: nextMissing,
                validPaths: nextValid,
              });
            }
          }}
          onRemoveMissing={(oldPath: string, projectId: string | null) => {
            if (projectId) {
              handleRemoveFolderFromProject(projectId, oldPath);
            } else {
              handleRemoveHistoryEntry(oldPath);
              showToast("已从历史记录中移出该失效文件夹");
            }
            const oldN = normPath(oldPath);
            const nextMissing = relocateRequest.missingPaths.filter(
              (p) => normPath(p) !== oldN
            );
            if (nextMissing.length === 0) {
              const nextValid = relocateRequest.validPaths;
              const targetProjectId = relocateRequest.projectId;
              const targetFocus = relocateRequest.focusFile;
              setRelocateRequest(null);
              if (targetProjectId && nextValid.length > 0) {
                loadDirectories(nextValid, recursive, targetProjectId, targetFocus);
              }
            } else {
              setRelocateRequest({
                ...relocateRequest,
                missingPaths: nextMissing,
              });
            }
          }}
          onOpenRemainingValid={(validPaths, projectId) => {
            const targetFocus = relocateRequest.focusFile;
            setRelocateRequest(null);
            loadDirectories(validPaths, recursive, projectId, targetFocus);
          }}
        />
      )}

      {pendingTrashItems && pendingTrashItems.length > 0 && (
        <TrashConfirmModal
          items={pendingTrashItems}
          trashing={trashing}
          onConfirm={handleConfirmTrash}
          onClose={() => {
            if (!trashing) setPendingTrashItems(null);
          }}
        />
      )}

      {showTutorial && (
        <TutorialOverlay
          step={tutorialStep}
          setStep={handleTutorialStepChange}
          sampleLoading={sampleLoading}
          hasItems={items.length > 0}
          liveStatus={tutorialLiveStatus}
          onLoadSamplesAndNext={() => handleLoadSamples(true, 1)}
          onFinishKeep={handleFinishTutorialKeep}
          onFinishClear={handleFinishTutorialClear}
          onSkip={handleSkipTutorial}
        />
      )}

      {clientMode && (
        <ClientPresentationView
          items={filteredItems}
          activeIndex={Math.max(0, activeIndex)}
          activeItem={activeItem}
          previewSrc={activeItem ? resolvePreviewSrc(activeItem) : null}
          onPrev={() => goRelative(-1)}
          onNext={() => goRelative(1)}
          onTogglePick={(id, nextStatus) =>
            updateItemsStatus([id], nextStatus, false)
          }
          onExit={() => setClientMode(false)}
        />
      )}
    </div>
  );
}
