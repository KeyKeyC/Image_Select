# Image Select 项目进展与交接文档

本文档记录 `Image_Select` 当前已完成的功能模块、技术实现细节、持久化存储结构及 Windows 构建/调试注意事项，方便后续开发者快速接手迭代。

---

## 一、 整体进展状态

对照早期规划（见 [`DESIGN.md`](./DESIGN.md)），**Phase 1 ~ Phase 3 及多轮体验增强与 Bug 修复已全部完成并可编译产出 Release 可执行文件**：

| 阶段 / 模块 | 状态 | 已交付能力摘要 |
| :--- | :---: | :--- |
| **Phase 1：最小可用闭环** | 已完成 | 目录扫描、`JPG + RAW` 同名配对、视频混排预览、三态打标（保留/去除/待审）、复制/移动提取。 |
| **Phase 2：标签、XMP 与快速调用** | 已完成 | 右侧标签/描述面板（`T` 聚焦回车留本页）、每目录 SQLite + FTS5 实时搜索、批量打标、XMP 读写同步、`Ctrl+C` 复制实体文件到系统剪贴板。 |
| **Phase 3：大规模审片专业增强** | 已完成 | 虚拟滚动网格与胶片条、2~4 张同步平移缩放对比视图（`CompareView`）、RAW 内嵌预览提取与盘缓存、EXIF 详情与 64-bin RGB/Luma 直方图、按标签分目录导出。 |
| **界面视觉与启动体验优化** | 已完成 | 深浅双主题（默认深色 `#161615` 首屏防闪白 + 启动加载动画、扫描居中旋转提示条）；`windows_subsystem = "windows"` 及子进程 `0x08000000` 消除控制台黑窗；胶片条 `Ctrl`/`Shift` 多选及批量筛片；Sony XAVC S 视频回退系统播放器提示。 |
| **项目管理与历史进度模块** | 已完成 | 全局持久化存储历史目录审片进度；支持新建「项目」聚合多个目录联合审片；支持对项目、项目目录与历史目录设置**虚拟备注（不修改磁盘目录名）**。 |
| **中文路径稳定性修复** | 已完成 | 修复 Windows 下 `powershell FolderBrowserDialog` 因控制台代码页导致中文目录乱码（`??????`）的问题；改为原生 Win32 COM `IFileOpenDialog`（UTF-16），剪贴板 PowerShell 调用改为 UTF-16LE `-EncodedCommand`。 |
| **新手教程、设置与零版权例图** | 已完成 | `tutorial.rs` 算法合成 6 组无版权例图（含 EXIF/JPG+ARW/DNG/锐度对比）；`TutorialOverlay.tsx` 实现首次启动自动弹出、可随时跳过、在设置中重开的交互式聚光灯教程；新增 `SettingsModal.tsx`。 |

---

## 二、 架构与关键文件说明

### 1. 前端（`src/`）
- **`src/App.tsx`**：
  - 维护 `activePaths`、`activeProjectId`、`library`（`LibraryStore`）、筛选排序、`undoStack`/`redoStack`（最多 50 步撤销栈）。
  - 通过 `loadDirectories(dirPaths, isRecursive, projectId)` 调用后端 `scan_folders`，自动计算并刷新每个目录在 `library.history` 的 `total` / `reviewed` / `kept` 与时间戳。
  - 所有打标/打标签/备注修改统一经过 `persistChanges`，一方面**即时更新前端进度显示并防抖（280ms）写入 `library.json`**，另一方面防抖调用 `save_item_changes` 写入各目录 `.image_select.db` 及 `.xmp`。
- **`src/components/Sidebar.tsx`**：
  - 顶部包含可折叠的「项目」与「历史文件夹」区：支持内联新建项目、编辑项目名称与备注、为子文件夹/历史目录设置仅软件内可见的备注、选择目录或点击 `+ 当前` 快速加入项目。
  - 下方包含媒体类型筛选、审片状态筛选、标签筛选与预览缓存统计/清理入口。
- **`src/components/GridView.tsx` & `Filmstrip.tsx` & `MediaThumb.tsx`**：
  - 网格与胶片条均采用窗口可视区切片虚拟渲染；`MediaThumb` 使用 `IntersectionObserver`（`rootMargin: "320px"`）配合全局内存 URL 缓存去重请求 `get_thumbnail`。
