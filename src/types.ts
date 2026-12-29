export type MediaStatus = "pending" | "keep" | "reject";
export type ColorLabel = "" | "red" | "yellow" | "green" | "blue" | "purple";
export type ExposureBoost = 0 | 1 | 2;
export type MediaTypeFilter = "all" | "image" | "video";
export type StatusFilter = "all" | MediaStatus;
export type ViewMode = "grid" | "single" | "compare";
export type ThemeMode = "light" | "dark";
export type SortKey = "time" | "name" | "modified" | "size" | "rating" | "ext" | "status";
export type SortDir = "asc" | "desc";
export type GroupByKey = "none" | "ext" | "date" | "type" | "status" | "rating" | "subdir";
export type TransformAction = "cw90" | "ccw90" | "rot180" | "flipH" | "flipV" | "reset";

export interface FolderViewPrefs {
  sortKey: SortKey;
  sortDir: SortDir;
  groupBy: GroupByKey;
}
export type FolderLayout = "flat" | "by_type" | "by_tag" | "preserve_rel";

export interface SharpnessScore {
  id: string;
  score: number;
  hotspot_x: number;
  hotspot_y: number;
}

export interface TrashResult {
  trashed_ids: string[];
  trashed_files: number;
  errors: string[];
}

export interface CacheStats {
  total_bytes: number;
  file_count: number;
}

export interface MediaItem {
  id: string;
  source_key?: string;
  pair_key?: string | null;
  root_dir: string;
  canonical_root?: string | null;
  dir_path: string;
  base_name: string;
  media_type: "image" | "video";
  jpg_path: string | null;
  raw_path: string | null;
  video_path: string | null;
  status: MediaStatus;
  rating: number;
  color_label: ColorLabel;
  tags: string[];
  description: string;
  camera?: string | null;
  lens?: string | null;
  focal_length?: string | null;
  date_taken?: string | null;
  file_size: number;
  modified_ms: number;
  rotation?: number;
  flip_h?: boolean;
  flip_v?: boolean;
}

export interface HistoryEntry {
  path: string;
  note: string;
  total: number;
  reviewed: number;
  kept: number;
  last_opened_ms: number;
  last_item_id?: string | null;
  last_item_name?: string | null;
}

export interface ProjectFolder {
  path: string;
  note: string;
}

export interface Project {
  id: string;
  name: string;
  note: string;
  folders: ProjectFolder[];
  created_ms: number;
  last_item_id?: string | null;
  last_item_name?: string | null;
}

export interface IngestPrefs {
  target_dir: string;
  backup_dir: string;
  enable_backup: boolean;
  layout: string;
  incremental_skip: boolean;
  verify_after_copy: boolean;
  open_after_ingest: boolean;
  rename_template?: string;
  creator?: string;
  rights?: string;
  headline?: string;
}

export type AiProtocol = "openai_compat" | "gemini" | "ollama";
export type AiApplyMode = "suggest_only" | "auto_apply";
export type AiVideoMode = "auto" | "keyframes" | "gemini_native";
export type AiGeminiMediaResolution = "low" | "medium" | "high";
export type AiTagScopeMode = "free" | "prefer_list" | "strict_list";

export interface AiConfig {
  enabled: boolean;
  protocol: AiProtocol;
  provider_preset: string;
  base_url: string;
  api_key: string;
  model: string;
  max_image_dim: number;
  max_batch_count: number;
  apply_mode: AiApplyMode;
  custom_prompt: string;
  video_mode?: AiVideoMode;
  video_frame_count?: number;
  video_max_dim?: number;
  gemini_media_resolution?: AiGeminiMediaResolution;
  tag_count?: number;
  tag_scope_mode?: AiTagScopeMode;
  tag_scope_text?: string;
  tag_scope_source?: string;
}

export interface TagScopeImportResult {
  file_name: string;
  content: string;
  char_count: number;
  truncated: boolean;
}

export interface VideoProbeItem {
  path: string;
  duration_secs: number;
  width: number | null;
  height: number | null;
  file_size: number;
}

export interface AiVideoEnvSummary {
  has_ffmpeg: boolean;
  has_native_mf: boolean;
  videos: VideoProbeItem[];
}

