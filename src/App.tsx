import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type MouseEvent,
} from "react";
import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LibrarySaves, ReviewSaves } from "./utils/reviewSaves";
import { RawPreviews, isValidAiItemResult, resolveBatch, type AiTask } from "./utils/reviewSession";
import {
  ExtractTaskController,
  LibraryInitGate,
  applyBatchCullUpdates,
  canStartWorkspaceAction,
  hasExtractableOutput,
  isWorkspaceActionValid,
  planExtraction,
  samePathScope,
  shouldCommitRecursive,
  shouldReleaseLoadBusy,
  type LibraryInitStatus,
  type ExtractScope,
} from "./utils/appLogic";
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
  ListFilter,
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
import { ExtractModal } from "./components/ExtractModal";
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
import { MatchDialog } from "./components/MatchDialog";
import { ProofDialog } from "./components/ProofDialog";
import { SmartFilterDialog } from "./components/SmartFilterDialog";
import { DuelView } from "./components/DuelView";
import { duelCurrent, duelSession, type DuelSession } from "./utils/duel";
import { baseResults, compileFilter, describeFilter, resolveViewSelection, type SmartFilter } from "./utils/smartFilters";
import { captureDay } from "./utils/captureTime";
import { presentation, type Presentation as ClientSession } from "./utils/presentation";
import { comparisonFrame, mediaTarget, type MatchContext, type MatchSession } from "./utils/matches";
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
  gridSelectionIds,
  scoreBursts,
  visibleBursts,
} from "./utils/burst";
import { EXPOSURE_BOOST_FILTER, getColorLabelMeta, colorShortcut } from "./utils/labels";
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
  groupGridEntries,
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

function requestRawPreview(rawPath: string) {
  return invoke<string>("get_raw_preview", { rawPath });
}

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
      source_key: i.source_key ?? "",
      pair_key: i.pair_key ?? null,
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

