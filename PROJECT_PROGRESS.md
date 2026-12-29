# Image Select 项目进展与交接文档

本文档记录 `Image_Select` 当前已完成的功能模块、技术实现细节、持久化存储结构及 Windows 构建/调试注意事项，方便后续开发者快速接手迭代。

---

## 修复交付规则

每次完成一轮 Bug 修复并验证通过后，必须在打包或交付前递增一次补丁号。多项修复一起交付只升一次，同一轮重复构建不另升版本。以 `package.json` 的 `version` 为准。

1. 在项目根目录执行 `npm run version:patch -- "本轮修复摘要"`，写清实际修复内容。脚本同步版本并追加[修复版本记录](#修复版本记录)。
2. 执行 `npm run version:check`，确认前端、Tauri、Rust、锁文件和文档一致。用新版本重新构建，优先通过无窗口 MCP 验证。
3. 交付时报告版本和测试结果。发布目录、压缩包和更新说明使用同一版本号，保留历史交付物。Windows 便携包按 `ImageSelect_v<版本号>_Portable_Win64.zip` 命名。
4. Windows 项目根目录的快捷方式默认启动 `src-tauri\target\release\image-select.exe`。更新后核对快捷方式实际指向的程序版本。若旧程序被占用，保留正在运行的进程，提供新版入口并说明情况。
5. Windows 打 MSI 前核对发布目录中的 DLL。Tauri 会收录同目录的旧 `image_select_lib.dll`。本项目的单文件版本可把已通过无窗口测试的 EXE 复制到独立暂存目录的 `release` 子目录，将当前打包进程的 `CARGO_TARGET_DIR` 指向该暂存目录，再执行 `npm.cmd run tauri bundle -- --bundles msi --ci`。核对 MSI 的 ProductVersion、File 表和解出程序的 MCP 版本。Tauri 会为 MSI 写入特定的包类型标记，安装版与便携版的原始哈希可能不同。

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
| **离线客户选片** | 已完成 | `B` 导出带编号的 HTML 选片册或 JPEG 联系表，核对 TXT、CSV 与粘贴回单后选中或提取。`Tab` 演示支持多选范围、定时播放、循环、放大和标记。 |
| **组合筛选与逐轮优选** | 已完成 | `Ctrl+F` 在当前范围叠加保存的条件。`V` 在两张照片间滑动、叠加、查看差异或按轮优选，写入前核对主文件和配对 RAW。 |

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
| 选片册编号索引 | `%APPDATA%/com.imageselect.desktop/proofs/<册号>.json` | 只存主文件及配对 RAW 的版本键。用户指定 `IMAGE_SELECT_DATA_DIR` 时改用该目录的 `proofs` 子目录。保留索引和原片位置以备回单核对 |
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
4. **独立打包**。如果旧版正在运行，使用独立构建目录生成新版，在 `release_dist` 下按版本分别保存。

---

## 五、 自动化测试与后续可拓展点

### 客户选片与文件一致性

- `ProofDialog.tsx` 固定打开时的可见顺序，`proofs.ts` 先核对整个已打开图库的重名情况，再按当前范围筛选。编号依赖本机索引，文件名清单不依赖索引。仅接收 UTF-8 文本或粘贴内容。误匹配、重复、失效和筛选外均有提示。
- `proofs.rs` 按序生成方向校正的预览，`renderProof.ts` 将用户旋转、翻转、文字水印与联系表布局写入画布。HTML 最多 300 张，内嵌前的 JPEG 合计最多 48 MiB。联系表最多 1000 张，JPEG 合计最多 128 MiB。完成前取消不会发布文件。编号索引和输出均独占新建，重复册号不会覆盖原册。
- `media_version.rs` 分别比对主文件和配对 RAW 的版本键。版本键用于发现文件变动，不等同于全文件内容校验。精确查重和跨盘移动回读会比较完整内容。移动或提取前会核对配对关系，保存 XMP 前也会检查源文件。对已替换的文件须先复查，确认需要保留旧标记时才选「本次仅保存到数据库」。
- `tests/uiMatching.mjs` 覆盖两种主题、导出取消、文件导入、失效回单、播放间隔、循环和保存失败重试。`tests/proofDesktop.mjs` 另用真实隐藏窗口执行离线选片、回单下载、旋转缩放、两页联系表、原片提取和 XMP 验证。使用独立样片、独立 WebView2 配置目录和随机本机调试端口，不操作用户桌面实例。

Windows 已配置 Playwright 与 Chromium 时，可从项目根目录执行以下步骤。`tests/hidden-window.json` 仅用于调试验证，正式构建使用默认配置。

```powershell
npm.cmd run build
if ($LASTEXITCODE -ne 0) { throw "前端构建失败" }
npm.cmd run tauri build -- --debug --no-bundle --ci --config "$PWD/tests/hidden-window.json"
if ($LASTEXITCODE -ne 0) { throw "隐藏验证版构建失败" }
$qa = Join-Path $PWD "src-tauri/target/proof-qa"
New-Item -ItemType Directory -Force -Path $qa | Out-Null
Copy-Item -LiteralPath src-tauri/target/debug/image-select.exe -Destination "$qa/qa-test.exe"
node tests/proofDesktop.mjs "$qa/qa-test.exe"
```

默认使用 13 张合成图片和 1 份模拟配对 RAW。给最后一条命令追加 `--capacity` 可改测 300 张 HTML 上限和 25 页 JPEG 连续编号。测试最后只在临时目录等长替换模拟 RAW，验证软件拒绝按过期结果提取。

使用 `--sheet-capacity` 可独立验证联系表上限。脚本先打开 1001 张合成图片，检查两种格式的超限提示，再导入含 1000 个文件名的清单，导出并解码 34 页 JPEG，回传首尾编号、重复编号和越界编号，最后核对原片与 XMP。

### 本地查找与对比回归

- `src-tauri/src/matches.rs` 实现完整素材内容核对、预览相似度评分、独立任务取消和进度回传。桌面与 `find_media_matches` MCP 工具共用同一套计算。视觉分数用于排序，不用于判定文件完全相同。
- `src/components/MatchDialog.tsx` 配合 `src/utils/matches.ts` 记录查找范围和扫描会话。逐张对照时，参考图留在左侧，右图是唯一选中项。切换目录或筛选移除面板时，不把邻近照片补进对比组。
- 在项目根目录执行 `node --test tests/*.test.mjs`、`cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings`、`cargo test --manifest-path src-tauri/Cargo.toml --locked -- --test-threads=1`。测试时清除 `IMAGE_SELECT_TEST_DATASET`，临时目录和 `IMAGE_SELECT_DATA_DIR` 使用独立路径。
- 构建后执行 `node tests/mcpMatching.mjs src-tauri/target/release/image-select.exe`。脚本只用临时样片和独立库，检查应用版本、工具注册、中文路径、跨目录查重、相似度阈值、参数错误、原文件和 XMP 保留。测试脚本使用含 `node:zlib.crc32` 的现代 Node。
- 在有 Playwright 和 Chromium 的环境运行 `npm.cmd run build` 和 `node tests/uiMatching.mjs`。可通过 `PLAYWRIGHT_PATH` 指定 Playwright 的 `index.mjs`，通过 `MATCH_SCREEN_DIR` 保存截图。测试以隔离的 IPC 模拟数据操作构建后的前端，不连接桌面程序。

### 现有后端测试（`src-tauri/src/lib.rs` `mod tests`）
- `test_multi_folder_scan_and_scoped_db`：验证多目录联合扫描去重、`root_dir` 归属隔离保存及 FTS5 检索。
- `test_tutorial_samples_generation`：验证 6 组无版权例图合成、`JPG+ARW` 自动成对、`.DNG` 内嵌预览提取及模拟 EXIF 读取。
- `test_chinese_path_full_pipeline`：验证含中文与空格的目录/文件全链路（扫描、SQLite/FTS5 中文搜索、XMP 读写、EXIF/WIC 缩略图、RAW 预览、中文输出目录提取、UTF-16LE Base64 命令编码及 Win32 COM `IFileOpenDialog` 初始化）。
- `test_real_dataset_pipeline`：如设置了环境变量 `IMAGE_SELECT_TEST_DATASET`，自动基准测试真机 JPG+ARW EXIF/WIC/直方图与 XMP 读写性能（未设置时自动跳过，不会报错）。

### 后续可继续演进的方向（已就绪 / 供评估）
- **macOS 适配状态**：源码层已补全 macOS 原生实现——`pick_folder` (`osascript` UTF-8 目录框)、`copy_files_to_clipboard` (`JXA NSPasteboard` 写入真实文件对象)、`reveal_in_explorer` (`open -R` 定位到访达 Finder)、`open_with_default_app` (`open`)、`extract_shell_thumbnail` (`sips` + `qlmanage` 缩略图)，以及 `tauri.windows.conf.json` 分平台构建配置与 `build_mac.sh` / `.github/workflows/build-macos.yml` 通用包脚本。因 Tauri v2 需链接 macOS 系统 Framework，正式 `.dmg`/`.app` 需在 Mac 本机或 GitHub `macos-latest` Runner 编译。
- **Linux 支持**：目前系统原生目录框与缩略图覆盖 Windows 与 macOS；若需支持 Linux，需补充对应 `#[cfg(target_os = "linux")]` 分支。
- **前端单元测试与 E2E**：已有 TypeScript 静态检查、审片状态与保存逻辑测试、版本脚本测试，以及 Rust 和 MCP 集成测试。后续可补充 React 组件交互测试。
- **拖拽导出的系统级拖放增强**：目前支持向软件内拖入打开文件/文件夹，以及剪贴板 `Ctrl+C` 复制文件传给第三方软件；若需直接从网格向外拖拽文件到桌面或 Premiere，可接入 Tauri 桌面原生 Drag-out 插件能力。
- **复杂视频格式预览缓存**：对于 WebView2 原生 `<video>` 不支持的相机封装格式，目前提示并用系统播放器打开，后续可评估在预览前提供轻量代理转码选项。

### 筛选和优选的验证

- v0.1.5 发布复测发现等长快速覆写可能共用一个文件系统时间戳。现在对不超过 1 MiB 的素材读取全部内容，更大文件读取首中尾三个数据块。旧册号沿用旧索引的精度，较长的新版本键必须完整匹配。Windows 跨卷移动在回读至删除源文件之间保护两端写入，增量拷卡跳过大文件前会复查完整字节。

- `src/utils/smartFilters.ts` 统一侧栏、全文搜索与桌面 MCP 的范围判断，`image_select_smart_filters_v1` 在当前 WebView 本机存储中保存命名方案。数据异常时保持原记录，允许临时筛选。`captureTime.ts` 共用 EXIF 校验，显示和筛选保留拍摄地日期，时间排序计入时区和小数秒。
- `src/utils/duel.ts` 按选择的 A / B 重放分组，选区含视频时只取照片。参考图对照保持只读。`DuelView.tsx` 使用屏幕预览做差异合成，最后写入前复用 `verify_proof_selection` 和已有审片撤销栈。相邻图片自动补足只发生在原有并排对比视图。
- `tests/advanced.test.mjs` 检查无效规则、排序、配对、选区和轮空。`tests/uiMatching.mjs` 另测预览失败、分界线、缩放、禁止误写、方案持久化及保存期间查询。专用隐藏构建复制为 `qa-test.exe` 后，执行 `node tests/proofDesktop.mjs <隔离路径>/qa-test.exe --advanced`，用独立 WebView2 和同一临时目录的 `--mcp` 检查三种提交、撤销重做和 RAW 替换。`--capacity` 和 `--sheet-capacity` 分别检查选片册与联系表边界。

## 修复版本记录

### v0.1.5 · 2026-12-27

新增可保存的组合筛选、逐轮优选和滑动、叠加、差异对比。统一桌面与 MCP 的选区校验，修复跨时区日期分组、保存时的全文搜索漏项和预览失败时的误选风险。

### v0.1.4 · 2026-12-26

新增离线选片册、编号联系表、回单核对、选中项提取和客户幻灯片。修复配对 RAW 替换后仍可写入或提取、增量拷卡误跳过、跨盘移动回读及日期归档问题，保护客户演示中的本机路径，避免联系表被递归当成原片。

### v0.1.3 · 2026-12-25

新增本地精确查重、相似图检索、固定参考逐张对照、F1–F5 色标及 MCP 查找工具。修复交错机型连拍分组、锐度限前 80 张及越界评测、折叠反选和空选误标、对比组变更后误用旧选择、窄窗口控件重叠。

### v0.1.2 · 2026-12-21

修复 B1-B15 代码审查缺陷（MCP 参数校验/流限额/桥断连保护、回收与导出拷卡链接隔离、库与数据库防覆盖及并发冲突、XMP 扩展与多语言保留、切库/取消/AI 校验/批次去重/搜索刷新/导出目录快照）

### v0.1.1 · 2026-12-18

修复换卡后预览与拍摄参数未刷新、同名素材共用选片标记、分目录导出遗漏 XMP、拷卡续传重复编号和 AI 取消后仍自动应用等问题。软件设置新增版本显示，修复交付统一升版并在构建前校验。

### v0.1.0

初始版本。此前部分修复包沿用了这个版本号，历史文件保持原样。
