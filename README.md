# Image Select — 极速本地审片与素材管理桌面端

基于 **Tauri v2 + Rust + React 19 + TypeScript + SQLite (FTS5)** 构建的本地**照片 + 视频混拍极速审片台**。在不修改、不破坏原始素材的前提下，支持高速筛选、JPG+RAW 自动配对、多文件夹项目合并审片、自动保存进度、XMP 互通与一键分类提取。

---

## 核心特性

### 1. 照片与视频混排，JPG + RAW 自动成对
- **自动识别格式**：
  - 图片：`jpg`、`jpeg`、`png`、`webp`、`bmp`、`tif`、`tiff`、`heic`
  - RAW：`arw`、`cr2`、`cr3`、`nef`、`dng`、`raf`、`orf`、`rw2`、`pef`、`srw`、`3fr`、`iiq`
  - 视频：`mp4`、`mov`、`mkv`、`avi`、`webm`、`m4v`、`mts`
- **智能成对合并**：同目录、同主文件名的 `JPG + RAW` 自动合并为 **1 个审片单元**（角标展示 `JPG+RAW`），审片标记、打标与提取同步生效。
- **高分辨率图与 RAW 秒开**：
  - Windows 环境下通过 Shell WIC（`IShellItemImageFactory`）高速解码 JPG 缩略图并自动校正 EXIF 旋转方向。
  - 纯 RAW 文件自动提取内部嵌出的 JPEG 预览并写入临时缓存，大图浏览时静默预读取相邻素材。
  - 浏览器无法硬解的视频编码（如 Sony XAVC S 等）会在播放器区域提供一键调用系统默认播放器查看。

### 2. 三大审片视图
- **网格相册 (`GridView`)**：虚拟滚动支持大规模图库流畅浏览；支持调节卡片大小（`136px ~ 260px`），支持 `Ctrl + 点击` 增减与 `Shift + 点击` 连续范围多选及批量标注。
- **大图精审 (`Single`)**：顶部保留快捷操作与底部虚拟滚动胶片条（`Filmstrip`，支持鼠标上下滚轮直接左右滚动胶片条、`Ctrl` / `Shift` 多选与批量 `保留 / 重置 / 去除`）；支持以鼠标为中心 `100% ~ 500%` 滚轮/双击缩放与拖拽平移。
- **并排对比 (`CompareView`)**：选中 2~4 项素材即可同步平移、同步 `1x ~ 5x` 缩放对比细节并独立标记留弃。

### 3. 「项目」管理与「历史文件夹」自动进度保存
- **自动保存审片进度**：每次打开文件夹或变更标记（保留 / 去除 / 待审），系统会自动将**已审数量 / 总数 / 保留数**保存至历史列表，点击侧边栏即可断点续审。
- **多文件夹「项目」合并审片**：支持新建项目并将多个独立拍摄目录加入同一项目，实现跨目录合并浏览、全局筛选检索与联合提取；也可随时点击项目下的单个目录独立审片。
- **虚拟备注（不改硬盘原目录名）**：支持为项目、项目下各目录、历史文件夹自定义显示备注，同时保留原目录名提示，**不会修改硬盘上的真实文件夹名称**。
- **全 Unicode / 中文路径兼容**：采用 Windows 原生 UTF-16 `IFileOpenDialog` 目录选择框及 UTF-16 剪贴板编码，支持包含中文、空格及特殊字符的目录与文件名。

### 4. 标签、描述、EXIF 直方图与 SQLite FTS5 秒搜
- **本地 SQLite + FTS5 检索**：每个已审目录自动生成 `.image_select.db`（WAL 模式），支持文件名、标签与自然语言描述毫秒级联合搜索。
- **XMP Sidecar 互通**：可选开启与 Adobe `.xmp` 伴随文件同步，自动读写 `xmp:Rating`（`5` 保留 / `-1` 去除 / `0` 未审）、`xmp:Label`、`dc:subject`（标签）及 `dc:description`（描述），方便与 Lightroom / Capture One / Bridge 互通。
- **右侧检查器**：展示相机型号、镜头、焦距、光圈、快门、ISO、拍摄时间、分辨率，以及 RGB + 亮度 64-bin 实时直方图；支持最多 50 步 `撤销 (Ctrl+Z)` / `重做 (Ctrl+Shift+Z)`。

### 5. 新手教程、内置无版权例图与设置中心
- **首次启动自动引导**：初次打开软件自动弹出手把手交互式教程（支持随时点击跳过或按 `Esc` 退出，后续启动不再打扰）。
- **零版权内置示例图库**：点击「载入例图并开始教学」会在本地由算法实时合成 6 组无版权例图（含 `JPG+ARW` 成对、`清晰 vs 手抖模糊` 对比组、竖构图、`纯RAW .DNG` 与色彩参考卡，并内嵌完整模拟 EXIF），一步步引导体验多选、标注、局部放大、并排对比与导出。
- **右上角设置面板 (`⚙`)**：随时重新打开新手教程、一键重置/载入示例图库，以及配置自动跳下一张、XMP 同步、子目录扫描、外观主题与清理缩略图缓存。

### 6. 安全提取与剪贴板调用
- **多维度提取弹窗 (`ExtractModal`)**：
  - 范围可选：全部已保留素材 / 当前筛选结果中的保留项 / 当前筛选全部结果
  - 方式可选：复制（默认推荐）或移动
  - 成对选项：JPG+RAW 成对全部提取 / 仅提取 JPG / 仅提取 RAW
  - 目录组织：平铺放入 / 按类型分类（`JPG` / `RAW` / `Video`） / 按主标签分目录 / 保留原文件夹相对结构（并自动携带 `.xmp` 文件）