type LoadDirectoriesResult =
  | { status: "ok"; total: number; selectedId: string | null }
  | { status: "empty"; total: 0; selectedId: null }
  | { status: "missing"; missingPaths: string[]; total: 0; selectedId: null }
  | { status: "cancelled" }
  | { status: "error"; error: string };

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
  const recursiveRef = useRef<boolean>(recursive);
  recursiveRef.current = recursive;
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
  const loadingRef = useRef<boolean>(false);
  const setLoadingSync = useCallback((val: boolean) => {
    loadingRef.current = val;
    setLoading(val);
  }, []);
  const activeLoadSessionRef = useRef<number | null>(null);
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
  const errorMsgRef = useRef<string>("");
  const setErrorMsgSync = useCallback((msg: string) => {
    errorMsgRef.current = msg;
    setErrorMsg(msg);
  }, []);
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
  const [showSmart, setShowSmart] = useState(false);
  const [smart, setSmart] = useState<SmartFilter | null>(null);
  const [ftsResult, setFtsIds] = useState<{ query: string; paths: string[]; ids: Set<string> } | null>(null);
  const ftsIds = ftsResult && ftsResult.query === searchQuery.trim() && ftsResult.paths === activePaths
    ? ftsResult.ids : null;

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
  const selectedIdsRef = useRef<string[]>(selectedIds);
  selectedIdsRef.current = selectedIds;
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
  const [rawPreviews] = useState(() => new RawPreviews());
  const rawEntries = useSyncExternalStore(rawPreviews.subscribe, rawPreviews.snapshot);
  const [mediaRevision, setMediaRevision] = useState(() => Date.now());
  const prewarmSessionRef = useRef<number | null>(null);
  const [imgLoaded, setImgLoaded] = useState<boolean>(true);
  const [videoUnsupported, setVideoUnsupported] = useState<boolean>(false);

  // Affine Pan/Zoom state
  const [scale, setScale] = useState<number>(1);
  const scaleRef = useRef<number>(scale);
  scaleRef.current = scale;
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const panRef = useRef<{ x: number; y: number }>(pan);
  panRef.current = pan;
  const [isDragging, setIsDragging] = useState<boolean>(false);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [singleStageEl, setSingleStageEl] = useState<HTMLDivElement | null>(null);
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
  const aiTaskRef = useRef<AiTask | null>(null);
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
  const [client, setClient] = useState<ClientSession | null>(null);
  const clientMode = client !== null;
  const [pendingTrashItems, setPendingTrashItems] = useState<MediaItem[] | null>(
    null
  );
  const [trashing, setTrashing] = useState<boolean>(false);
  const [burstStackingOn, setBurstStackingOn] = useState<boolean>(false);
  const burstStackingOnRef = useRef<boolean>(burstStackingOn);
  burstStackingOnRef.current = burstStackingOn;
  const [onlyShowBursts, setOnlyShowBursts] = useState<boolean>(false);
  const [expandedBursts, setExpandedBursts] = useState<Record<string, boolean>>(
    {}
  );
  const [sharpnessMap, setSharpnessMap] = useState<
    Record<string, SharpnessScore>
  >({});
  const [sharpnessProgress, setSharpnessProgress] = useState("");
  const sharpnessTask = useRef<symbol | null>(null);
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
  const [extractSelection, setExtractSelection] = useState<{ ids: string[]; session: number } | null>(null);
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
  const [libraryInit] = useState(() => new LibraryInitGate());
  const [libraryInitStatus, setLibraryInitStatus] = useState<LibraryInitStatus>("loading");
  const [libraryInitError, setLibraryInitError] = useState<string | null>(null);
  const [extractCtrl] = useState(() => new ExtractTaskController());
  const [extractResultTargetDir, setExtractResultTargetDir] = useState<string | null>(null);
  const workspaceEpochRef = useRef<number>(0);
  const pendingTrashEpochRef = useRef<number>(0);
  const searchSigMapRef = useRef<Map<string, string>>(new Map());
  const ftsDirtyRef = useRef<boolean>(false);
  const searchEpochRef = useRef<number>(0);
  const [ftsCommitSeq, setFtsCommitSeq] = useState<number>(0);
  const [undoStack, setUndoStack] = useState<HistoryEntry[][]>([]);
  const [redoStack, setRedoStack] = useState<HistoryEntry[][]>([]);
  const undoStackRef = useRef<HistoryEntry[][]>(undoStack);
  undoStackRef.current = undoStack;
  const redoStackRef = useRef<HistoryEntry[][]>(redoStack);
  redoStackRef.current = redoStack;
  const [showShortcuts, setShowShortcuts] = useState<boolean>(false);
  const [matches, setMatches] = useState<MatchSession | null>(null);
  const [proof, setProof] = useState<MatchContext | null>(null);
  const [duel, setDuel] = useState<DuelSession | null>(null);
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
  const [librarySaves] = useState(() => new LibrarySaves<LibraryStore>());
  const [reviewSaves] = useState(() => new ReviewSaves<ReturnType<typeof buildChangePayloads>[number]>());
  const [saveError, setSaveError] = useState<string | null>(null);
  const retryCount = useRef(0);
  const toastTimerRef = useRef<number | null>(null);
  const latestItemsRef = useRef<MediaItem[]>(items);
  latestItemsRef.current = items;
  const saveTargetRef = useRef<{ rootDir: string; syncXmp: boolean }>({
    rootDir,
    syncXmp: xmpSyncEnabled,
  });
  saveTargetRef.current = { rootDir, syncXmp: xmpSyncEnabled };

  const setItemsSync = useCallback(
    (nextOrUpdater: MediaItem[] | ((prev: MediaItem[]) => MediaItem[])) => {
      const next =
        typeof nextOrUpdater === "function"
          ? nextOrUpdater(itemsRef.current)
          : nextOrUpdater;
      itemsRef.current = next;
      latestItemsRef.current = next;
      setItems(next);
      return next;
    },
    []
  );

  const setUndoStackSync = useCallback(
    (
      nextOrUpdater:
        | HistoryEntry[][]
        | ((prev: HistoryEntry[][]) => HistoryEntry[][])
    ) => {
      const next =
        typeof nextOrUpdater === "function"
          ? nextOrUpdater(undoStackRef.current)
          : nextOrUpdater;
      undoStackRef.current = next;
      setUndoStack(next);
      return next;
    },
    []
  );

  const setRedoStackSync = useCallback(
    (
      nextOrUpdater:
        | HistoryEntry[][]
        | ((prev: HistoryEntry[][]) => HistoryEntry[][])
    ) => {
      const next =
        typeof nextOrUpdater === "function"
          ? nextOrUpdater(redoStackRef.current)
          : nextOrUpdater;
      redoStackRef.current = next;
      setRedoStack(next);
      return next;
    },
    []
  );

  const setSelectedSync = useCallback(
    (nextId: string | null, nextIds: string[]) => {
      selectedIdRef.current = nextId;
      selectedIdsRef.current = nextIds;
      setSelectedId(nextId);
      setSelectedIds(nextIds);
    },
    []
  );

  const flushPendingSaves = useCallback(async function flush(dbOnly = false): Promise<void> {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const hadPendingReview = reviewSaves.size > 0;
    try {
      const outcomes = await Promise.allSettled([
        reviewSaves.flush((changes, syncXmp) =>
          invoke<void>("save_item_changes", { dirPath: null, changes, syncXmp }), dbOnly),
        librarySaves.flush(store => {
          if (!libraryInit.canPersist()) {
            return Promise.reject(new Error("项目库尚未成功加载，已阻止覆盖原文件"));
          }
          return invoke<void>("save_library", { store });
        }),
      ]);
      const errors = outcomes.flatMap(result =>
        result.status === "rejected" ? [String(result.reason)] : []);
      if (errors.length) throw new Error(errors.join("；"));
      retryCount.current = 0;
      setSaveError(null);
      // A query may have begun during any save. Retry once writes settle,
      // including a library-only retry after the photo changes already succeeded.
      if (!reviewSaves.size && (hadPendingReview || ftsDirtyRef.current)) {
        ftsDirtyRef.current = false;
        searchEpochRef.current += 1;
        setFtsCommitSeq((s) => s + 1);
      }
    } catch (err) {
      setSaveError(String(err));
      if (saveTimerRef.current === null && retryCount.current < 3) {
        const delay = 1000 * 2 ** retryCount.current++;
        saveTimerRef.current = window.setTimeout(() => {
          void flush().catch(() => {});
        }, delay);
      }
      throw err;
    }
  }, [reviewSaves, librarySaves, libraryInit]);

  useEffect(() => {
    const onUnload = () => { void flushPendingSaves().catch(() => {}); };
    window.addEventListener("pagehide", onUnload);
    const stop = isTauri() && getCurrentWindow().onCloseRequested(async (event) => {
      try {
        await flushPendingSaves();
      } catch {
        event.preventDefault();
      }
    });
    return () => {
      window.removeEventListener("pagehide", onUnload);
      if (stop) void stop.then((unlisten) => unlisten());
    };
  }, [flushPendingSaves]);

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToastMsg(null), 2600);
  }, []);

  const persistLibrary = useCallback(
    (nextStore: LibraryStore, immediate = true) => {
      if (!libraryInit.canPersist()) {
        return;
      }
      libraryRef.current = nextStore;
      setLibrary(nextStore);
      librarySaves.enqueue(nextStore);
      retryCount.current = 0;
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      const save = () => { void flushPendingSaves().catch(() => {}); };
      if (immediate) save();
      else saveTimerRef.current = window.setTimeout(save, 280);
    },
    [librarySaves, flushPendingSaves, libraryInit]
  );

  const loadLibraryInit = useCallback(() => {
    const seq = libraryInit.beginLoad();
    setLibraryInitStatus("loading");
    setLibraryInitError(null);
    invoke<LibraryStore>("load_library")
      .then((store) => {
        if (!libraryInit.resolveLoad(seq)) return;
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
            }
          } catch {}
        }
        libraryRef.current = next;
        setLibrary(next);
        setLibraryInitStatus("ready");
        setLibraryInitError(null);
        if (next !== store) {
          persistLibrary(next);
        }

        let doneLocal = false;
        try {
          doneLocal = localStorage.getItem(TUTORIAL_DONE_KEY) === "1";
        } catch {}
        if (!next.tutorial_completed && !doneLocal) {
          setTutorialStep(0);
          setShowTutorial(true);
        }
      })
      .catch((err) => {
        if (!libraryInit.rejectLoad(seq, err)) return;
        setLibraryInitStatus("error");
        setLibraryInitError(String(err || "加载项目库失败"));
        // Do NOT open tutorial or persist empty state when library failed to load.
        setShowTutorial(false);
      });
  }, [libraryInit, persistLibrary]);

  useEffect(() => {
    loadLibraryInit();
  }, [loadLibraryInit]);

  const syncHistoryProgress = useCallback(
    (
      folderPaths: string[],
      mediaItems: MediaItem[],
      updateTimestamp: boolean,
      immediateSave: boolean
    ) => {
      if (folderPaths.length === 0 || !libraryInit.canPersist()) return;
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
    [persistLibrary, libraryInit]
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
          if (event.payload.session_id !== prewarmSessionRef.current) return;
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
        setItemsSync((prev) =>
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
          if (event.payload.session_id !== prewarmSessionRef.current) return;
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
    if (!selectedId || activePaths.length === 0 || loading || activeLoadSessionRef.current !== null) {
      if (lastPosTimerRef.current) {
        window.clearTimeout(lastPosTimerRef.current);
        lastPosTimerRef.current = null;
      }
      return;
    }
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
    const snapSession = loadSessionRef.current;
    const snapItemId = selectedId;
    lastPosTimerRef.current = window.setTimeout(() => {
      lastPosTimerRef.current = null;
      if (
        snapSession !== loadSessionRef.current ||
        activeLoadSessionRef.current !== null ||
        loadingRef.current
      ) {
        return;
      }
      commitLastPosition(snapItemId, snapName, snapPaths, snapProjId, false);
    }, 350);
    return () => {
      if (lastPosTimerRef.current) {
        window.clearTimeout(lastPosTimerRef.current);
        lastPosTimerRef.current = null;
      }
    };
  }, [selectedId, activePaths, activeProjectId, loading, commitLastPosition]);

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
    scaleRef.current = 1;
    panRef.current = { x: 0, y: 0 };
    setScale(1);
    setPan({ x: 0, y: 0 });
  }, []);

  // SQLite FTS5 Search query
  useEffect(() => {
    const q = searchQuery.trim();
    if (!q || activePaths.length === 0 || ftsDirtyRef.current || reviewSaves.size > 0 || saveError) {
      setFtsIds(null);
      return;
    }
    const epoch = ++searchEpochRef.current;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      invoke<string[]>("search_fts", { dirPaths: activePaths, query: q })
        .then((ids) => {
          if (
            !cancelled &&
            epoch === searchEpochRef.current &&
            !ftsDirtyRef.current &&
            reviewSaves.size === 0
          ) {
            setFtsIds({ query: q, paths: activePaths, ids: new Set(ids) });
          }
        })
        .catch(() => {
          if (!cancelled && epoch === searchEpochRef.current) {
            setFtsIds(null);
          }
        });
    }, 100);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [searchQuery, activePaths, ftsCommitSeq, saveError, reviewSaves]);

  // Listen to extract-progress and ai-review-progress events
  useEffect(() => {
    let cancelled = false;
    let unlistenExtract: (() => void) | undefined;
    let unlistenAi: (() => void) | undefined;
    listen<ExtractProgress>("extract-progress", (ev) => {
      if (!cancelled) setExtractProgress(ev.payload);
    }).then((fn) => {
      if (cancelled) fn();
      else unlistenExtract = fn;
    });
    listen<AiProgress>("ai-review-progress", (ev) => {
      const task = aiTaskRef.current;
      if (!cancelled && task && !task.cancelled && task.session === loadSessionRef.current) {
        setAiProgress(ev.payload);
      }
    }).then((fn) => {
      if (cancelled) fn();
      else unlistenAi = fn;
    });
    return () => {
      cancelled = true;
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
      const day = captureDay(item.date_taken);
      if (day) set.add(day);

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
    setSmart(null);
    setOnlyShowBursts(false);
  }, []);

  const handleSelectSubdirFilter = useCallback(
    (next: SubdirFilter | null) => {
      const targetScopeKey = buildViewScopeKey(
        activeProjectIdRef.current,
        activePathsRef.current,
        next
      );
      const targetPrefs = loadFolderViewPrefs(targetScopeKey);
      setSortKey(targetPrefs.sortKey);
      setSortDir(targetPrefs.sortDir);
      setGroupBy(targetPrefs.groupBy);
      sortKeyRef.current = targetPrefs.sortKey;
      sortDirRef.current = targetPrefs.sortDir;
      groupByRef.current = targetPrefs.groupBy;

      setSubdirFilter(next);
      subdirFilterRef.current = next;
      const curList = itemsRef.current;
      const subset = sortMediaItems(
        next ? curList.filter((i) => matchesSubdirFilter(i.dir_path, next)) : curList,
        targetPrefs.sortKey,
        targetPrefs.sortDir
      );
      if (subset.length > 0 && (!selectedIdRef.current || !subset.some((i) => i.id === selectedIdRef.current))) {
        setSelectedSync(subset[0].id, [subset[0].id]);
        resetZoom();
      }
      setGridScrollResetKey((k) => k + 1);
    },
    [resetZoom, setSelectedSync]
  );

  const baseFiltered = useMemo(() => baseResults(scopedItems, {
    typeFilter, statusFilter, tagFilter, ratingFilter, colorFilter, cameraFilter, lensFilter, dateFilter,
  }, searchQuery, ftsIds, ftsDirtyRef.current, reviewSaves.size, Boolean(saveError)), [
    scopedItems, typeFilter, statusFilter, tagFilter, ratingFilter, colorFilter, cameraFilter,
    lensFilter, dateFilter, searchQuery, ftsIds, reviewSaves, saveError, ftsCommitSeq,
  ]);
  const smartTest = useMemo(() => smart ? compileFilter(smart) : null, [smart]);
  const filteredItems = useMemo(() => sortMediaItems(
    smartTest ? baseFiltered.filter(smartTest) : baseFiltered, sortKey, sortDir
  ), [baseFiltered, smartTest, sortKey, sortDir]);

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

  const visibleBurstGroups = useMemo(
    () => visibleBursts(burstInfo.groups, filteredItems),
    [burstInfo.groups, filteredItems]
  );
  const visibleBurstGroupCount = visibleBurstGroups.length;
  const scoredAllBursts = visibleBurstGroups.length > 0 &&
    visibleBurstGroups.every(group => group.every(i => sharpnessMap[i.id] !== undefined));

  const groupedGridSections = useMemo(
    () => groupGridEntries(displayGridEntries, groupBy, sortDir),
    [displayGridEntries, groupBy, sortDir]
  );

  const visualGridEntries = useMemo(
    () =>
      groupBy === "none"
        ? displayGridEntries
        : groupedGridSections.flatMap((sec) => sec.entries),
    [groupBy, displayGridEntries, groupedGridSections]
  );

  const visibleGridIdSet = useMemo(() => {
    const set = new Set<string>();
    for (const entry of displayGridEntries) {
      set.add(entry.item.id);
      if (entry.burstCollapsed) {
        for (const m of entry.burstMembers) set.add(m.id);
      }
    }
    return set;
  }, [displayGridEntries]);

  const activeIndex = useMemo(() => {
    if (!filteredItems.length || (viewMode === "grid" && !selectedId && !selectedIds.length)) return -1;
    if (viewMode === "grid" && burstStackingOn && onlyShowBursts) {
      if (visualGridEntries.length === 0) return -1;
      if (selectedId && visibleGridIdSet.has(selectedId)) {
        const idx = filteredItems.findIndex((i) => i.id === selectedId);
        if (idx >= 0) return idx;
      }
      const fallbackId = visualGridEntries[0].item.id;
      const fallbackIdx = filteredItems.findIndex((i) => i.id === fallbackId);
      return fallbackIdx >= 0 ? fallbackIdx : 0;
    }
    const idx = filteredItems.findIndex((i) => i.id === selectedId);
    return idx >= 0 ? idx : 0;
  }, [
    filteredItems,
    selectedId,
    selectedIds.length,
    viewMode,
    burstStackingOn,
    onlyShowBursts,
    visualGridEntries,
    visibleGridIdSet,
  ]);

  const activeItem = activeIndex >= 0 ? filteredItems[activeIndex] : null;

  useEffect(() => {
    const validSet = new Set(filteredItems.map((i) => i.id));
    const curIds = selectedIdsRef.current;
    const pruned = curIds.filter((id) => validSet.has(id));
    const curId = selectedIdRef.current;
    if (curId === null && curIds.length === 0) return;
    const curIdValid = Boolean(curId && validSet.has(curId));

    let nextId = curId;
    let nextIds = pruned;

    if (!curIdValid) {
      if (pruned.length > 0) {
        nextId = pruned[0];
      } else {
        const fallback = filteredItems[0]?.id ?? null;
        nextId = fallback;
        if (curIds.length > 0 && fallback) {
          nextIds = [fallback];
        }
      }
    }

    const idsChanged =
      nextIds.length !== curIds.length ||
      nextIds.some((id, idx) => id !== curIds[idx]);
    if (idsChanged) {
      selectedIdsRef.current = nextIds;
      setSelectedIds(nextIds);
    }
    if (nextId !== curId) {
      selectedIdRef.current = nextId;
      setSelectedId(nextId);
    }
  }, [filteredItems]);

  const filteredIdSet = useMemo(
    () => new Set(filteredItems.map((i) => i.id)),
    [filteredItems]
  );

  const effectiveSelectedIds = useMemo(() => {
    const base = selectedIds.filter((id) => filteredIdSet.has(id));
    if (viewMode === "grid" && burstStackingOn && onlyShowBursts) {
      return base.filter((id) => visibleGridIdSet.has(id));
    }
    return base;
  }, [
    selectedIds,
    filteredIdSet,
    viewMode,
    burstStackingOn,
    onlyShowBursts,
    visibleGridIdSet,
  ]);

  const selectedIdSet = useMemo(
    () => new Set(effectiveSelectedIds),
    [effectiveSelectedIds]
  );

  const selectedItemsList = useMemo(
    () => filteredItems.filter((i) => selectedIdSet.has(i.id)),
    [filteredItems, selectedIdSet]
  );

  const selectAllVisible = useCallback(() => {
    const ids = viewMode === "grid"
      ? gridSelectionIds(visualGridEntries)
      : filteredItems.map(i => i.id);
    const active = selectedIdRef.current;
    setSelectedSync(active && ids.includes(active) ? active : ids[0] ?? null, ids);
  }, [viewMode, visualGridEntries, filteredItems, setSelectedSync]);

  const matchCandidates = useMemo(
    () => viewMode === "grid" && burstStackingOn && onlyShowBursts
      ? filteredItems.filter(item => visibleGridIdSet.has(item.id)) : filteredItems,
    [viewMode, burstStackingOn, onlyShowBursts, filteredItems, visibleGridIdSet]
  );
  const openMatches = useCallback(() => {
    if (loadingRef.current || activeLoadSessionRef.current !== null || !matchCandidates.length) return;
    setMatches({
      visible: true,
      context: {
        session: loadSessionRef.current, items: matchCandidates,
        selected: effectiveSelectedIds, activeId: activeItem?.id ?? null,
      },
    });
  }, [matchCandidates, effectiveSelectedIds, activeItem?.id]);

  const openProof = useCallback(() => {
    if (loadingRef.current || activeLoadSessionRef.current !== null || !matchCandidates.length) return;
    const ordered = viewMode === "grid"
      ? visualGridEntries.flatMap(entry => entry.burstCollapsed ? entry.burstMembers : [entry.item])
      : matchCandidates;
    setProof({
      session: loadSessionRef.current, items: ordered,
      selected: effectiveSelectedIds, activeId: activeItem?.id ?? null,
    });
  }, [viewMode, visualGridEntries, matchCandidates, effectiveSelectedIds, activeItem?.id]);

  const openPresentation = useCallback(() => {
    if (loadingRef.current || activeLoadSessionRef.current !== null) return;
    const visible = viewMode === "grid" ? gridSelectionIds(visualGridEntries) : matchCandidates.map(i => i.id);
    setClient(presentation(visible, effectiveSelectedIds, activeItem?.id ?? null));
  }, [viewMode, visualGridEntries, matchCandidates, effectiveSelectedIds, activeItem?.id]);

  const clientIds = client?.ids;
  const clientItems = useMemo(() => {
    if (!clientIds) return [];
    const rows = new Map(items.map(item => [item.id, item]));
    return clientIds.map(id => rows.get(id)).filter((item): item is MediaItem => Boolean(item));
  }, [clientIds, items]);
  const clientIndex = Math.min(client?.index ?? 0, clientItems.length - 1);
  const clientItem = clientItems[clientIndex] ?? null;

  function selectResultsInGrid(ids: string[], announce = true) {
    if (!ids.length) return;
    if (onlyShowBursts && ids.some(id => !visibleGridIdSet.has(id))) setOnlyShowBursts(false);
    setSelectedSync(ids[0], ids);
    setMatches(null);
    setProof(null);
    if (burstStackingOn) {
      setExpandedBursts(prev => {
        const expanded = { ...prev };
        for (const id of ids) {
          const burst = burstInfo.byItemId.get(id);
          if (burst) expanded[burst.group.id] = true;
        }
        return expanded;
      });
    }
    setViewMode("grid");
    if (announce) showToast(`已选中 ${ids.length} 项，未更改审片标记`);
  }

  const matchComparison = viewMode === "compare" ? matches?.comparison : undefined;
  const pairIndex = matchComparison?.cursor ?? null;
  const pairCount = matchComparison && pairIndex !== null ? matchComparison.ids.length - 1 : 0;
  const stepPair = useCallback((direction: number) => {
    if (!matches || !matchComparison || pairIndex === null || matches.visible ||
        loadingRef.current || activeLoadSessionRef.current !== null) return;
    let cursor = pairIndex + direction;
    while (cursor > 0 && cursor <= pairCount && !filteredIdSet.has(matchComparison.ids[cursor])) {
      cursor += direction;
    }
    if (cursor < 1 || cursor > pairCount) return;
    const comparison = { ...matchComparison, cursor };
    const { selected } = comparisonFrame(comparison);
    setSelectedSync(selected[0], selected);
    setMatches({ ...matches, comparison });
  }, [matches, matchComparison, pairIndex, pairCount, filteredIdSet, setSelectedSync]);

  const compareItems = useMemo(() => {
    if (matchComparison) {
      const { panels, selected } = comparisonFrame(matchComparison);
      if (selected.length !== selectedIdSet.size || !selected.every(id => selectedIdSet.has(id))) return [];
      const byId = new Map(filteredItems.map(item => [item.id, item]));
      if (!panels.every(id => byId.has(id))) return [];
      return panels.map(id => byId.get(id)!);
    }
    if (effectiveSelectedIds.length >= 2) {
      return filteredItems.filter((i) => selectedIdSet.has(i.id));
    }
    if (activeIndex >= 0 && activeIndex + 1 < filteredItems.length) {
      return [filteredItems[activeIndex], filteredItems[activeIndex + 1]];
    }
    return activeItem ? [activeItem] : [];
  }, [
    effectiveSelectedIds.length,
    selectedIdSet,
    filteredItems,
    activeIndex,
    activeItem,
    matchComparison,
  ]);

  const duelScope = useRef({ duel, matchCandidates });
  duelScope.current = { duel, matchCandidates };
  const openDuel = useCallback(() => {
    if (loadingRef.current || activeLoadSessionRef.current !== null) return;
    const ordered = viewMode === "compare" ? compareItems : viewMode === "grid"
      ? visualGridEntries.flatMap(entry => entry.burstCollapsed ? entry.burstMembers : [entry.item])
      : matchCandidates;
    try {
      setDuel(duelSession(ordered, viewMode === "compare" ? null : selectedIdSet,
        loadSessionRef.current, pairIndex !== null));
    } catch (e) {
      showToast(e instanceof Error ? e.message : String(e));
    }
  }, [viewMode, compareItems, visualGridEntries, matchCandidates, selectedIdSet, pairIndex, showToast]);

  useEffect(() => {
    if (!matches || duel || showSmart) return;
    if (!matches.visible && viewMode !== "compare") setMatches(null);
    else if (matchComparison && compareItems.length < 2) {
      // A filter or a manual edit removed a panel. Never substitute a
      // neighbouring photo outside this result group.
      setMatches({ context: matches.context, visible: true });
      setViewMode("grid");
    }
  }, [viewMode, matches, matchComparison, compareItems.length, duel, showSmart]);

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

  const resetMediaCaches = useCallback(() => {
    prewarmSessionRef.current = null;
    setMatches(null);
    setProof(null);
    setClient(null);
    setShowSmart(false);
    setDuel(null);
    sharpnessTask.current = null;
    setSharpnessProgress("");
    clearThumbUrlCache();
    clearFocusOverlayCaches();
    rawPreviews.clear();
    setCloseupUrl(null);
    setActiveFocusMeta(null);
    setMediaRevision(revision => revision + 1);
  }, [rawPreviews]);

  const handleClearCache = useCallback(async () => {
    try {
      prewarmSessionRef.current = null;
      setPrewarmProgress(null);
      await invoke("cancel_folder_prewarm");
      await invoke("clear_cache");
      resetMediaCaches();
      refreshCacheStats();
      showToast("预览缓存已清理");
    } catch (err) {
      showToast(String(err));
    }
  }, [refreshCacheStats, resetMediaCaches, showToast]);

  const cancelAiTask = useCallback(() => {
    const task = aiTaskRef.current;
    if (!task || task.cancelled) return;
    // Set this before IPC, even if a final response is already in transit.
    task.cancelled = true;
    void invoke("cancel_ai_review").catch(() => {
      showToast("未能停止后台请求，返回的建议不会自动应用");
    });
  }, [showToast]);

  const clearActiveWorkspace = useCallback(
    (nextProjectId: string | null) => {
      if (lastPosTimerRef.current) {
        window.clearTimeout(lastPosTimerRef.current);
        lastPosTimerRef.current = null;
      }
      void flushPendingSaves().catch(() => {});
      ++loadSessionRef.current;
      workspaceEpochRef.current += 1;
      const prevExtractTid = extractCtrl.cancel();
      if (prevExtractTid) {
        invoke("cancel_extract", { taskId: prevExtractTid }).catch(() => {});
      }
      cancelAiTask();
      resetMediaCaches();
      activeLoadSessionRef.current = null;
      setPendingTrashItems(null);
      setContextMenu(null);
      setShowExtractModal(false);
      setExtractResult(null);
      setExtractResultTargetDir(null);
      setExtractProgress(null);
      setExtracting(false);
      invoke("cancel_folder_prewarm").catch(() => {});
      if (prewarmHideTimerRef.current) {
        window.clearTimeout(prewarmHideTimerRef.current);
        prewarmHideTimerRef.current = null;
      }
      setPrewarmProgress(null);
      setScanProgress(null);
      setLoadingSync(false);
      suppressLastPosRef.current = false;
      initialAutoIdRef.current = null;
      setResumePrompt(null);
      setActivePaths([]);
      activePathsRef.current = [];
      setActiveProjectId(nextProjectId);
      activeProjectIdRef.current = nextProjectId;
      saveTargetRef.current = {
        rootDir: "",
        syncXmp: saveTargetRef.current.syncXmp,
      };
      setSubdirFilter(null);
      subdirFilterRef.current = null;
      setSmart(null);
      setItemsSync([]);
      setSelectedSync(null, []);
      setUndoStackSync([]);
      setRedoStackSync([]);
      setErrorMsgSync("");
    },
    [
      cancelAiTask,
      resetMediaCaches,
      extractCtrl,
      flushPendingSaves,
      setLoadingSync,
      setErrorMsgSync,
      setItemsSync,
      setSelectedSync,
      setUndoStackSync,
      setRedoStackSync,
    ]
  );

  const loadDirectories = useCallback(
    async (
      dirPaths: string[],
      isRecursive: boolean,
      projectId: string | null = null,
      focusFile?: string | null,
      initialSubdirFilter?: SubdirFilter | null
    ): Promise<LoadDirectoriesResult> => {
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

      const sessionId = ++loadSessionRef.current;
      setMatches(null);
      setProof(null);
      setClient(null);
      setShowSmart(false);
      setDuel(null);
      cancelAiTask();
      activeLoadSessionRef.current = sessionId;
      invoke("cancel_folder_prewarm").catch(() => {});
      if (prewarmHideTimerRef.current) {
        window.clearTimeout(prewarmHideTimerRef.current);
        prewarmHideTimerRef.current = null;
      }
      setPrewarmProgress(null);
      setScanProgress(null);

      try {
        await flushPendingSaves();
        if (sessionId !== loadSessionRef.current) {
          return { status: "cancelled" };
        }

        const cleaned = Array.from(
          new Set(dirPaths.map((d) => d.trim()).filter(Boolean))
        );
        if (cleaned.length === 0) {
          if (reviewSaves.size > 0) {
            await flushPendingSaves();
            if (sessionId !== loadSessionRef.current) {
              return { status: "cancelled" };
            }
          }
          resetMediaCaches();
          workspaceEpochRef.current += 1;
          const prevExtractTid = extractCtrl.cancel();
          if (prevExtractTid) {
            invoke("cancel_extract", { taskId: prevExtractTid }).catch(() => {});
          }
          setPendingTrashItems(null);
          setContextMenu(null);
          setShowExtractModal(false);
          setExtractResult(null);
          setExtractResultTargetDir(null);
          setExtractProgress(null);
          setExtracting(false);
          if (shouldCommitRecursive("empty")) {
            recursiveRef.current = isRecursive;
            setRecursive(isRecursive);
          }
          setActivePaths([]);
          activePathsRef.current = [];
          setActiveProjectId(projectId);
          activeProjectIdRef.current = projectId;
          saveTargetRef.current = {
            rootDir: "",
            syncXmp: saveTargetRef.current.syncXmp,
          };
          setSubdirFilter(null);
          subdirFilterRef.current = null;
          setItemsSync([]);
          setSelectedSync(null, []);
          setUndoStackSync([]);
          setRedoStackSync([]);
          setLoadingSync(false);
          setScanProgress(null);
          setErrorMsgSync("");
          return { status: "empty", total: 0, selectedId: null };
        }

        const projObj = projectId
          ? libraryRef.current.projects.find((p) => p.id === projectId)
          : null;

        try {
          const existMap = await invoke<Record<string, boolean>>("check_paths_exist", {
            paths: cleaned,
          });
          if (sessionId !== loadSessionRef.current) {
            return { status: "cancelled" };
          }
          const missing = cleaned.filter((p) => existMap[p] === false);
          const valid = cleaned.filter((p) => existMap[p] !== false);
          if (missing.length > 0) {
            setLoadingSync(false);
            setScanProgress(null);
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
            return {
              status: "missing",
              missingPaths: missing,
              total: 0,
              selectedId: null,
            };
          }
        } catch {
          if (sessionId !== loadSessionRef.current) {
            return { status: "cancelled" };
          }
          // Proceed cleanly to scan if existence probe fails
        }

        if (reviewSaves.size > 0) {
          await flushPendingSaves();
          if (sessionId !== loadSessionRef.current) {
            return { status: "cancelled" };
          }
        }


        const targetScopeKey = buildViewScopeKey(
          projectId,
          cleaned,
          initialSubdirFilter ?? null,
        );
        const targetPrefs = loadFolderViewPrefs(targetScopeKey);
        // Keep the previous committed paths/project/items/selection/prefs untouched until
        // scan_folders completes for the latest session so stale A items never bind to B.
        setLoadingSync(true);
        setErrorMsgSync("");
        try {
          const scanned = await invoke<MediaItem[]>("scan_folders", {
            dirPaths: cleaned,
            recursive: isRecursive,
            sessionId,
          });
          if (sessionId !== loadSessionRef.current) {
            return { status: "cancelled" };
          }
          if (reviewSaves.size > 0) {
            await flushPendingSaves();
            if (sessionId !== loadSessionRef.current) {
              return { status: "cancelled" };
            }
          }
          // Invalidate even when reopening the same path or replacing a card.
          resetMediaCaches();
          const isSameScope = samePathScope(
            activePathsRef.current,
            activeProjectIdRef.current,
            cleaned,
            projectId,
            normPath
          );
          if (!isSameScope) {
            workspaceEpochRef.current += 1;
            const prevExtractTid = extractCtrl.cancel();
            if (prevExtractTid) {
              invoke("cancel_extract", { taskId: prevExtractTid }).catch(() => {});
            }
            setShowExtractModal(false);
            setExtractResult(null);
            setExtractResultTargetDir(null);
            setExtractProgress(null);
            setExtracting(false);
          }
          setPendingTrashItems(null);
          setContextMenu(null);
          if (shouldCommitRecursive("ok")) {
            recursiveRef.current = isRecursive;
            setRecursive(isRecursive);
          }
          setSortKey(targetPrefs.sortKey);
          setSortDir(targetPrefs.sortDir);
          setGroupBy(targetPrefs.groupBy);
          sortKeyRef.current = targetPrefs.sortKey;
          sortDirRef.current = targetPrefs.sortDir;
          groupByRef.current = targetPrefs.groupBy;
          setActivePaths(cleaned);
          activePathsRef.current = cleaned;
          setActiveProjectId(projectId);
          activeProjectIdRef.current = projectId;
          saveTargetRef.current = {
            rootDir: cleaned[0] ?? "",
            syncXmp: saveTargetRef.current.syncXmp,
          };
          searchEpochRef.current += 1;
          ftsDirtyRef.current = false;
          setFtsIds(null);
          const nextSigMap = new Map<string, string>();
          for (const it of scanned) {
            nextSigMap.set(it.id, `${it.tags.join("\u001f")}\0${it.description}`);
          }
          searchSigMapRef.current = nextSigMap;
          setItemsSync(scanned);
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
        setSelectedSync(initialId, initialId ? [initialId] : []);
        setGridScrollResetKey((k) => k + 1);

        if (!isSameScope) {
          const pathSep = cleaned[0].includes("\\") ? "\\" : "/";
          const parentDir = cleaned[0].replace(/[\\/][^\\/]+$/, "");
          setExtractDir(
            projObj
              ? `${parentDir ? `${parentDir}${pathSep}` : pathSep}${projObj.name}_Selected`
              : `${cleaned[0]}_Selected`
          );
        }
        const finalSubdir =
          hasInitialMatch && initialSubdirFilter ? initialSubdirFilter : null;
        setSubdirFilter(finalSubdir);
        subdirFilterRef.current = finalSubdir;
        setTypeFilter("all");
        setStatusFilter("all");
        setSearchQuery("");
        setTagFilter(null);
        setRatingFilter(0);
        setColorFilter("");
        setCameraFilter("");
        setLensFilter("");
        setDateFilter("");
        setSmart(null);
        setExpandedBursts({});
        setSharpnessMap({});
        setAiResultsMap({});
        setAiBurstPick(null);
        setBurstStackingOn(false);
        setOnlyShowBursts(false);
        setUndoStackSync([]);
        setRedoStackSync([]);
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
            source_key: i.source_key,
            needs_exif:
              (i.media_type === "image" &&
                !i.camera &&
                !i.lens &&
                !i.focal_length &&
                !i.date_taken) ||
              (i.media_type === "video" && (!i.camera || !i.date_taken)),
          }));
          prewarmSessionRef.current = sessionId;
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
        return { status: "ok", total: scanned.length, selectedId: initialId };
        } catch (err) {
          if (sessionId === loadSessionRef.current) {
            if (reviewSaves.size > 0) {
              await flushPendingSaves();
              if (sessionId !== loadSessionRef.current) {
                return { status: "cancelled" };
              }
            }
            // Keep the last committed folder/items intact if switching to a new folder fails.
            if (activePathsRef.current.length === 0) {
              setItemsSync([]);
              setErrorMsgSync(String(err));
            } else {
              showToast(`切换目录失败，已保留当前画面：${String(err)}`);
            }
            return { status: "error", error: String(err) };
          }
          return { status: "cancelled" };
        } finally {
          if (shouldReleaseLoadBusy(sessionId, loadSessionRef.current)) {
            setLoadingSync(false);
            setScanProgress(null);
          }
        }
      } catch (err) {
        if (!shouldReleaseLoadBusy(sessionId, loadSessionRef.current)) {
          return { status: "cancelled" };
        }
        return { status: "error", error: String(err) };
      } finally {
        if (shouldReleaseLoadBusy(sessionId, loadSessionRef.current)) {
          setLoadingSync(false);
          setScanProgress(null);
          if (activeLoadSessionRef.current === sessionId) {
            activeLoadSessionRef.current = null;
          }
        }
      }
    },
    [
      cancelAiTask,
      resetMediaCaches,
      extractCtrl,
      reviewSaves,
      resetZoom,
      refreshCacheStats,
      syncHistoryProgress,
      flushPendingSaves,
      commitLastPosition,
      setLoadingSync,
      setErrorMsgSync,
      setItemsSync,
      setSelectedSync,
      setUndoStackSync,
      setRedoStackSync,
    ]
  );

  const loadDirectory = useCallback(
    async (dir: string, isRecursive: boolean, focusFile?: string | null) => {
      return await loadDirectories([dir], isRecursive, null, focusFile);
    },
    [loadDirectories]
  );

  // Native Drag-and-Drop folder/file open (supports single or multiple folders)
  const blockWorkspaceDrop = clientMode || showSmart || !!duel || !!proof || !!matches?.visible ||
    showExtractModal || showIngestModal || showAiModal || !!pendingTrashItems;
  useEffect(() => {
    // Native drops bypass the HTML modal backdrop. Never open a replacement
    // workspace in the middle of a proof, presentation or file operation.
    if (blockWorkspaceDrop) {
      setIsDragOver(false);
      return;
    }
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    getCurrentWebview()
      .onDragDropEvent(async (event) => {
        if (cancelled) return;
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
            if (cancelled) return;
            const dirs = Array.from(new Set(targets.map((t) => t.dir_path)));
            const focusFile =
              targets.length === 1 ? targets[0].focus_file : null;
            await loadDirectories(dirs, recursiveRef.current, null, focusFile);
          } catch (err) {
            if (!cancelled) showToast(String(err));
          }
        }
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [loadDirectories, showToast, blockWorkspaceDrop]);

  const handleOpenFolder = async () => {
    const selected = await invoke<string | null>("pick_folder", {
      title: "选择要审片的图片/视频文件夹",
    });
    if (selected) {
      await loadDirectory(selected, recursive);
    }
  };

  const handleOpenProject = useCallback(
    async (
      projectId: string,
      initialSubdirPath?: string | null,
      recursiveOverride?: boolean
    ): Promise<LoadDirectoriesResult | null> => {
      const proj = libraryRef.current.projects.find((p) => p.id === projectId);
      if (!proj) return null;
      if (proj.folders.length === 0) {
        clearActiveWorkspace(proj.id);
        showToast(`项目「${proj.name}」暂无文件夹，请在左侧“添加文件夹”`);
        return { status: "empty", total: 0, selectedId: null };
      }
      if (initialSubdirPath) {
        const wasRecursive = recursiveRef.current;
        const nextFilter: SubdirFilter = {
          path: initialSubdirPath,
          exact: false,
        };
        if (
          activeProjectIdRef.current === projectId &&
          wasRecursive &&
          activePathsRef.current.length > 0 &&
          !loadingRef.current &&
          activeLoadSessionRef.current === null &&
          !errorMsgRef.current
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
          return {
            status: "ok",
            total: latestItemsRef.current.length,
            selectedId: selectedIdRef.current,
          };
        }
        return await loadDirectories(
          proj.folders.map((f) => f.path),
          true,
          proj.id,
          null,
          nextFilter
        );
      }
      const prevRecursive = recursiveRef.current;
      const targetRecursive =
        typeof recursiveOverride === "boolean"
          ? recursiveOverride
          : prevRecursive;
      if (
        activeProjectIdRef.current === projectId &&
        activePathsRef.current.length > 0 &&
        !loadingRef.current &&
        activeLoadSessionRef.current === null &&
        !errorMsgRef.current &&
        (typeof recursiveOverride !== "boolean" ||
          recursiveOverride === prevRecursive)
      ) {
        if (subdirFilterRef.current !== null) {
          handleSelectSubdirFilter(null);
        }
        return {
          status: "ok",
          total: latestItemsRef.current.length,
          selectedId: selectedIdRef.current,
        };
      }
      return await loadDirectories(
        proj.folders.map((f) => f.path),
        targetRecursive,
        proj.id
      );
    },
    [clearActiveWorkspace, loadDirectories, handleSelectSubdirFilter, showToast]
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
      if (activeProjectIdRef.current === projectId) {
        clearActiveWorkspace(null);
      }
      showToast("已删除项目（原文件夹与文件不受影响）");
    },
    [persistLibrary, clearActiveWorkspace, showToast]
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

      if (activeProjectIdRef.current === projectId) {
        const nextFolders = [
          ...proj.folders.map((f) => f.path),
          targetPath,
        ];
        await loadDirectories(nextFolders, recursiveRef.current, projectId);
      }
    },
    [persistLibrary, refreshProjectSubdirs, loadDirectories, showToast]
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
    async (projectId: string, folderPath: string, skipReload = false) => {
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
      if (activeProjectIdRef.current === projectId) {
        if (remaining.length === 0) {
          clearActiveWorkspace(projectId);
        } else if (!skipReload) {
          await loadDirectories(remaining, recursiveRef.current, projectId);
        }
      }
    },
    [persistLibrary, clearActiveWorkspace, loadDirectories, showToast]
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
    (nextItems: MediaItem[], changedIds: string[], syncXmp?: boolean) => {
      const curPaths = activePathsRef.current;
      if (curPaths.length === 0 || changedIds.length === 0) return;
      latestItemsRef.current = nextItems;
      const changedSet = new Set(changedIds);
      let searchFieldsChanged = false;
      for (const item of nextItems) {
        if (!changedSet.has(item.id)) continue;
        const sig = `${item.tags.join("\u001f")}\0${item.description}`;
        if (searchSigMapRef.current.get(item.id) !== sig) {
          searchSigMapRef.current.set(item.id, sig);
          searchFieldsChanged = true;
        }
      }
      if (searchFieldsChanged) {
        ftsDirtyRef.current = true;
        searchEpochRef.current += 1;
        setFtsIds(null);
      }
      syncHistoryProgress(curPaths, nextItems, false, false);
      reviewSaves.enqueue(
        buildChangePayloads(nextItems, changedSet, saveTargetRef.current.rootDir),
        syncXmp ?? saveTargetRef.current.syncXmp
      );
      retryCount.current = 0;
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = window.setTimeout(() => {
        void flushPendingSaves().catch(() => {});
      }, 280);
    },
    [syncHistoryProgress, reviewSaves, flushPendingSaves]
  );

  const resolvePreviewSrc = useCallback(
    (item: MediaItem): string | null => {
      const path = item.media_type === "video" ? item.video_path :
        item.jpg_path || (item.raw_path && rawEntries.get(item.raw_path)?.path);
      return path ? convertFileSrc(path) + "?rev=" + mediaRevision : null;
    },
    [rawEntries, mediaRevision]
  );

  const handleRetryRawPreview = useCallback((path: string) => {
    void rawPreviews.load(path, requestRawPreview, true);
  }, [rawPreviews]);

  const requestDuelRaw = useCallback((path: string, retry: boolean) => {
    void rawPreviews.load(path, requestRawPreview, retry);
  }, [rawPreviews]);

  useEffect(() => {
    const targets = clientMode
      ? [clientItems[clientIndex], clientItems[clientIndex + 1], clientItems[clientIndex - 1]]
      : viewMode === "single" && activeIndex >= 0
      ? [filteredItems[activeIndex], filteredItems[activeIndex + 1], filteredItems[activeIndex - 1]]
      : viewMode === "compare" ? compareItems : [];
    for (const item of targets) {
      if (item?.media_type === "image" && !item.jpg_path && item.raw_path) {
        void rawPreviews.load(item.raw_path, requestRawPreview);
      }
    }
  }, [viewMode, clientMode, clientItems, clientIndex, activeIndex, filteredItems, compareItems, rawPreviews, rawEntries, mediaRevision]);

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
        img.src = convertFileSrc(n.jpg_path) + "?rev=" + mediaRevision;
      }
    }
  }, [viewMode, activeIndex, filteredItems, mediaRevision]);

  // Prefetch next RAW previews in background when stepping through Single View
  useEffect(() => {
    if (viewMode !== "single" || activeIndex < 0) return;
    const lookahead = filteredItems
      .slice(activeIndex + 2, activeIndex + 8)
      .filter(
        (i) =>
          i.media_type === "image" &&
          !i.jpg_path &&
          i.raw_path &&
          !rawPreviews.has(i.raw_path)
      )
      .map((i) => i.raw_path as string);
    if (lookahead.length > 0) {
      invoke("prefetch_raw_previews", { paths: lookahead }).catch(() => {});
    }
  }, [viewMode, activeIndex, filteredItems, rawPreviews, mediaRevision]);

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
  }, [viewMode, showCloseupStrip, activeItem, mediaRevision]);

  const goRelative = useCallback(
    (delta: number) => {
      if (filteredItems.length === 0) return;
      const nextIdx = Math.max(
        0,
        Math.min(filteredItems.length - 1, activeIndex + delta)
      );
      const nextId = filteredItems[nextIdx].id;
      setSelectedSync(nextId, [nextId]);
      resetZoom();
    },
    [filteredItems, activeIndex, resetZoom, setSelectedSync]
  );

  const moveGridSelection = useCallback(
    (delta: number) => {
      if (visualGridEntries.length === 0) return;
      const anchorId = activeItem?.id ?? selectedIdRef.current;
      if (!anchorId) {
        const id = visualGridEntries[0].item.id;
        setSelectedSync(id, [id]);
        return;
      }
      const matchesEntry = (
        e: (typeof visualGridEntries)[number],
        target: string | null
      ) =>
        Boolean(
          target &&
            (e.item.id === target ||
              (e.burstCollapsed && e.burstMembers.some((m) => m.id === target)))
        );

      let targetId: string;
      if (Math.abs(delta) <= 1 || groupBy === "none") {
        const curIdx = visualGridEntries.findIndex((e) =>
          matchesEntry(e, anchorId)
        );
        const baseIdx = curIdx >= 0 ? curIdx : 0;
        const nextIdx = Math.max(
          0,
          Math.min(visualGridEntries.length - 1, baseIdx + delta)
        );
        targetId = visualGridEntries[nextIdx].item.id;
      } else {
        const cols = Math.max(1, gridColsRef.current);
        const rows: string[][] = [];
        let curRow = 0;
        let curCol = 0;
        let found = false;
        for (const sec of groupedGridSections) {
          for (let i = 0; i < sec.entries.length; i += cols) {
            const slice = sec.entries.slice(i, i + cols);
            if (!found) {
              const matchCol = slice.findIndex((e) => matchesEntry(e, anchorId));
              if (matchCol >= 0) {
                curRow = rows.length;
                curCol = matchCol;
                found = true;
              }
            }
            rows.push(slice.map((e) => e.item.id));
          }
        }
        if (rows.length === 0) return;
        const dir = delta > 0 ? 1 : -1;
        const nextRow = Math.max(0, Math.min(rows.length - 1, curRow + dir));
        const targetRow = rows[nextRow];
        targetId = targetRow[Math.min(curCol, targetRow.length - 1)];
      }

      setSelectedSync(targetId, [targetId]);
    },
    [
      visualGridEntries,
      groupedGridSections,
      groupBy,
      activeItem?.id,
      setSelectedSync,
    ]
  );

  const handleAnalyzeBurstSharpness = useCallback(async () => {
    if (sharpnessTask.current) {
      sharpnessTask.current = null;
      setSharpnessProgress("");
      showToast("已停止锐度评测，保留已完成的评分");
      return;
    }
    const session = loadSessionRef.current;
    const ticket = Symbol();
    sharpnessTask.current = ticket;
    const current = () => sharpnessTask.current === ticket && session === loadSessionRef.current;
    setSharpnessProgress("准备中");
    try {
      const result = await scoreBursts(
        visibleBurstGroups, sharpnessMap,
        batch => invoke<SharpnessScore[]>("analyze_sharpness_batch", {
          items: batch.map(({ id, jpg_path, raw_path }) => ({ id, jpg_path, raw_path })),
        }),
        current,
        (scores, done, total) => {
          setSharpnessMap(prev => ({ ...prev, ...Object.fromEntries(scores.map(s => [s.id, s])) }));
          setSharpnessProgress(`${done}/${total}`);
        }
      );
      if (!current() || !result) return;
      const { scored, total } = result;
      showToast(total === 0 ? "当前连拍均已评分" :
        `已完成 ${scored} 张锐度评分${total > scored ? `，${total - scored} 张未能分析，可重试` : ""}`);
    } catch (err) {
      if (current()) showToast(`锐度分析失败: ${String(err)}`);
    } finally {
      if (sharpnessTask.current === ticket) {
        sharpnessTask.current = null;
        setSharpnessProgress("");
      }
    }
  }, [visibleBurstGroups, sharpnessMap, showToast]);

  const handleCompareBurst = useCallback(
    (members: MediaItem[]) => {
      if (members.length < 2) return;
      setSelectedSync(
        members[0].id,
        members.map((m) => m.id)
      );
      setViewMode("compare");
      const missing = members
        .filter((i) => !sharpnessMap[i.id])
        .map((i) => ({ id: i.id, jpg_path: i.jpg_path, raw_path: i.raw_path }));
      if (missing.length > 0) {
        const session = loadSessionRef.current;
        invoke<SharpnessScore[]>("analyze_sharpness_batch", { items: missing })
          .then((scores) => {
            if (session !== loadSessionRef.current) return;
            setSharpnessMap((prev) => {
              const next = { ...prev };
              for (const s of scores) next[s.id] = s;
              return next;
            });
          })
          .catch(() => {});
      }
    },
    [sharpnessMap, setSelectedSync]
  );

  const handleApplyAiResults = useCallback(
    (results: AiReviewItemResult[]) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const validMap = new Map(
        results.filter((r) => isValidAiItemResult(r)).map((r) => [r.id, r])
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
        setUndoStackSync((prev) => [...prev.slice(-49), entries]);
        setRedoStackSync([]);
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
        showToast(`已将 ${entries.length} 项 AI 建议应用到图库（${MOD_KEY}+Z 可撤销）`);
      } else {
        showToast("当前建议内容与图库一致");
      }
    },
    [persistChanges, setItemsSync, setUndoStackSync, setRedoStackSync, showToast]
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
      if (aiTaskRef.current || activeLoadSessionRef.current !== null) {
        showToast("请等待当前任务完成");
        return;
      }
      const task = { session: loadSessionRef.current, cancelled: false };
      aiTaskRef.current = task;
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
        const normalizedResults = res.results.map((r) =>
          !r.error && !isValidAiItemResult(r)
            ? { ...r, rating: 0, recommended_status: "pending" as const, error: "AI 返回字段无效" }
            : r
        );
        const normalizedRes: AiBatchResult = {
          ...res,
          results: normalizedResults,
          succeeded: normalizedResults.filter((r) => !r.error).length,
          failed: normalizedResults.filter((r) => Boolean(r.error)).length,
        };
        const outcome = resolveBatch(task, loadSessionRef.current, applyMode, normalizedRes, reviewTargets, itemsRef.current);
        if (!outcome) return;
        setAiResultsMap((prev) => {
          const next = { ...prev };
          for (const row of outcome.suggestions) {
            next[row.id] = row;
          }
          return next;
        });

        if (outcome.cancelled) {
          showToast(`已停止 AI 审片，已完成 ${normalizedRes.succeeded} 项，仅保留建议`);
        } else if (applyMode === "auto_apply" && normalizedRes.succeeded > 0) {
          if (outcome.apply.length > 0) handleApplyAiResults(outcome.apply);
          const skipped = normalizedRes.succeeded - outcome.apply.length;
          if (skipped > 0) {
            showToast(`已跳过 ${skipped} 项已更改或移除的素材，保留手动修改`);
          }
        } else if (normalizedRes.failed > 0 && normalizedRes.succeeded === 0) {
          const firstErr = normalizedRes.results.find((r) => r.error)?.error || "接口返回异常";
          showToast(`AI 分析失败: ${firstErr}`);
        } else {
          showToast(
            `AI 评片完成：成功 ${normalizedRes.succeeded} 项${normalizedRes.failed > 0 ? `，失败 ${normalizedRes.failed} 项` : ""}`
          );
        }
      } catch (err) {
        if (task.session === loadSessionRef.current && !task.cancelled) {
          showToast(`AI 调用失败: ${String(err)}`);
        }
      } finally {
        aiTaskRef.current = null;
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
      if (aiTaskRef.current || activeLoadSessionRef.current !== null) {
        showToast("请等待当前任务完成");
        return;
      }
      const task = { session: loadSessionRef.current, cancelled: false };
      aiTaskRef.current = task;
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
        if (task.cancelled || task.session !== loadSessionRef.current) return;
        setAiBurstPick(res);
        const winner = images.find((i) => i.id === res.best_id);
        showToast(
          winner
            ? `🤖 AI 优选推荐：${winner.base_name}`
            : "已完成 AI 连拍优选"
        );
      } catch (err) {
        if (task.session === loadSessionRef.current && !task.cancelled) {
          showToast(`AI 连拍优选失败: ${String(err)}`);
        }
      } finally {
        aiTaskRef.current = null;
        setAiBurstLoading(false);
      }
    },
    [sharpnessMap, showToast]
  );

  const pushUndo = useCallback(
    (entries: HistoryEntry[]) => {
      if (entries.length === 0) return;
      setUndoStackSync((prev) => [...prev.slice(-49), entries]);
      setRedoStackSync([]);
    },
    [setUndoStackSync, setRedoStackSync]
  );

  const handleUndo = useCallback((): boolean => {
    if (loadingRef.current || activeLoadSessionRef.current !== null) return false;
    const stack = undoStackRef.current;
    if (stack.length === 0) return false;
    const batch = stack[stack.length - 1];
    const map = new Map(batch.map((e) => [e.id, e]));
    const nextItems = itemsRef.current.map((item) => {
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
    setItemsSync(nextItems);
    setUndoStackSync(stack.slice(0, -1));
    setRedoStackSync([...redoStackRef.current.slice(-49), batch]);
    persistChanges(
      nextItems,
      batch.map((e) => e.id)
    );
    showToast("已撤销上一步操作");
    return true;
  }, [
    setItemsSync,
    setUndoStackSync,
    setRedoStackSync,
    persistChanges,
    showToast,
  ]);

  const handleRedo = useCallback((): boolean => {
    if (loadingRef.current || activeLoadSessionRef.current !== null) return false;
    const stack = redoStackRef.current;
    if (stack.length === 0) return false;
    const batch = stack[stack.length - 1];
    const map = new Map(batch.map((e) => [e.id, e]));
    const nextItems = itemsRef.current.map((item) => {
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
    setItemsSync(nextItems);
    setRedoStackSync(stack.slice(0, -1));
    setUndoStackSync([...undoStackRef.current.slice(-49), batch]);
    persistChanges(
      nextItems,
      batch.map((e) => e.id)
    );
    showToast("已重做操作");
    return true;
  }, [
    setItemsSync,
    setRedoStackSync,
    setUndoStackSync,
    persistChanges,
    showToast,
  ]);

  const updateItemsStatus = useCallback(
    (targetIds: string[], status: MediaStatus, shouldAdvance: boolean) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      const nextItems = itemsRef.current.map((item) => {
        if (!idSet.has(item.id) || item.status === status) return item;
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: status,
          prevTags: item.tags,
          nextTags: item.tags,
        });
        changedIds.push(item.id);
        return { ...item, status };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
      }

      if (shouldAdvance && autoAdvance && status !== "pending") {
        if (activeIndex >= 0 && activeIndex + 1 < filteredItems.length) {
          const nextId = filteredItems[activeIndex + 1].id;
          setSelectedSync(nextId, [nextId]);
          resetZoom();
        }
      }
    },
    [
      pushUndo,
      setItemsSync,
      persistChanges,
      autoAdvance,
      activeIndex,
      filteredItems,
      setSelectedSync,
      resetZoom,
    ]
  );

  const updateItemsRating = useCallback(
    (targetIds: string[], rating: number) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const clamped = Math.max(0, Math.min(5, rating));
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      const nextItems = itemsRef.current.map((item) => {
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
        changedIds.push(item.id);
        return { ...item, rating: clamped };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
      }
    },
    [pushUndo, setItemsSync, persistChanges]
  );

  const updateItemsColorLabel = useCallback(
    (targetIds: string[], color: ColorLabel) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const idSet = new Set(targetIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      const nextItems = itemsRef.current.map((item) => {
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
        changedIds.push(item.id);
        return { ...item, color_label: color };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
      }
    },
    [pushUndo, setItemsSync, persistChanges]
  );

  const updateItemsTransform = useCallback(
    (targetIds: string[], action: TransformAction) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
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
      const nextItems = itemsRef.current.map((item) => {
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
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
        showToast(
          changedIds.length > 1
            ? `已为 ${changedIds.length} 项应用：${labels[action]}`
            : labels[action]
        );
      }
    },
    [pushUndo, setItemsSync, persistChanges, showToast]
  );

  const handleCommitComparePick = useCallback(
    (keepId: string, rejectIds: string[]) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const rejectSet = new Set(rejectIds);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      let keepName = "";
      const nextItems = itemsRef.current.map((item) => {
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
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
        if (pairIndex === null) {
          selectedIdRef.current = keepId;
          setSelectedId(keepId);
        }
        showToast(rejectIds.length ? `已保留 ${keepName || "选中照片"}，其余 ${rejectIds.length} 张标记为去除` :
          `已保留 ${keepName || "选中照片"}，其他标记不变`);
      } else if (keepName) {
        if (pairIndex === null) {
          selectedIdRef.current = keepId;
          setSelectedId(keepId);
        }
        showToast(rejectIds.length ? `${keepName} 已为保留，其余照片已为去除状态` : `${keepName} 已为保留`);
      }
    },
    [pushUndo, setItemsSync, persistChanges, showToast, pairIndex]
  );

  const requestTrashItems = useCallback((list: MediaItem[]) => {
    const snap = {
      workspaceEpoch: workspaceEpochRef.current,
      loadSession: loadSessionRef.current,
      loading: loadingRef.current,
      activeLoadSession: activeLoadSessionRef.current,
    };
    if (!canStartWorkspaceAction(snap) || list.length === 0) return;
    pendingTrashEpochRef.current = snap.workspaceEpoch;
    setPendingTrashItems(list);
  }, []);

  const handleConfirmTrash = useCallback(async () => {
    const startSnap = {
      workspaceEpoch: workspaceEpochRef.current,
      loadSession: loadSessionRef.current,
      loading: loadingRef.current,
      activeLoadSession: activeLoadSessionRef.current,
    };
    if (!canStartWorkspaceAction(startSnap)) return;
    if (!pendingTrashItems || pendingTrashItems.length === 0) return;
    if (pendingTrashEpochRef.current !== startSnap.workspaceEpoch) {
      setPendingTrashItems(null);
      return;
    }
    const pendingSnapshot = pendingTrashItems;
    const startEpoch = startSnap.workspaceEpoch;
    const startLoadSession = startSnap.loadSession;
    setTrashing(true);
    try {
      await flushPendingSaves();
      const postFlushSnap = {
        workspaceEpoch: workspaceEpochRef.current,
        loadSession: loadSessionRef.current,
        loading: loadingRef.current,
        activeLoadSession: activeLoadSessionRef.current,
      };
      if (!isWorkspaceActionValid(postFlushSnap, startEpoch, startLoadSession)) {
        showToast("目录正在切换或已变更，已取消移入回收站");
        return;
      }
      const targetRoot = saveTargetRef.current.rootDir;
      const targets = pendingSnapshot.map((i) => ({
        id: i.id,
        source_key: i.source_key ?? "",
        pair_key: i.pair_key ?? null,
        root_dir: i.root_dir || targetRoot,
        canonical_root: i.canonical_root ?? null,
        dir_path: i.dir_path,
        jpg_path: i.jpg_path,
        raw_path: i.raw_path,
        video_path: i.video_path,
      }));
      const res = await invoke<TrashResult>("move_items_to_trash", { targets });
      const trashedSet = new Set(res.trashed_ids);
      reviewSaves.discard(trashedSet);
      const postTrashSnap = {
        workspaceEpoch: workspaceEpochRef.current,
        loadSession: loadSessionRef.current,
        loading: loadingRef.current,
        activeLoadSession: activeLoadSessionRef.current,
      };
      if (!isWorkspaceActionValid(postTrashSnap, startEpoch, startLoadSession)) {
        return;
      }
      const remaining = itemsRef.current.filter((i) => !trashedSet.has(i.id));
      setItemsSync(remaining);
      if (trashedSet.size > 0) {
        setUndoStackSync((prev) =>
          prev
            .map((batch) => batch.filter((entry) => !trashedSet.has(entry.id)))
            .filter((batch) => batch.length > 0)
        );
        setRedoStackSync((prev) =>
          prev
            .map((batch) => batch.filter((entry) => !trashedSet.has(entry.id)))
            .filter((batch) => batch.length > 0)
        );
      }
      const nextSelIds = selectedIdsRef.current.filter(
        (id) => !trashedSet.has(id)
      );
      const curSelId = selectedIdRef.current;
      const nextSelId =
        curSelId && !trashedSet.has(curSelId)
          ? curSelId
          : remaining[0]?.id ?? null;
      setSelectedSync(nextSelId, nextSelIds);
      if (
        statusFilter === "reject" &&
        remaining.length > 0 &&
        remaining.every((i) => i.status !== "reject")
      ) {
        setStatusFilter("all");
      }
      syncHistoryProgress(activePathsRef.current, remaining, false, true);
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
    setItemsSync,
    setUndoStackSync,
    setRedoStackSync,
    setSelectedSync,
    statusFilter,
    syncHistoryProgress,
    showToast,
  ]);

  const handleAddTag = useCallback(
    (ids: string[], tag: string) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const idSet = new Set(ids);
      const entries: HistoryEntry[] = [];
      const changedIds: string[] = [];
      const nextItems = itemsRef.current.map((item) => {
        if (!idSet.has(item.id) || item.tags.includes(tag)) return item;
        const nextTags = [...item.tags, tag];
        entries.push({
          id: item.id,
          prevStatus: item.status,
          nextStatus: item.status,
          prevTags: item.tags,
          nextTags,
        });
        changedIds.push(item.id);
        return { ...item, tags: nextTags };
      });
      if (entries.length > 0) {
        pushUndo(entries);
        setItemsSync(nextItems);
        persistChanges(nextItems, changedIds);
      }
    },
    [pushUndo, setItemsSync, persistChanges]
  );

  const handleRemoveTag = useCallback(
    (id: string, tag: string) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const entries: HistoryEntry[] = [];
      const nextItems = itemsRef.current.map((item) => {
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
        setItemsSync(nextItems);
        persistChanges(nextItems, [id]);
      }
    },
    [pushUndo, setItemsSync, persistChanges]
  );

  const handleChangeDescription = useCallback(
    (id: string, description: string) => {
      if (loadingRef.current || activeLoadSessionRef.current !== null) return;
      const nextItems = itemsRef.current.map((item) =>
        item.id === id ? { ...item, description } : item
      );
      setItemsSync(nextItems);
      persistChanges(nextItems, [id]);
    },
    [setItemsSync, persistChanges]
  );

  const handleGridSelect = useCallback(
    (id: string, e: MouseEvent) => {
      const anchorId = activeItem?.id ?? selectedIdRef.current;
      if (e.shiftKey && anchorId) {
        if (viewMode === "grid") {
          const matchesEntry = (
            entry: (typeof visualGridEntries)[number],
            target: string
          ) =>
            entry.item.id === target ||
            (entry.burstCollapsed &&
              entry.burstMembers.some((m) => m.id === target));
          const start = visualGridEntries.findIndex((entry) =>
            matchesEntry(entry, anchorId)
          );
          const end = visualGridEntries.findIndex((entry) =>
            matchesEntry(entry, id)
          );
          if (start >= 0 && end >= 0) {
            const [lo, hi] = start <= end ? [start, end] : [end, start];
            const rangeIds = visualGridEntries
              .slice(lo, hi + 1)
              .map((entry) => entry.item.id);
            const curSel = selectedIdRef.current;
            if (curSel && rangeIds.includes(curSel)) {
              selectedIdsRef.current = rangeIds;
              setSelectedIds(rangeIds);
            } else {
              setSelectedSync(rangeIds[0] ?? null, rangeIds);
            }
            return;
          }
        } else {
          const start = filteredItems.findIndex((i) => i.id === anchorId);
          const end = filteredItems.findIndex((i) => i.id === id);
          if (start >= 0 && end >= 0) {
            const [lo, hi] = start <= end ? [start, end] : [end, start];
            const rangeIds = filteredItems.slice(lo, hi + 1).map((i) => i.id);
            const curSel = selectedIdRef.current;
            if (curSel && rangeIds.includes(curSel)) {
              selectedIdsRef.current = rangeIds;
              setSelectedIds(rangeIds);
            } else {
              setSelectedSync(rangeIds[0] ?? null, rangeIds);
            }
            return;
          }
        }
      }
      if (e.ctrlKey || e.metaKey) {
        const cur = selectedIdsRef.current.filter(id =>
          viewMode !== "grid" || visibleGridIdSet.has(id));
        const curId = selectedIdRef.current;
        const collapsedEntry =
          viewMode === "grid"
            ? visualGridEntries.find(
                (entry) => entry.burstCollapsed && entry.item.id === id
              )
            : undefined;
        const entryIds = collapsedEntry
          ? collapsedEntry.burstMembers.map((m) => m.id)
          : [id];
        const isSelected = entryIds.some((mid) => cur.includes(mid));
        if (isSelected) {
          const removeSet = new Set(entryIds);
          const next = cur.filter((x) => !removeSet.has(x));
          const nextId =
            curId && next.includes(curId) ? curId : next[0] ?? null;
          setSelectedSync(nextId, next);
        } else {
          const next = [...cur, id];
          setSelectedSync(id, next);
        }
        return;
      }
      setSelectedSync(id, [id]);
    },
    [activeItem?.id, viewMode, visualGridEntries, visibleGridIdSet, filteredItems, setSelectedSync]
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
      const rot = normalizeRotation(activeItem?.rotation);
      const isSideways = rot === 90 || rot === 270;
      const baseW = isSideways ? imgRef.current.offsetHeight : imgRef.current.offsetWidth;
      const baseH = isSideways ? imgRef.current.offsetWidth : imgRef.current.offsetHeight;
      const maxTx = Math.max(0, (baseW * nextScale - vp.width) / 2);
      const maxTy = Math.max(0, (baseH * nextScale - vp.height) / 2);
      return { x: clamp(nextX, maxTx), y: clamp(nextY, maxTy) };
    },
    [activeItem?.rotation]
  );

  const activeRotation = normalizeRotation(activeItem?.rotation);
  useEffect(() => {
    if (scaleRef.current <= 1.02) return;
    setPan((prev) => {
      const clamped = clampPanForScale(prev.x, prev.y, scaleRef.current);
      const next = clamped.x === prev.x && clamped.y === prev.y ? prev : clamped;
      panRef.current = next;
      return next;
    });
  }, [activeRotation, clampPanForScale]);

  const applyAnchorZoom = useCallback(
    (targetScale: number, clientX?: number, clientY?: number) => {
      const clampedScale = Math.min(MAX_SCALE, Math.max(MIN_SCALE, targetScale));
      if (clampedScale <= 1.02) {
        resetZoom();
        return;
      }
      if (!viewportRef.current) {
        scaleRef.current = clampedScale;
        setScale(clampedScale);
        return;
      }
      const curScale = scaleRef.current;
      const curPan = panRef.current;
      const vp = viewportRef.current.getBoundingClientRect();
      const centerX = vp.left + vp.width / 2;
      const centerY = vp.top + vp.height / 2;
      const offsetX = clientX !== undefined ? clientX - centerX : 0;
      const offsetY = clientY !== undefined ? clientY - centerY : 0;
      const ratio = clampedScale / curScale;
      const rawX = offsetX - (offsetX - curPan.x) * ratio;
      const rawY = offsetY - (offsetY - curPan.y) * ratio;
      const nextPan = clampPanForScale(rawX, rawY, clampedScale);

      scaleRef.current = clampedScale;
      panRef.current = nextPan;
      setScale(clampedScale);
      setPan(nextPan);
    },
    [clampPanForScale, resetZoom]
  );

  useEffect(() => {
    if (!singleStageEl) return;
    const handleWheel = (e: WheelEvent) => {
      e.preventDefault();
      const factor = Math.exp(-e.deltaY * 0.0025);
      applyAnchorZoom(scaleRef.current * factor, e.clientX, e.clientY);
    };
    singleStageEl.addEventListener("wheel", handleWheel, { passive: false });
    return () => {
      singleStageEl.removeEventListener("wheel", handleWheel);
    };
  }, [singleStageEl, applyAnchorZoom]);

  useEffect(() => {
    try {
      localStorage.setItem("image_select_card_width", String(cardMinWidth));
    } catch {}
  }, [cardMinWidth]);

  const handleOpenContextMenu = useCallback(
    (item: MediaItem, e: MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (
        !canStartWorkspaceAction({
          workspaceEpoch: workspaceEpochRef.current,
          loadSession: loadSessionRef.current,
          loading: loadingRef.current,
          activeLoadSession: activeLoadSessionRef.current,
        })
      ) {
        return;
      }
      const inSelection = selectedIdSet.has(item.id);
      const targetIds =
        inSelection && effectiveSelectedIds.length > 1
          ? effectiveSelectedIds
          : [item.id];
      if (!inSelection) {
        setSelectedSync(item.id, [item.id]);
      }
      const targetSet = new Set(targetIds);
      const targetItems = itemsRef.current.filter((i) => targetSet.has(i.id));
      setContextMenu({
        x: e.clientX,
        y: e.clientY,
        item,
        targetIds,
        targetItems,
      });
    },
    [selectedIdSet, effectiveSelectedIds, setSelectedSync]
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
      if (e.isComposing || e.defaultPrevented || matches?.visible || proof || showSmart || duel || clientMode) return;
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
      if (relocateRequest || contextMenu || showIngestModal || showAiModal) {
        return;
      }
      if (loadingRef.current || activeLoadSessionRef.current !== null) {
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") {
        e.preventDefault();
        if (items.length > 0) setShowSmart(true);
        return;
      }
      const tag = (e.target as HTMLElement)?.tagName;
      if ((tag === "BUTTON" || tag === "A") && (e.key === "Enter" || e.key === " ")) return;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
        if (e.key === "Escape") {
          (e.target as HTMLElement).blur();
        }
        return;
      }

      if (e.key.toLowerCase() === "v" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        if (!e.repeat) openDuel();
        return;
      }
      if (e.key === "Tab" && !e.repeat && matchCandidates.length > 0) {
        e.preventDefault();
        openPresentation();
        return;
      }

      if (e.key === "?" || (e.shiftKey && e.key === "/")) {
        e.preventDefault();
        setShowShortcuts(true);
        return;
      }

      if (e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const starTargetIds =
          effectiveSelectedIds.length > 1
            ? effectiveSelectedIds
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
        if (matches && matchComparison) {
          e.preventDefault();
          setMatches({ ...matches, visible: true });
          return;
        }
        if (viewMode === "single") {
          if (scale > 1.02) {
            e.preventDefault();
            resetZoom();
            return;
          }
          if (effectiveSelectedIds.length > 1) {
            e.preventDefault();
            setSelectedSync(
              activeItem ? activeItem.id : null,
              activeItem ? [activeItem.id] : []
            );
            return;
          }
          e.preventDefault();
          setViewMode(prevNonSingleViewRef.current);
          return;
        }
        if (effectiveSelectedIds.length > 1) {
          e.preventDefault();
          setSelectedSync(
            activeItem ? activeItem.id : null,
            activeItem ? [activeItem.id] : []
          );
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
        if (matchComparison) {
          e.preventDefault();
          showToast("请返回查找结果选择整组");
          return;
        }
        if (filteredItems.length > 0) {
          e.preventDefault();
          selectAllVisible();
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

      if ((e.key === "b" || e.key === "B") && !e.shiftKey && !e.repeat) {
        e.preventDefault();
        openProof();
        return;
      }

      if ((e.key === "d" || e.key === "D") && !e.shiftKey && !e.repeat) {
        e.preventDefault();
        if (matches) setMatches({ ...matches, visible: true });
        else openMatches();
        return;
      }

      const actionTargetIds =
        effectiveSelectedIds.length > 1
          ? effectiveSelectedIds
          : activeItem
          ? [activeItem.id]
          : [];
      const isBatch = effectiveSelectedIds.length > 1;
      const color = !e.shiftKey ? colorShortcut(e.key, isBatch ? selectedItemsList : activeItem ? [activeItem] : []) : null;
      if (color !== null) {
        e.preventDefault();
        if (!e.repeat) updateItemsColorLabel(actionTargetIds, color);
        return;
      }

      switch (e.key) {
        case "ArrowRight":
          if (pairIndex !== null) {
            e.preventDefault();
            stepPair(1);
          } else if (viewMode === "grid") {
            e.preventDefault();
            moveGridSelection(1);
          } else if (viewMode === "single") {
            e.preventDefault();
            goRelative(1);
          } else if (
            viewMode === "compare" &&
            effectiveSelectedIds.length >= 2 &&
            compareItems.length > 0
          ) {
            e.preventDefault();
            const curCmpIdx = compareItems.findIndex(
              (i) => i.id === activeItem?.id
            );
            const nextCmpIdx =
              curCmpIdx >= 0
                ? Math.min(compareItems.length - 1, curCmpIdx + 1)
                : 0;
            const nextId = compareItems[nextCmpIdx].id;
            selectedIdRef.current = nextId;
            setSelectedId(nextId);
          }
          break;
        case "ArrowLeft":
          if (pairIndex !== null) {
            e.preventDefault();
            stepPair(-1);
          } else if (viewMode === "grid") {
            e.preventDefault();
            moveGridSelection(-1);
          } else if (viewMode === "single") {
            e.preventDefault();
            goRelative(-1);
          } else if (
            viewMode === "compare" &&
            effectiveSelectedIds.length >= 2 &&
            compareItems.length > 0
          ) {
            e.preventDefault();
            const curCmpIdx = compareItems.findIndex(
              (i) => i.id === activeItem?.id
            );
            const prevCmpIdx = curCmpIdx >= 0 ? Math.max(0, curCmpIdx - 1) : 0;
            const prevId = compareItems[prevCmpIdx].id;
            selectedIdRef.current = prevId;
            setSelectedId(prevId);
          }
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
          if (filteredItems.length === 0) break;
          e.preventDefault();
          if (viewMode === "grid") {
            resetZoom();
            setViewMode("single");
          } else {
            setViewMode("grid");
          }
          break;
        case "c":
        case "C":
          if (filteredItems.length === 0) break;
          e.preventDefault();
          setViewMode((m) => (m === "compare" ? "grid" : "compare"));
          break;
        case "z":
        case "Z":
          if (viewMode === "single" && activeItem?.media_type === "image") {
            e.preventDefault();
            if (scale > 1.02) resetZoom();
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
            if (videoRef.current.paused) {
              videoRef.current.play().catch(() => {});
            } else {
              videoRef.current.pause();
            }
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
    relocateRequest,
    contextMenu,
    clientMode,
    showSmart,
    duel,
    openDuel,
    items.length,
    openPresentation,
    matchCandidates,
    showIngestModal,
    showAiModal,
    matches,
    openMatches,
    proof,
    openProof,
    matchComparison,
    pairIndex,
    stepPair,
    extracting,
    goRelative,
    moveGridSelection,
    activeItem,
    filteredItems,
    effectiveSelectedIds,
    compareItems,
    selectAllVisible,
    selectedItemsList,
    setSelectedSync,
    handleCopyFiles,
    handleUndo,
    handleRedo,
    updateItemsStatus,
    updateItemsRating,
    updateItemsColorLabel,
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

  const extractSession = loadSessionRef.current;
  const extractPlan = useMemo(() => !showExtractModal ? null : planExtraction(
    items, matchCandidates, extractSelection?.session === extractSession ? extractSelection.ids : [], extractScope, rawOption
  ), [items, matchCandidates, extractSelection, extractSession, extractScope, rawOption, showExtractModal]);

  function openExtract(picks?: string[]) {
    if (loadingRef.current || activeLoadSessionRef.current !== null || extractCtrl.activeTaskId) return;
    setExtractResult(null);
    setExtractResultTargetDir(null);
    setExtractProgress(null);
    setExtractMode("copy");
    if (picks) setRawOption("both");
    setExtractSelection({ ids: picks ?? effectiveSelectedIds, session: loadSessionRef.current });
    setExtractScope(picks || effectiveSelectedIds.length > 1 ? "selected" : allKeepCount ? "keep_all" : "filtered_all");
    setShowExtractModal(true);
  }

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
    if (!libraryInit.canPersist()) return;
    try {
      localStorage.setItem(TUTORIAL_DONE_KEY, "1");
    } catch {}
    persistLibrary({ ...libraryRef.current, tutorial_completed: true }, true);
  }, [persistLibrary, libraryInit]);

  const handleSkipTutorial = useCallback(() => {
    if (!libraryInit.canPersist()) {
      showToast("项目库尚未就绪，暂未写入跳过状态");
      setShowTutorial(false);
      return;
    }
    markTutorialDone();
    setShowTutorial(false);
    showToast("已跳过教程，可在右上角「设置」中随时重新打开");
  }, [markTutorialDone, showToast, libraryInit]);

  const handleLoadSamples = useCallback(
    async (resetState: boolean, nextStep?: number) => {
      setSampleLoading(true);
      try {
        if (resetState) {
          await flushPendingSaves();
        }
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
    [flushPendingSaves, loadDirectories, showToast]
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
          setSelectedSync(sharp.id, [sharp.id]);
        }
        setViewMode("single");
        resetZoom();
      } else if (nextStep === 5) {
        const sharp = items.find((i) => i.base_name.includes("02_建筑网格"));
        const blur = items.find((i) => i.base_name.includes("03_建筑网格"));
        if (sharp && blur) {
          setSelectedSync(sharp.id, [sharp.id, blur.id]);
        } else if (filteredItems.length >= 2) {
          setSelectedSync(filteredItems[0].id, [
            filteredItems[0].id,
            filteredItems[1].id,
          ]);
        }
        setViewMode("compare");
      } else if (nextStep === 6) {
        setShowInspector(true);
        const target =
          items.find((i) => i.base_name.includes("06_标准色彩")) ??
          items.find((i) => i.base_name.includes("01_金色山峦")) ??
          items[0];
        if (target) {
          setSelectedSync(target.id, [target.id]);
        }
        setViewMode("single");
        resetZoom();
      } else if (nextStep === 7) {
        setShowInspector(true);
      }
    },
    [items, filteredItems, viewMode, resetZoom, setSelectedSync]
  );

  const handleFinishTutorialKeep = useCallback(() => {
    markTutorialDone();
    setShowTutorial(false);
    showToast("新手教程已完成！可继续使用例图练习或打开本地文件夹");
  }, [markTutorialDone, showToast]);

  const handleFinishTutorialClear = useCallback(() => {
    markTutorialDone();
    setShowTutorial(false);
    clearActiveWorkspace(null);
    showToast("新手教程已完成！选择或拖入文件夹即可开始审片");
  }, [markTutorialDone, clearActiveWorkspace, showToast]);

  const tutorialLiveStatus: TutorialLiveStatus = useMemo(
    () => ({
      multiSelected: effectiveSelectedIds.length >= 2,
      hasMarked: stats.keep + stats.reject > 0,
      hasTagged: allTags.length > 0,
      isZoomed: scale > 1.02,
    }),
    [effectiveSelectedIds.length, stats.keep, stats.reject, allTags.length, scale]
  );

  const handleRunExtract = async () => {
    if (!extractPlan || extracting || extractCtrl.activeTaskId) return;
    const startSnap = {
      workspaceEpoch: workspaceEpochRef.current,
      loadSession: loadSessionRef.current,
      loading: loadingRef.current,
      activeLoadSession: activeLoadSessionRef.current,
    };
    if (!canStartWorkspaceAction(startSnap)) {
      showToast("正在扫描目录，请稍后再提取");
      return;
    }
    const startEpoch = startSnap.workspaceEpoch;
    const startLoadSession = startSnap.loadSession;
    const targets = extractPlan.targets;
    const submittedTargetDir = extractDir.trim();
    const submittedMode = extractMode;
    const submittedRootDir = rootDir;
    const submittedPaths = [...activePaths];
    const submittedProjId = activeProjectId;
    const submittedRecursive = recursive;
    if (targets.length === 0 || !submittedTargetDir) return;
    const taskId = extractCtrl.begin();
    setExtracting(true);
    setExtractProgress(null);
    setExtractResult(null);
    setExtractResultTargetDir(null);
    try {
      await flushPendingSaves();
      if (extractCtrl.isCancelled(taskId)) {
        if (workspaceEpochRef.current === startEpoch) {
          setExtractResult({
            extracted_images: 0,
            extracted_raws: 0,
            extracted_videos: 0,
            cancelled: true,
            errors: [],
          });
        }
        return;
      }
      const postFlushSnap = {
        workspaceEpoch: workspaceEpochRef.current,
        loadSession: loadSessionRef.current,
        loading: loadingRef.current,
        activeLoadSession: activeLoadSessionRef.current,
      };
      if (!isWorkspaceActionValid(postFlushSnap, startEpoch, startLoadSession)) {
        if (workspaceEpochRef.current === startEpoch) {
          setExtractResult({
            extracted_images: 0,
            extracted_raws: 0,
            extracted_videos: 0,
            cancelled: true,
            errors: ["目录正在重新加载或已切换，已取消本次提取"],
          });
        }
        return;
      }
      const res = await invoke<ExtractResult>("extract_kept_files", {
        items: targets.map((k) => ({
          id: k.id,
          source_key: k.source_key ?? "",
          pair_key: k.pair_key ?? null,
          root_dir: k.root_dir || submittedRootDir,
          canonical_root: k.canonical_root ?? null,
          dir_path: k.dir_path,
          jpg_path: k.jpg_path,
          raw_path: k.raw_path,
          video_path: k.video_path,
          tags: k.tags,
        })),
        rootDir: submittedRootDir,
        targetDir: submittedTargetDir,
        mode: submittedMode,
        rawOption,
        folderLayout,
        taskId,
      });
      const postExtractSnap = {
        workspaceEpoch: workspaceEpochRef.current,
        loadSession: loadSessionRef.current,
        loading: loadingRef.current,
        activeLoadSession: activeLoadSessionRef.current,
      };
      if (workspaceEpochRef.current === startEpoch) {
        setExtractResult(res);
        setExtractResultTargetDir(hasExtractableOutput(res) ? submittedTargetDir : null);
      }
      if (
        submittedMode === "move" &&
        submittedPaths.length > 0 &&
        isWorkspaceActionValid(postExtractSnap, startEpoch, startLoadSession)
      ) {
        await loadDirectories(submittedPaths, submittedRecursive, submittedProjId);
      }
    } catch (err) {
      if (workspaceEpochRef.current === startEpoch) {
        setExtractResultTargetDir(null);
        setExtractResult({
          extracted_images: 0,
          extracted_raws: 0,
          extracted_videos: 0,
          cancelled: false,
          errors: [String(err)],
        });
      }
    } finally {
      const wasActive = extractCtrl.activeTaskId === taskId;
      extractCtrl.finish(taskId);
      if (wasActive) {
        setExtracting(false);
      }
    }
  };

  const handleCancelExtract = () => {
    const taskId = extractCtrl.cancel();
    if (taskId) {
      invoke("cancel_extract", { taskId }).catch(() => {});
    }
  };

  const activePreviewSrc = activeItem ? resolvePreviewSrc(activeItem) : null;
  const isZoomed = scale > 1.02;
  const isBatchSelected = effectiveSelectedIds.length > 1;
  const actionTargetIds = isBatchSelected
    ? effectiveSelectedIds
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
    const buildSnapshot = (overrides?: {
      active_paths?: string[];
      active_project_id?: string | null;
      view_mode?: ViewMode;
      selected_id?: string | null;
      selected_ids?: string[];
      status_filter?: StatusFilter;
      type_filter?: MediaTypeFilter;
      tag_filter?: string | null;
      search_query?: string;
      focus_assist?: boolean;
      exposure_clipping?: boolean;
      filtered_items_count?: number;
    }) => {
      const curItems = latestItemsRef.current;
      const keptCount = curItems.filter((i) => i.status === "keep").length;
      const rejectedCount = curItems.filter((i) => i.status === "reject").length;
      return {
        active_paths: overrides?.active_paths ?? activePathsRef.current,
        active_project_id:
          overrides?.active_project_id !== undefined
            ? overrides.active_project_id
            : activeProjectIdRef.current,
        view_mode: overrides?.view_mode ?? viewMode,
        selected_id:
          overrides?.selected_id !== undefined
            ? overrides.selected_id
            : selectedIdRef.current,
        selected_ids: overrides?.selected_ids ?? effectiveSelectedIds,
        status_filter: overrides?.status_filter ?? statusFilter,
        type_filter: overrides?.type_filter ?? typeFilter,
        tag_filter:
          overrides?.tag_filter !== undefined
            ? overrides.tag_filter
            : tagFilter,
        search_query: overrides?.search_query ?? searchQuery,
        smart_filter: smart ? describeFilter(smart) : null,
        total_items: curItems.length,
        filtered_items_count:
          overrides?.filtered_items_count ?? filteredItems.length,
        kept_count: keptCount,
        rejected_count: rejectedCount,
        pending_count: curItems.length - keptCount - rejectedCount,
        focus_assist: overrides?.focus_assist ?? focusAssistOn,
        exposure_clipping: overrides?.exposure_clipping ?? showExposureZebra,
      };
    };

    if (action !== "get_ui_state" && (showSmart || duel || proof || clientMode || matches?.visible)) {
      throw new Error("请先关闭当前审图窗口再更改工作区");
    }
    switch (action) {
      case "get_ui_state":
        if (loadingRef.current || activeLoadSessionRef.current !== null) {
          throw new Error("正在扫描目录，暂无法读取一致的界面状态");
        }
        return buildSnapshot();

      case "open_folder": {
        const dirPath = String(args.dir_path ?? "").trim();
        if (!dirPath) throw new Error("缺少 dir_path");
        const rec =
          args.recursive === undefined
            ? recursiveRef.current
            : Boolean(args.recursive);
        const focusFile =
          typeof args.focus_file === "string" ? args.focus_file : null;
        const loadRes = await loadDirectories([dirPath], rec, null, focusFile);
        if (loadRes.status === "cancelled") {
          throw new Error("打开文件夹操作已被新的加载请求取消");
        }
        if (loadRes.status === "error") {
          throw new Error(loadRes.error);
        }
        return {
          opened: dirPath,
          recursive: rec,
          total: loadRes.total,
          selected_id: loadRes.selectedId,
          ...(loadRes.status === "missing"
            ? { needs_relocate: true, missing_paths: loadRes.missingPaths }
            : {}),
        };
      }

      case "open_project": {
        const projId = String(args.project_id ?? "").trim();
        if (!projId) throw new Error("缺少 project_id");
        const proj = libraryRef.current.projects.find((p) => p.id === projId);
        if (!proj) throw new Error(`未找到项目: ${projId}`);
        const recOverride =
          typeof args.recursive === "boolean" ? args.recursive : undefined;
        const loadRes = await handleOpenProject(projId, null, recOverride);
        if (!loadRes) throw new Error(`未找到项目: ${projId}`);
        if (loadRes.status === "cancelled") {
          throw new Error("打开项目操作已被新的加载请求取消");
        }
        if (loadRes.status === "error") {
          throw new Error(loadRes.error);
        }
        return {
          opened_project_id: projId,
          recursive: recOverride ?? recursiveRef.current,
          total: loadRes.total,
          selected_id: loadRes.selectedId,
          ...(loadRes.status === "missing"
            ? { needs_relocate: true, missing_paths: loadRes.missingPaths }
            : {}),
        };
      }

      case "set_ui_view": {
        if (loadingRef.current || activeLoadSessionRef.current !== null) {
          throw new Error("正在扫描目录，请稍后再切换视图");
        }
        const nextViewMode = args.view_mode === "grid" || args.view_mode === "single" || args.view_mode === "compare"
          ? args.view_mode : viewMode;
        const nextStatusFilter = args.status_filter === "all" || args.status_filter === "pending" ||
          args.status_filter === "keep" || args.status_filter === "reject" ? args.status_filter : statusFilter;
        const nextTypeFilter = args.type_filter === "all" || args.type_filter === "image" || args.type_filter === "video"
          ? args.type_filter : typeFilter;
        const nextTagFilter = args.tag_filter === undefined ? tagFilter :
          typeof args.tag_filter === "string" ? args.tag_filter.trim() || null : null;
        const nextSearchQuery = typeof args.search_query === "string" ? args.search_query : searchQuery;
        const nextFocusAssist = typeof args.focus_assist === "boolean" ? args.focus_assist : focusAssistOn;
        const nextExposureClipping = typeof args.exposure_clipping === "boolean" ? args.exposure_clipping : showExposureZebra;
        const subdir = subdirFilterRef.current;
        const curItems = latestItemsRef.current;
        const base = baseResults(subdir ? curItems.filter(i => matchesSubdirFilter(i.dir_path, subdir)) : curItems, {
          typeFilter: nextTypeFilter, statusFilter: nextStatusFilter, tagFilter: nextTagFilter,
          ratingFilter, colorFilter, cameraFilter, lensFilter, dateFilter,
        }, nextSearchQuery, nextSearchQuery.trim() === searchQuery.trim() ? ftsIds : null,
        ftsDirtyRef.current, reviewSaves.size, Boolean(saveError));
        const nextFiltered = sortMediaItems(smartTest ? base.filter(smartTest) : base, sortKey, sortDir);
        let visible = nextFiltered;
        if (nextViewMode === "grid" && burstStackingOn && onlyShowBursts) {
          const ids = new Set(visibleBursts(burstInfo.groups, nextFiltered).flat().map(item => item.id));
          visible = nextFiltered.filter(item => ids.has(item.id));
        }
        const { active: nextSelectedId, ids: nextSelectedIds } = resolveViewSelection(
          visible, selectedIdRef.current, selectedIdsRef.current, args.selected_ids, args.active_id
        );
        if (nextSelectedId !== selectedIdRef.current || (nextViewMode === "single" && viewMode !== "single")) resetZoom();
        setViewMode(nextViewMode);
        setStatusFilter(nextStatusFilter);
        setTypeFilter(nextTypeFilter);
        setTagFilter(nextTagFilter);
        setSearchQuery(nextSearchQuery);
        setFocusAssistOn(nextFocusAssist);
        setShowExposureZebra(nextExposureClipping);
        setSelectedSync(nextSelectedId, nextSelectedIds);

        showToast("已同步 Agent 视图定位");
        return {
          applied: true,
          snapshot: buildSnapshot({
            view_mode: nextViewMode,
            status_filter: nextStatusFilter,
            type_filter: nextTypeFilter,
            tag_filter: nextTagFilter,
            search_query: nextSearchQuery,
            focus_assist: nextFocusAssist,
            exposure_clipping: nextExposureClipping,
            selected_id: nextSelectedId,
            selected_ids: nextSelectedIds,
            filtered_items_count: nextFiltered.length,
          }),
        };
      }

      case "update_items": {
        if (loadingRef.current || activeLoadSessionRef.current !== null) {
          throw new Error("正在扫描目录，请稍后再更新素材");
        }
        const rawUpdates = Array.isArray(args.updates) ? args.updates : [];
        if (rawUpdates.length === 0) {
          return { updated: 0, updated_ids: [], unknown_ids: [] };
        }

        const syncXmpOverride =
          typeof args.sync_xmp === "boolean" ? args.sync_xmp : undefined;
        if (
          syncXmpOverride !== undefined &&
          reviewSaves.size > 0
        ) {
          await flushPendingSaves();
          if (loadingRef.current || activeLoadSessionRef.current !== null) {
            throw new Error("正在扫描目录，请稍后再更新素材");
          }
        }

        const applied = applyBatchCullUpdates(itemsRef.current, rawUpdates);
        if (applied.changedIds.length > 0) {
          pushUndo(applied.entries);
          setItemsSync(applied.nextItems);
          persistChanges(applied.nextItems, applied.changedIds, syncXmpOverride);
          await flushPendingSaves();
          showToast(`Agent 已更新 ${applied.changedIds.length} 项素材（${MOD_KEY}+Z 可撤销）`);
        }
        return {
          updated: applied.changedIds.length,
          updated_ids: applied.changedIds,
          unknown_ids: applied.unknownIds,
        };
      }

      case "undo_redo": {
        if (loadingRef.current || activeLoadSessionRef.current !== null) {
          throw new Error("正在扫描目录，请稍后再执行撤销或重做");
        }
        const dir = args.direction === "redo" ? "redo" : "undo";
        const executed = dir === "redo" ? handleRedo() : handleUndo();
        if (executed) {
          await flushPendingSaves();
        }
        return { direction: dir, executed };
      }

      default:
        throw new Error(`未知桌面控制指令: ${action}`);
    }
  };

  useEffect(() => {
    let cancelled = false;
    let unlistenMcp: (() => void) | undefined;
    listen<{ request_id: string; action: string; args?: Record<string, unknown> }>(
      "mcp-ui-command",
      async (ev) => {
        if (cancelled) return;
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
      if (cancelled) fn();
      else unlistenMcp = fn;
    });
    return () => {
      cancelled = true;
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
                if (activePaths.length > 0) {
                  loadDirectories(activePaths, next, activeProjectId);
                } else {
                  recursiveRef.current = next;
                  setRecursive(next);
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
        <div className="review-controls flex items-center gap-1.5 min-w-0 flex-1 justify-center">
          <SegmentedControl<ViewMode>
            ariaLabel="视图模式切换"
            value={viewMode}
            onChange={(nextMode) => {
              if (nextMode === "single" && viewMode !== "single") {
                resetZoom();
              }
              setViewMode(nextMode);
            }}
            className="w-[252px] xl:w-[270px] shrink-0"
            tabs={[
              { id: "grid", label: "网格相册" },
              { id: "single", label: "大图精审" },
              { id: "compare", label: "并排对比" },
            ]}
          />

          <div
            className="toolbar-sort flex items-center h-9 rounded-full bg-[var(--cds-fill-secondary)] px-1.5 gap-0.5 shrink-0"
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
              aria-label="搜索文件名或标签"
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
          <CdsButton variant={smart ? "accent" : "ghost"} size="iconSm" pill
            icon={<ListFilter size={17} />} disabled={loading || !items.length}
            title={`组合筛选 (${MOD_KEY}+F)`} aria-label="组合筛选" aria-pressed={!!smart}
            onClick={() => setShowSmart(true)} />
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
            disabled={loading || matchCandidates.length === 0}
            onClick={openPresentation}
            title={isBatchSelected ? "演示当前选中的素材 (Tab)" : "演示当前筛选范围 (Tab)"}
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
            disabled={loading || (allKeepCount === 0 && matchCandidates.length === 0)}
            onClick={() => openExtract()}
            className="ml-0.5 tabular-nums"
            icon={<FolderOutput className="w-3.5 h-3.5" />}
          >
            {isBatchSelected ? "提取选中 (" + effectiveSelectedIds.length + ")" :
              "提取文件 (" + (allKeepCount || matchCandidates.length) + ")"}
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
              requestTrashItems(rej);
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
              if (pObj) {
                const clickedNorm = normPath(path);
                const projPaths = pObj.folders.map((f) => f.path);
                const projMissing = projPaths.filter(
                  (fp) =>
                    normPath(fp) === clickedNorm || missingPaths.has(normPath(fp))
                );
                const orderedMissing = [
                  path,
                  ...projMissing.filter((fp) => normPath(fp) !== clickedNorm),
                ];
                const projValid = projPaths.filter(
                  (fp) =>
                    normPath(fp) !== clickedNorm && !missingPaths.has(normPath(fp))
                );
                setRelocateRequest({
                  mode: "project",
                  missingPaths: orderedMissing,
                  validPaths: projValid,
                  projectId: pObj.id,
                  projectName: pObj.name,
                });
              } else {
                setRelocateRequest({
                  mode: "single",
                  missingPaths: [path],
                  validPaths: [],
                  projectId: null,
                  projectName: null,
                });
              }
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
          {smart && !loading && (
            <div className="shrink-0 h-9 px-3 flex items-center gap-2 bg-surface-1 border-b border-[var(--cds-border)] text-[13px]">
              <ListFilter size={15} className="text-[var(--cds-text-accent)] shrink-0" />
              <button className="truncate text-left cursor-pointer hover:underline min-w-0" type="button"
                title={describeFilter(smart)} aria-label="编辑组合筛选" onClick={() => setShowSmart(true)}>
                {describeFilter(smart)}
              </button>
              <span className="shrink-0 text-[var(--cds-text-muted)] ml-auto">{filteredItems.length} / {baseFiltered.length}</span>
              <CdsButton size="iconSm" variant="ghost" pill icon={<X size={15} />} title="清除组合筛选"
                aria-label="清除组合筛选" onClick={() => setSmart(null)} />
            </div>
          )}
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
                      setSelectedSync(target.itemId, [target.itemId]);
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
            <div className="grid-workspace relative flex-1 min-h-0 flex flex-col">
              <GridView
                key={mediaRevision}
                items={filteredItems}
                displayEntries={displayGridEntries}
                totalCount={items.length}
                burstGroupCount={visibleBurstGroupCount}
                burstStackingOn={burstStackingOn}
                onToggleBurstStacking={() => {
                  const next = !burstStackingOnRef.current;
                  burstStackingOnRef.current = next;
                  setBurstStackingOn(next);
                  if (!next) {
                    setOnlyShowBursts(false);
                    setExpandedBursts({});
                  }
                }}
                onlyShowBursts={onlyShowBursts}
                onToggleOnlyShowBursts={() => setOnlyShowBursts((v) => !v)}
                sortKey={sortKey}
                sortDir={sortDir}
                groupBy={groupBy}
                onChangeSortKey={handleChangeSortKey}
                onToggleSortDir={handleToggleSortDir}
                onChangeGroupBy={handleChangeGroupBy}
                onToggleBurstExpand={(burstId) => {
                  if (!burstStackingOnRef.current) {
                    const next: Record<string, boolean> = {};
                    for (const g of burstInfo.groups) {
                      next[g.id] = g.id !== burstId;
                    }
                    next[burstId] = false;
                    burstStackingOnRef.current = true;
                    setBurstStackingOn(true);
                    setExpandedBursts(next);
                    return;
                  }
                  setExpandedBursts((prev) => ({
                    ...prev,
                    [burstId]: !prev[burstId],
                  }));
                }}
                onCompareBurst={handleCompareBurst}
                onFindMatches={openMatches}
                onOpenProof={openProof}
                onOpenDuel={openDuel}
                onAnalyzeBurstSharpness={handleAnalyzeBurstSharpness}
                sharpnessProgress={sharpnessProgress}
                hasSharpnessScores={scoredAllBursts}
                gridColsRef={gridColsRef}
                selectedId={activeItem?.id ?? null}
                selectedIds={effectiveSelectedIds}
                cardMinWidth={cardMinWidth}
                setCardMinWidth={setCardMinWidth}
                onSelect={handleGridSelect}
                onSelectAll={selectAllVisible}
                onSelectIds={(ids) => {
                  if (ids.length > 0) {
                    setSelectedSync(ids[0], ids);
                  }
                }}
                onInvertSelection={() => {
                  const next = gridSelectionIds(visualGridEntries, selectedIdSet);
                  setSelectedSync(next[0] ?? null, next);
                }}
                onOpenSingle={(id) => {
                  setSelectedSync(id, [id]);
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
                <div className="selection-bar liquid-glass-clear absolute bottom-4 left-1/2 -translate-x-1/2 z-20 w-max max-w-[calc(100%-24px)] overflow-x-auto whitespace-nowrap flex items-center gap-2 px-3.5 h-11 rounded-full">
                  <span className="text-[13px] font-medium text-[var(--cds-text-primary)] pr-2 border-r border-[var(--cds-alpha-2)] tabular-nums shrink-0">
                    已选 {effectiveSelectedIds.length} 项
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      updateItemsStatus(actionTargetIds, "keep", false)
                    }
                    className="cds-press h-8 px-3.5 rounded-full text-[13px] font-medium bg-emerald-600 hover:bg-emerald-500 text-white flex items-center gap-1.5 cursor-pointer shrink-0"
                  >
                    <Check className="w-4 h-4" /> 保留<span>(P)</span>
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
                    <X className="w-4 h-4" /> 去除<span>(X)</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => setViewMode("compare")}
                    className="cds-btn-squish h-8 px-3 rounded-full text-[13px] bg-[var(--cds-accent-subtle)] hover:bg-[var(--cds-fill-accent)] hover:text-white text-[var(--cds-text-accent)] font-medium cursor-pointer shrink-0 transition-colors"
                  >
                    对比<span>(C)</span>
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setSelectedSync(
                        activeItem ? activeItem.id : null,
                        activeItem ? [activeItem.id] : []
                      )
                    }
                    className="cds-press h-8 px-2.5 rounded-full text-[13px] text-[var(--cds-text-muted)] hover:text-[var(--cds-text-primary)] cursor-pointer shrink-0"
                  >
                    取消<span>(Esc)</span>
                  </button>
                </div>
              )}
            </div>
          ) : viewMode === "compare" ? (
            <CompareView
              key={mediaRevision}
              items={compareItems}
              resolvePreviewSrc={resolvePreviewSrc}
              rawEntries={rawEntries}
              onRetryRaw={handleRetryRawPreview}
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
              onOpenDuel={openDuel}
              onReturnToMatches={matches && !matches.visible
                ? () => setMatches({ ...matches, visible: true }) : undefined}
              pair={pairIndex !== null ? { index: pairIndex, count: pairCount, step: stepPair } : undefined}
              hotkeysEnabled={
                !matches?.visible &&
                !showSmart &&
                !duel &&
                !proof &&
                !loading &&
                !contextMenu &&
                !showTutorial &&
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
                setSelectedSync(id, [id]);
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
                        (() => {
                          const normRot = normalizeRotation(activeItem.rotation);
                          const isSideways = normRot === 90 || normRot === 270;
                          const mediaTransform = buildCssTransform(
                            normRot,
                            activeItem.flip_h,
                            activeItem.flip_v
                          );
                          return (
                            <div className="relative w-full h-full max-h-[calc(100%-72px)] max-w-[92%] flex flex-col items-center justify-center">
                              <div
                                style={
                                  isSideways
                                    ? { containerType: "size" }
                                    : undefined
                                }
                                className={
                                  videoUnsupported
                                    ? "w-full flex-1 min-h-0 flex items-center justify-center"
                                    : "w-full h-full flex items-center justify-center"
                                }
                              >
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
                                    transform: mediaTransform,
                                    ...(isSideways
                                      ? {
                                          maxWidth: "100cqh",
                                          maxHeight: "100cqw",
                                          width: "auto",
                                          height: "auto",
                                        }
                                      : undefined),
                                  }}
                                  className="max-h-full max-w-full rounded-xl shadow-2xl outline-none"
                                />
                              </div>
                              {videoUnsupported && (
                                <div className="liquid-glass mt-3 px-4 py-2.5 rounded-xl flex items-center gap-3 text-xs shrink-0">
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
                          );
                        })()
                      ) : (
                        <div className="text-[var(--cds-text-muted)] text-sm">
                          无法加载视频
                        </div>
                      )
                    ) : activePreviewSrc ? (
                      <div
                        ref={setSingleStageEl}
                        className={`w-full h-full flex items-center justify-center overflow-hidden ${
                          isZoomed
                            ? isDragging
                              ? "cursor-grabbing"
                              : "cursor-grab"
                            : "cursor-zoom-in"
                        }`}
                        onMouseDown={(e) => {
                          if (e.button !== 0 || !isZoomed) return;
                          dragRef.current = {
                            active: true,
                            moved: false,
                            startX: e.clientX,
                            startY: e.clientY,
                            origX: panRef.current.x,
                            origY: panRef.current.y,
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
                          const nextPan = clampPanForScale(
                            dragRef.current.origX + dx,
                            dragRef.current.origY + dy,
                            scaleRef.current
                          );
                          panRef.current = nextPan;
                          setPan(nextPan);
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
                          key={mediaRevision + ":" + activeItem.id}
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
                    ) : activeItem.raw_path && rawEntries.get(activeItem.raw_path)?.error ? (
                      <div className="flex flex-col items-center gap-3 px-6 text-center text-[var(--cds-text-muted)] text-sm max-w-md">
                        <AlertTriangle className="w-6 h-6 text-amber-500" />
                        <span>无法提取 RAW 内嵌预览图</span>
                        <span className="text-xs opacity-80 break-all">
                          {rawEntries.get(activeItem.raw_path)?.error}
                        </span>
                        <button
                          type="button"
                          onClick={() => handleRetryRawPreview(activeItem.raw_path!)}
                          className="cds-press inline-flex items-center gap-1.5 px-3.5 h-8 rounded-lg text-[12.5px] bg-[var(--cds-alpha-1)] hover:bg-[var(--cds-alpha-2)] text-[var(--cds-text-primary)] cursor-pointer"
                        >
                          <RefreshCw className="w-3.5 h-3.5" />
                          重试提取
                        </button>
                      </div>
                    ) : !activeItem.raw_path ? (
                      <div className="text-[var(--cds-text-muted)] text-sm">
                        无法加载图像预览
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
                          已选 {effectiveSelectedIds.length} 项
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
                key={mediaRevision}
                items={filteredItems}
                activeId={activeItem?.id ?? null}
                activeIndex={activeIndex}
                selectedIds={effectiveSelectedIds}
                onSelectItem={(id, e) => {
                  const prevActiveId = activeItem?.id ?? selectedIdRef.current;
                  handleGridSelect(id, e);
                  if (
                    selectedIdRef.current !== prevActiveId ||
                    (!e.ctrlKey && !e.metaKey && !e.shiftKey)
                  ) {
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
              key={mediaRevision}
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
            onTrashItems={(list) => requestTrashItems(list)}
            onAddTag={handleAddTag}
            onRemoveTag={handleRemoveTag}
            onChangeDescription={handleChangeDescription}
            onRevealFile={handleRevealFile}
            onCopyFiles={handleCopyFiles}
            onClearSelection={() =>
              setSelectedSync(
                activeItem ? activeItem.id : null,
                activeItem ? [activeItem.id] : []
              )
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

      {!clientMode && libraryInitStatus === "error" && libraryInitError && (
        <div role="alert" className="fixed top-16 left-1/2 -translate-x-1/2 z-[210] max-w-xl rounded-xl bg-[var(--cds-bg-surface-1)] p-4 shadow-xl text-sm border border-red-500">
          <p className="font-medium text-red-400">项目库加载失败，已禁止覆盖原文件</p>
          <p className="break-all mt-1">{libraryInitError}</p>
          <div className="flex gap-4 mt-2">
            <button className="underline" onClick={loadLibraryInit}>重试加载项目库</button>
          </div>
        </div>
      )}

      {!clientMode && saveError && (
        <div role="alert" className="fixed bottom-16 left-1/2 -translate-x-1/2 z-[200] max-w-xl rounded-xl bg-[var(--cds-bg-surface-1)] p-4 shadow-xl text-sm border border-red-500">
          <p className="break-all">修改尚未完整保存，已保留待保存内容。{saveError}</p>
          <div className="flex gap-4 mt-2">
            <button className="underline" onClick={() => void flushPendingSaves().catch(() => {})}>重试</button>
            {reviewSaves.size > 0 && (
              <button className="underline" onClick={() => void flushPendingSaves(true).catch(() => {})}>本次仅保存到数据库</button>
            )}
          </div>
        </div>
      )}

      {!clientMode && toastMsg && (
        <div role="status" className="liquid-glass fixed bottom-20 left-1/2 -translate-x-1/2 z-50 max-w-[90vw] px-5 py-2.5 rounded-2xl flex items-center text-[13.5px] font-medium text-[var(--cds-text-primary)] break-all pointer-events-none">
          {toastMsg}
        </div>
      )}

      {!clientMode && contextMenu && (
        <ContextMenu
          menu={contextMenu}
          onClose={() => setContextMenu(null)}
          onSetStatus={(ids, status) => updateItemsStatus(ids, status, false)}
          onSetRating={updateItemsRating}
          onSetColorLabel={updateItemsColorLabel}
          onTransformItems={updateItemsTransform}
          onTrashItems={(list) => requestTrashItems(list)}
          onOpenSingle={(id) => {
            setSelectedSync(id, [id]);
            setViewMode("single");
            resetZoom();
          }}
          onCompare={() => setViewMode("compare")}
          onCopyFiles={handleCopyFiles}
          onCopyPath={handleCopyPath}
          onRevealFile={handleRevealFile}
        />
      )}

      {duel && (
        <DuelView context={duel} onClose={() => setDuel(null)} resolvePreviewSrc={resolvePreviewSrc}
          rawEntries={rawEntries} onRaw={requestDuelRaw}
          onUse={async (winner, action) => {
            function check() {
              const current = duelScope.current;
              if (!duel || duel.readOnly || !duel.items.includes(winner) || current.duel !== duel ||
                  loadingRef.current || activeLoadSessionRef.current !== null ||
                  !duelCurrent(duel, loadSessionRef.current, current.matchCandidates) ||
                  !duelCurrent(duel, loadSessionRef.current, itemsRef.current)) {
                throw new Error("照片、标记或选区已变化，请退出后重新优选。");
              }
            }
            check();
            await invoke("verify_proof_selection", {
              code: null, positions: [], targets: duel.items.map(mediaTarget),
            });
            check();
            if (action !== "select") {
              handleCommitComparePick(winner.id, action === "rejectOthers"
                ? duel.selected.filter(id => id !== winner.id) : []);
            }
            setDuel(null);
            selectResultsInGrid([winner.id], action === "select");
          }} />
      )}

      {showSmart && (
        <SmartFilterDialog active={smart} items={baseFiltered} onlyBursts={burstStackingOn && onlyShowBursts}
          onClose={() => setShowSmart(false)}
          onApply={filter => {
            setSmart(filter);
            if (filter) setOnlyShowBursts(false);
            setGridScrollResetKey(k => k + 1);
            setShowSmart(false);
          }} />
      )}

      {proof && (
        <ProofDialog context={proof} library={items} available={matchCandidates}
          session={loadSessionRef.current} onClose={() => setProof(null)}
          onUse={(ids, extract) => {
            if (loadingRef.current || activeLoadSessionRef.current !== null ||
                loadSessionRef.current !== proof.session) return;
            selectResultsInGrid(ids);
            if (extract) openExtract(ids);
          }}
        />
      )}

      {matches && (
        <MatchDialog
          context={matches.context}
          visible={matches.visible}
          available={matchCandidates}
          session={loadSessionRef.current}
          onClose={() => setMatches(matchComparison ? { ...matches, visible: false } : null)}
          onUse={(ids, action) => {
            if (loadingRef.current || activeLoadSessionRef.current !== null ||
                loadSessionRef.current !== matches.context.session) return;
            if (action !== "select") {
              const comparison = { ids, cursor: action === "pairs" ? 1 : null };
              const { selected } = comparisonFrame(comparison);
              setSelectedSync(selected[0], selected);
              setMatches({ ...matches, comparison, visible: false });
              setViewMode("compare");
            } else {
              selectResultsInGrid(ids);
            }
          }}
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
            if (activePaths.length > 0) {
              loadDirectories(activePaths, next, activeProjectId);
            } else {
              recursiveRef.current = next;
              setRecursive(next);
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

      {showExtractModal && extractPlan && (
        <ExtractModal
          keepCount={allKeepCount}
          plan={extractPlan}
          filteredCount={matchCandidates.length}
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
          resultTargetDir={extractResultTargetDir}
          onChooseDir={handleChooseExtractDir}
          onExtract={handleRunExtract}
          onCancelExtract={handleCancelExtract}
          onOpenExtractDir={() => {
            if (extractResultTargetDir) {
              invoke("open_with_default_app", { path: extractResultTargetDir }).catch((e) =>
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
          onCancelBatch={cancelAiTask}
          onApplyResults={handleApplyAiResults}
          onRunBurstPick={handleRunAiBurstPick}
          onFocusItem={(id) => {
            setSelectedSync(id, [id]);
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
              void handleRemoveFolderFromProject(projectId, oldPath, true);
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

      {client && (
        <ClientPresentationView
          key={mediaRevision}
          saveFailed={!!saveError}
          items={clientItems}
          selectionOnly={client.selectionOnly}
          activeIndex={clientIndex}
          activeItem={clientItem}
          previewSrc={clientItem ? resolvePreviewSrc(clientItem) : null}
          previewFailed={!!(clientItem?.raw_path && rawEntries.get(clientItem.raw_path)?.error)}
          onRetryRaw={handleRetryRawPreview}
          onShow={index => setClient(current => current === client && index >= 0 && index < clientItems.length
            ? { ...client, index } : current)}
          onTogglePick={(id, nextStatus) =>
            updateItemsStatus([id], nextStatus, false)
          }
          onExit={() => setClient(null)}
        />
      )}
    </div>
  );
}
