export type MediaStatus = "pending" | "keep" | "reject";
export type MediaTypeFilter = "all" | "image" | "video";
export type StatusFilter = "all" | MediaStatus;
export type ViewMode = "grid" | "single" | "compare";
export type ThemeMode = "light" | "dark";
export type SortKey = "name" | "modified" | "size";
export type SortDir = "asc" | "desc";
export type FolderLayout = "flat" | "by_type" | "by_tag" | "preserve_rel";

export interface CacheStats {
  total_bytes: number;
  file_count: number;
}

export interface MediaItem {
  id: string;
  root_dir: string;
  dir_path: string;
  base_name: string;
  media_type: "image" | "video";
  jpg_path: string | null;
  raw_path: string | null;
  video_path: string | null;
  status: MediaStatus;
  tags: string[];
  description: string;
  file_size: number;
  modified_ms: number;
}

export interface HistoryEntry {
  path: string;
  note: string;
  total: number;
  reviewed: number;
  kept: number;
  last_opened_ms: number;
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
}

export interface LibraryStore {
  history: HistoryEntry[];
  projects: Project[];
  tutorial_completed?: boolean;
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