- **`src/components/CompareView.tsx` & `InspectorPanel.tsx` & `ExtractModal.tsx`**：
  - 对比视图、EXIF + 直方图 + 批量操作右侧检查器、带 `extract-progress` 事件监听和中断按钮（`cancel_extract`）的提取弹窗。

### 2. 后端（`src-tauri/src/`）
- **`src-tauri/src/lib.rs`**：
  - **目录扫描与合并**：`scan_single_directory_sync` 与 `scan_folders_sync` 对路径规范化去重、配对 `JPG+RAW`、导入已存在的 `.xmp`（仅当 DB 尚无记录时）并同步 FTS5 索引。每条 `MediaItem` 携带所属 `root_dir`，使跨目录项目编辑能落盘到各自原目录。
  - **解码并发控制**：使用 `tokio::sync::Semaphore(4)` 限制并发 RAW 预览提取与缩略图生成，避免高像素图瞬间打满 CPU/内存。
  - **缩略图策略（`get_thumbnail`）**：
    - 图片（非 RAW）：优先调用 Windows Shell WIC `extract_shell_thumbnail`；失败且体积 `<= 180KB` 时直接返回原图路径，否则用 `image` 库解码并校正 EXIF 方向后压缩到 `420x420` JPEG。
    - RAW：优先扫描文件内嵌中等尺寸 JPEG（`80KB ~ 1.5MB`），回退至最大内嵌预览或 Shell 缩略图。
    - 视频：优先尝试 Windows Shell 缩略图，失败则无窗口调用 `ffmpeg` 抽取第 1 秒帧。
  - **Win32 原生对话框与剪贴板**：`pick_folder_win32` 使用 `CoCreateInstance(&FileOpenDialog)` + `FOS_PICKFOLDERS` 读取 UTF-16 `SIGDN_FILESYSPATH`；`copy_files_to_clipboard` 使用 `encode_ps_utf16le_base64` 传递 `-EncodedCommand`。
- **`src-tauri/src/db.rs`**：
  - 每个受审目录独立维护 `.image_select.db`，启用 `WAL` 与外键约束；若目录无 DB 记录但存在旧版 `.image_select_state.json`，会自动迁移状态/标签/描述。
  - FTS5 搜索（`search_fts`）先尝试 `MATCH` 前缀匹配，未命中时自动降级为 `LIKE '%query%'` 子串匹配以更好支持中文分词连续字符检索。
- **`src-tauri/src/library.rs`**：
  - 在 `app.path().app_data_dir()` 下读写 `library.json`，存储 `HistoryEntry`（路径、备注、总数、已审数、保留数、最后打开时间）和 `Project` 列表。
- **`src-tauri/src/tutorial.rs`**：
  - 在 `app_data_dir()/tutorial_samples` 下通过纯 Rust 算法像素合成 6 组完全无版权示例图（含 `JPG+ARW` 成对、`清晰 vs 手抖模糊` 对比、`竖构图`、`纯 .DNG RAW` 与 `色彩参考卡`），并内嵌标准的 Big-Endian TIFF/EXIF APP1 数据段，供新手教程与设置中一键练手使用。
- **`src-tauri/src/media.rs` & `src-tauri/src/xmp.rs`**：
  - 负责 `kamadak-exif` 元数据提取、EXIF Orientation 纠正、基于 320px 缩略图的 64-bin RGB/Luma 直方图计算、Windows GDI/Shell 位图抽取，以及 XMP XML 读写。

---

## 三、 本地数据存储位置总览

| 数据类型 | 实际落盘位置 | 备注 |
| :--- | :--- | :--- |
| 单目录审片状态/标签/描述 | `<目录>/.image_select.db` (+ `-wal`/`-shm`) | 与具体文件夹绑定，移动到其他电脑或重新打开可保留进度 |
| XMP 兼容伴随文件 | `<目录>/<主文件名>.xmp` | 仅当记录非默认待审、含标签/描述或原本已存在 `.xmp` 时写入 |
| 项目分组、历史目录与虚拟备注 | `%APPDATA%/com.imageselect.desktop/library.json` | 首次无记录时会从前端 `localStorage["image_select_recent_dirs"]` 迁移 |
| 网格缩略图与 RAW 预览缓存 | `%TEMP%/image_select_cache/` (`thumbs/`、`previews/`) | 可在侧边栏底部“清理缓存”随时清空 |