- **一键复制实体文件**：`Ctrl+C` 或右键可直接将所选照片/视频文件写入系统剪贴板，在微信、Premiere、达芬奇、Photoshop 或任意文件夹中直接 `Ctrl+V` 粘贴。

---

## 键盘快捷键

| 功能分类 | 快捷键 | 说明 |
| :--- | :--- | :--- |
| **筛片与标记** | `P` / `1` | 标记当前（或多选）素材为**保留** |
| | `X` / `2` | 标记当前（或多选）素材为**去除** |
| | `U` / `0` | 重置为**待审核** |
| | `T` | 聚焦标签输入框（回车添加后留在本页） |
| | `Ctrl + Z` / `Ctrl + Shift + Z` | 撤销 / 重做操作 |
| **浏览与对比** | `←` / `→` | 切换上一张 / 下一张（底栏胶片条支持滚轮左右浏览） |
| | `G` | 在网格相册与大图精审间切换 |
| | `C` | 进入并排同步对比模式 |
| | `Z` / 双击 / 滚轮 | 以光标为中心放大或适应窗口 |
| | `Space` | 播放 / 暂停视频 |
| **多选与调用** | `Ctrl + 点击` | 增减多选（网格与胶片条通用） |
| | `Shift + 点击` | 连续范围多选 |
| | `Ctrl + A` / `Esc` | 全选当前筛选结果 / 取消多选或复位缩放 |
| | `Ctrl + C` | 复制选中文件到系统剪贴板 |
| | `?` | 打开快捷键速查弹窗 |

---

## 技术栈与项目结构

```text
Image_Select/
├── index.html                    # 深色首屏 Splash 与根挂载节点 (#161615)
├── package.json                  # 前端依赖与 Vite/Tauri 脚本
├── src/
│   ├── App.tsx                   # 主应用状态机、快捷键、多目录加载与进度自动保存
│   ├── types.ts                  # MediaItem / HistoryEntry / Project / LibraryStore 等类型定义
│   ├── index.css                 # 设计系统样式与暗黑/暖纸白双主题变量
│   ├── utils/
│   │   └── platform.ts           # 跨平台快捷键提示检测 (Ctrl / ⌘)
│   └── components/
│       ├── Sidebar.tsx           # 左侧边栏（项目管理、历史进度、类型/状态/标签筛选、缓存清理）
│       ├── GridView.tsx          # 虚拟滚动网格视图与卡片密度控制
│       ├── Filmstrip.tsx         # 大图底部虚拟滚动胶片条（支持滚轮左右滚动）
│       ├── CompareView.tsx       # 2~4 张同步平移缩放并排对比视图
│       ├── InspectorPanel.tsx    # 右侧 EXIF / 直方图 / 标签 / 描述 / 批量操作检查器
│       ├── MediaThumb.tsx        # 基于 IntersectionObserver 的缩略图懒加载与缓存组件
│       ├── ExtractModal.tsx      # 保留素材提取导出对话框与实时进度条
│       ├── ContextMenu.tsx       # 网格与胶片条右键菜单
│       ├── ShortcutsModal.tsx    # 快捷键速查弹窗
│       ├── SettingsModal.tsx     # 软件设置弹窗（教程重开、例图重置、工作流偏好）
│       ├── TutorialOverlay.tsx   # 可跳过聚光灯交互式新手引导组件
│       ├── SegmentedControl.tsx  # 分段切换控件
│       └── ToggleSwitch.tsx      # 开关控件
└── src-tauri/
    ├── Cargo.toml                # Rust 依赖 (tauri 2, rusqlite bundled, windows 0.62, kamadak-exif, image)
    ├── tauri.conf.json           # 窗口配置、暗黑背景色及 assetProtocol 作用域
    └── src/
        ├── main.rs               # Windows GUI 入口（release 下隐藏控制台黑框）
        ├── lib.rs                # 扫描配对、Win32 原生选框、缩略图/RAW 预览、提取与测试
        ├── db.rs                 # 每目录 SQLite WAL + FTS5 全文检索（含旧 JSON 迁移）
        ├── library.rs            # 全局项目库、历史进度与教程状态 JSON 持久化
        ├── media.rs              # EXIF 读取、方向校正、64-bin 直方图与 WIC Shell 缩略图
        ├── tutorial.rs           # 零版权算法例图合成与标准 EXIF 写入生成器
        └── xmp.rs                # Adobe XMP Sidecar 读写同步
```

---

## 本地开发与构建

### 环境要求
- **Node.js**（已测试通过 Vite 6 + TypeScript 5.6）
- **Rust 工具链**（`cargo` / `rustc`）
- （可选）系统 `PATH` 中包含 `ffmpeg`，用于部分 WIC 不支持的视频格式首帧抽帧

### 常用命令

#### Windows（PowerShell 中推荐使用 `npm.cmd`，Tauri 已通过 `tauri.windows.conf.json` 自动适配）

```powershell
# 安装前端依赖
npm.cmd install

# 启动开发模式（热更新）
npm.cmd run tauri dev

# 运行 Rust 后端单元与集成测试（Release 模式）
Set-Location src-tauri
cargo test --release -- --nocapture

# 构建可执行程序（产物位于 src-tauri/target/release/image-select.exe）
npm.cmd run tauri build -- --no-bundle
```

#### macOS（Apple Silicon M 系列 + Intel 通用包，需在 Mac 或 macOS CI 运行）

```bash
chmod +x build_mac.sh
./build_mac.sh
# 产物位于 src-tauri/target/universal-apple-darwin/release/bundle/dmg/
```

仓库同时提供 [build-macos.yml](.github/workflows/build-macos.yml)（GitHub Actions），推送至 GitHub 后可在 Actions 手动触发自动生成 Mac `.dmg` 与 `.app`。
