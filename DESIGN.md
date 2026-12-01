# Image_Select 审片与素材管理软件设计方案

## 一、 产品定位与核心目标

面向**图片 + 视频混拍**场景的本地极速审片与素材管理工具，结合开源项目优点进行整合设计：
- **架构与 `JPG+RAW` 配对**：参考 `gallery-culling`（Tauri v2 + Rust + React/TS）
- **RAW 内嵌预览秒开与视频混审**：参考 `CullSnap`
- **极简二元留弃与单独提取**：参考 `Elek`

核心解决三个痛点：
1. **图片与视频混审**：同一个审片流内无缝浏览照片与视频，无需在选片软件和剪辑软件之间反复切换。
2. **极速留弃与提取**：支持 `JPG + RAW` 成对合并管理，一键将“保留”素材单独提取到指定文件夹。
3. **标签与描述检索调用**：为图片/视频添加标签与自然语言描述，支持毫秒级检索与快速调用，并支持 XMP 元数据互通。

---

## 二、 推荐技术架构

推荐采用 **Tauri v2 (Rust + React/TypeScript)**（若希望快速原型开发且减少视频解码适配成本，可平滑替换为 **Python + PySide6**，底层数据模型保持一致）。

```text
+-----------------------------------------------------------------------+
|  UI 层 (React + TypeScript + Tailwind)                                |
|  [顶部] 文件夹选择 | 搜索框(标签/描述/文件名) | 过滤(图/视频/保留/去除) |
|  [中部] 主预览区 (图片缩放 / 视频播放器) + 右侧属性面板(标签/描述/EXIF) |
|  [底部] 虚拟滚动胶片条 (Filmstrip) / 网格视图切换                      |
+-----------------------------------+-----------------------------------+
                                    | Tauri IPC / Command
+-----------------------------------+-----------------------------------+
|  核心后端 (Rust)                                                       |
|  1. 扫描与配对引擎：合并同名 JPG+RAW，识别 MP4/MOV 等视频              |
|  2. 缩略图与预览引擎：提取 RAW 内嵌 JPEG + 视频首帧抽帧 (FFmpeg)       |
|  3. 索引与检索层：SQLite + FTS5 全文检索（标签、描述毫秒级搜索）       |
|  4. 提取与元数据引擎：多线程复制/移动保留文件 + 读写 XMP Sidecar       |
+-----------------------------------------------------------------------+
```

---

## 三、 核心功能模块设计

### 1. 媒体扫描与 `JPG + RAW` 配对
- **统一资产单元（MediaItem）**：扫描目录时按 `所在目录 + 主文件名` 自动合并：
  - `IMG_001.JPG` + `IMG_001.ARW`（或 `.CR2/.CR3/.NEF/.DNG/.RAF` 等）→ 合并为 **1 个审片单元**，角标显示 `JPG+RAW`。
  - 只有单 `RAW` 时 → 后端直接从文件头提取内嵌 JPEG 预览图，实现秒开预览。
  - `VID_003.MP4` / `.MOV` → 识别为 `Video`，后台调用 `FFmpeg` 抽取首帧作为缩略图。

### 2. 图片 + 视频混审工作流
- **三态标记**：`未审 (Pending)` / `保留 (Keep)` / `去除 (Reject)`。
- **零延迟切换**：浏览第 `N` 项时，后台静默预加载 `N+1, N+2, N-1` 的预览图；切到视频时自动加载播放器（支持 `Space` 播放/暂停、进度条拖动、倍速播放）。
- **键盘流快捷键**：
  - `P` / `1`：标记**保留**（可选开启自动跳下一张）
  - `X` / `2`：标记**去除**
  - `U` / `0`：重置为未审
  - `← / →`：切换上一项 / 下一项
  - `Z`：图片 100% 局部放大/还原切换
  - `T`：光标直接聚焦到右侧“快速打标签”输入框（**回车确认添加标签后，留在当前页面，不自动切换到下一张**，方便连续打多个标签或补充描述）

### 3. 标签、描述与 XMP 互通
- **标签（Tags）**：
  - 支持自由输入 + 历史标签自动补全 + 常用标签一键点击（如 `人像`、`空镜`、`特写`、`夕阳`、`素材可用`）。
  - 支持在网格视图框选多张图片/视频进行**批量打标**。