---

## 四、 交接必读：Windows 构建与环境踩坑记录

1. **PowerShell 下请使用 `npm.cmd`**：本机执行策略限制直接运行 `npm.ps1`，构建与脚本统一调用 `npm.cmd`（`tauri.conf.json` 内 `beforeDevCommand`/`beforeBuildCommand` 也已配置为 `npm.cmd`）。
2. **杀毒软件（如 Kaspersky）对特定 Rust 依赖构建脚本敏感**：
   - 本项目曾遇到 `rfd` 与 `rayon` 的 `build_script_build.exe` 被拦截问题，**请勿重新引入这两个 crate**。
   - 目录选择框已改用 `windows = "0.62"` (`Win32_UI_Shell`) 的 `IFileOpenDialog` 原生 COM 调用，不依赖额外二进制构建脚本。
3. **子进程黑框与中文编码规范**：
   - 任何新增的 Windows 子进程命令（如 `ffmpeg`）必须加上 `.creation_flags(0x08000000)`（`CREATE_NO_WINDOW`）。
   - **禁止**从 `powershell.exe` stdout 直接读取 ANSI/OEM 输出并用 `from_utf8_lossy` 解析中文路径；向 PowerShell 传含非 ASCII 文本的命令请统一采用 UTF-16LE `-EncodedCommand`。
4. **Release 打包前先关闭占用进程**：重新编译覆盖 `src-tauri/target/release/image-select.exe` 前，先执行 `Stop-Process -Name "image-select" -Force -ErrorAction SilentlyContinue`。

---

## 五、 自动化测试与后续可拓展点

### 现有后端测试（`src-tauri/src/lib.rs` `mod tests`）
- `test_multi_folder_scan_and_scoped_db`：验证多目录联合扫描去重、`root_dir` 归属隔离保存及 FTS5 检索。
- `test_tutorial_samples_generation`：验证 6 组无版权例图合成、`JPG+ARW` 自动成对、`.DNG` 内嵌预览提取及模拟 EXIF 读取。
- `test_chinese_path_full_pipeline`：验证含中文与空格的目录/文件全链路（扫描、SQLite/FTS5 中文搜索、XMP 读写、EXIF/WIC 缩略图、RAW 预览、中文输出目录提取、UTF-16LE Base64 命令编码及 Win32 COM `IFileOpenDialog` 初始化）。
- `test_real_dataset_pipeline`：如设置了环境变量 `IMAGE_SELECT_TEST_DATASET`，自动基准测试真机 JPG+ARW EXIF/WIC/直方图与 XMP 读写性能（未设置时自动跳过，不会报错）。

### 后续可继续演进的方向（已就绪 / 供评估）
- **macOS 适配状态**：源码层已补全 macOS 原生实现——`pick_folder` (`osascript` UTF-8 目录框)、`copy_files_to_clipboard` (`JXA NSPasteboard` 写入真实文件对象)、`reveal_in_explorer` (`open -R` 定位到访达 Finder)、`open_with_default_app` (`open`)、`extract_shell_thumbnail` (`sips` + `qlmanage` 缩略图)，以及 `tauri.windows.conf.json` 分平台构建配置与 `build_mac.sh` / `.github/workflows/build-macos.yml` 通用包脚本。因 Tauri v2 需链接 macOS 系统 Framework，正式 `.dmg`/`.app` 需在 Mac 本机或 GitHub `macos-latest` Runner 编译。
- **Linux 支持**：目前系统原生目录框与缩略图覆盖 Windows 与 macOS；若需支持 Linux，需补充对应 `#[cfg(target_os = "linux")]` 分支。
- **前端单元测试与 E2E**：目前仅有 `tsc` 静态检查与 Rust 集成测试，可补充 React 组件交互与状态流单测。
- **拖拽导出的系统级拖放增强**：目前支持向软件内拖入打开文件/文件夹，以及剪贴板 `Ctrl+C` 复制文件传给第三方软件；若需直接从网格向外拖拽文件到桌面或 Premiere，可接入 Tauri 桌面原生 Drag-out 插件能力。
- **复杂视频格式预览缓存**：对于 WebView2 原生 `<video>` 不支持的相机封装格式，目前提示并用系统播放器打开，后续可评估在预览前提供轻量代理转码选项。