export interface AiReviewItemResult {
  id: string;
  rating: number;
  recommended_status: MediaStatus;
  issues: string[];
  tags: string[];
  summary: string;
  error: string | null;
}

export interface AiProgress {
  current: number;
  total: number;
  file_name: string;
}

export interface AiBatchResult {
  results: AiReviewItemResult[];
  cancelled: boolean;
  succeeded: number;
  failed: number;
}

export interface AiBurstRankItem {
  id: string;
  score: number;
  note: string;
}

export interface AiBurstPickResult {
  best_id: string;
  reason: string;
  rankings: AiBurstRankItem[];
}

export interface VideoPreviewBatchPayload {
  session_id: number;
  entries: [string, string][];
}

export interface LibraryStore {
  history: HistoryEntry[];
  projects: Project[];
  tutorial_completed?: boolean;
  ingest_prefs?: IngestPrefs;
  ai_config?: AiConfig;
}

export interface CardDriveInfo {
  path: string;
  label: string;
  drive_type: string;
  total_bytes: number;
  free_bytes: number;
  has_dcim: boolean;
}

export interface IngestScanSummary {
  total_files: number;
  images: number;
  raws: number;
  videos: number;
  total_bytes: number;
}

export interface IngestProgress {
  current: number;
  total: number;
  copied_bytes: number;
  total_bytes: number;
  file_name: string;
  phase: string;
}

export interface IngestResult {
  copied_files: number;
  skipped_files: number;
  verified_files: number;
  backup_copied_files: number;
  copied_bytes: number;
  primary_dest_dir: string;
  dest_dirs: string[];
  cancelled: boolean;
  errors: string[];
}

export interface FocusPointBox {
  x: number;
  y: number;
  w: number;
  h: number;
  kind: string;
  in_focus: boolean;
}

export interface FocusOverlayData {
  source: string | null;
  af_area_mode: string | null;
  boxes: FocusPointBox[];
}

export interface ExifInfo {
  camera: string | null;
  lens: string | null;
  focal_length: string | null;
  aperture: string | null;
  shutter_speed: string | null;
  iso: string | null;
  date_taken: string | null;
  dimensions: string | null;
}

export interface HistogramData {
  r: number[];
  g: number[];
  b: number[];
  luma: number[];
}

export interface MediaDetails {
  exif: ExifInfo;
  histogram: HistogramData | null;
  focus?: FocusOverlayData | null;
}

export interface ExtractProgress {
  current: number;
  total: number;
  file_name: string;
}

export interface ExtractResult {
  extracted_images: number;
  extracted_raws: number;
  extracted_videos: number;
  cancelled: boolean;
  errors: string[];
}

export interface ScanProgress {
  session_id: number;
  scanned_files: number;
  dir_name: string;
}

export interface PrewarmProgressPayload {
  session_id: number;
  loaded: number;
  total: number;
  done: boolean;
  thumb_entries: [string, string][];
}

export interface ExifPatchPayload {
  id: string;
  camera: string | null;
  lens: string | null;
  focal_length: string | null;
  date_taken: string | null;
}

export interface ExifBatchPayload {
  session_id: number;
  patches: ExifPatchPayload[];
}

export interface RelocateInspectResult {
  exists: boolean;
  has_db: boolean;
  media_count: number;
}

export interface RelocateFolderResult {
  old_path: string;
  new_path: string;
  migrated_db_rows: number;
  updated_library: LibraryStore;
}

export interface RelocateRequest {
  mode: "single" | "project";
  missingPaths: string[];
  validPaths: string[];
  projectId: string | null;
  projectName: string | null;
  focusFile?: string | null;
}

export interface SubdirEntry {
  path: string;
  rel_path: string;
  name: string;
  depth: number;
  direct_count: number;
  total_count: number;
}

export interface SubdirFilter {
  path: string;
  exact?: boolean;
}

export interface ActiveSubdirNode {
  path: string;
  name: string;
  rel_path: string;
  depth: number;
  total: number;
  reviewed: number;
  kept: number;
  exact?: boolean;
}