- **描述（Description）**：支持输入自然语言备注（例如：`女主回头笑，适合做视频开头 3 秒`）。
- **XMP 互通**：
  - 本地数据库记录的同时，支持读写标准 `.xmp` 伴随文件。
  - 将**标签**同步写入 `dc:subject`、**描述**写入 `dc:description`、**保留/去除状态**同步为 XMP 评级/旗标字段，实现与 Lightroom / Capture One / Adobe Bridge 等软件的无缝互通。

### 4. 快速检索与调用
- **复合搜索栏**：输入关键词即可实时匹配**文件名 + 标签 + 描述**。
- **多维过滤**：支持按「媒体类型（图片/视频/JPG+RAW）」×「审片状态（保留/去除/未审）」×「标签」组合筛选。
- **快速调用动作**：
  - **一键复制文件到剪贴板**：可直接 `Ctrl+V` 粘贴到剪辑软件、微信、PS 或任意文件夹。
  - **拖拽出软件**：支持直接从网格/胶片条将素材拖入 Premiere / 达芬奇 / PS。
  - **定位原文件**：右键一键在系统文件管理器中打开所在位置。

### 5. 安全提取到独立文件夹
- 审片阶段**绝不修改或删除原文件**，状态实时保存以支持断点续审。
- 点击「提取保留文件」打开导出面板：
  - **提取范围**：全部保留项 / 当前筛选结果（如仅提取 `保留 + 夕阳` 标签）。
  - **提取方式**：**复制**（默认，最安全）或 **移动**。
  - **JPG+RAW 处理**：成对一起提取 / 仅提取 JPG / 仅提取 RAW。
  - **目录结构**：平铺到一个文件夹 / 自动按 `JPG/`、`RAW/`、`Video/` 分类存放 / 保留原相对子目录结构。

---

## 四、 数据存储设计（SQLite + FTS5）

```sql
-- 1. 媒体资产主表（一个 JPG+RAW 对算一条记录）
CREATE TABLE media_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    dir_path TEXT NOT NULL,
    base_name TEXT NOT NULL,          -- 不含扩展名的主文件名
    media_type TEXT NOT NULL,         -- 'image' | 'video'
    jpg_path TEXT,                    -- JPG 路径（可为空）
    raw_path TEXT,                    -- RAW 路径（可为空）
    video_path TEXT,                  -- 视频路径（可为空）
    status TEXT DEFAULT 'pending',    -- 'pending' | 'keep' | 'reject'
    description TEXT DEFAULT '',      -- 文字描述/备注
    captured_at DATETIME,             -- EXIF 拍摄时间
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(dir_path, base_name)
);

-- 2. 标签表与多对多关联表
CREATE TABLE tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE NOT NULL,
    color TEXT                        -- 可选标签颜色
);

CREATE TABLE media_tags (
    media_id INTEGER REFERENCES media_items(id) ON DELETE CASCADE,
    tag_id INTEGER REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (media_id, tag_id)
);

-- 3. FTS5 全文检索虚拟表（实现标签+描述+文件名毫秒级模糊搜索）
CREATE VIRTUAL TABLE media_search USING fts5(
    media_id UNINDEXED,
    base_name,
    tags_text,
    description
);
```

---

## 五、 分阶段开发路线（MVP 优先）

| 阶段 | 目标 | 核心交付物 |
| :--- | :--- | :--- |
| **Phase 1：最小可用闭环** | 跑通选片与提取 | 文件夹扫描、`JPG+RAW` 配对、图片/视频混排预览、键盘打标（保留/去除）、一键复制保留项到新文件夹。 |
| **Phase 2：标签、XMP 与快速调用** | 解决素材沉淀与查找 | 右侧标签/描述面板（回车留在本页）、SQLite + FTS5 实时搜索、批量打标、XMP Sidecar 读写互通、一键复制文件到剪贴板。 |
| **Phase 3：专业体验增强** | 提升大规模使用爽感 | 网格视图 + 虚拟滚动（支持万张图）、RAW 内嵌图极速缓存、按标签分目录导出。 |
