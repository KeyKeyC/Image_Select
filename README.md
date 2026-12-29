# Image Select — 极速本地审片与素材管理桌面端

当前版本 **v0.1.5** · [修复记录](./PROJECT_PROGRESS.md#修复版本记录) · [版本更新规则](#修复后的版本更新)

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

### 2. 三大审片视图与合焦辅助
- **网格相册 (`GridView`)**：虚拟滚动支持大规模图库流畅浏览；支持调节卡片大小（`136px ~ 260px`），支持 `Ctrl + 点击` 增减与 `Shift + 点击` 连续范围多选及批量标注。
- **大图精审 (`Single`)**：顶部保留快捷操作与底部虚拟滚动胶片条（`Filmstrip`，支持鼠标上下滚轮直接左右滚动胶片条、`Ctrl` / `Shift` 多选与批量 `保留 / 重置 / 去除`）；支持以鼠标为中心 `100% ~ 500%` 滚轮/双击缩放与拖拽平移、跟随鼠标 **1:1 悬停放大镜 (`L`)** 及右下角原生像素级 **1:1 焦点特写小窗 (`K`)**。
- **并排对比 (`CompareView`)**：选中 2~4 项素材或点击连拍卡片「对比」即可同步平移、同步 `1x ~ 5x` 缩放对比细节并独立标记留弃；支持 **Alt+拖拽 / 微调对齐** 单独平移微调手持连拍画面以精准对齐眼睛/主体。
- **连拍叠放与最佳锐度推荐**：自动识别拍摄间隔 `<= 2 秒` 的同机身连拍，支持折叠叠放、一键整组送入对比及纯本地梯度微反差 **最佳锐度 👑** 评选。
- **峰值对焦与曝光斑马纹 (`F` / `J` / `E`)**：大图与对比视图支持按 `F` 开关合焦检测（平滑 Sobel 峰值 + 原生 MakerNotes/EXIF 对焦点框）；按 `J` 开启高光过曝（红斜纹）/死黑欠曝（青斜纹）警示；按 `E` 循环 `+1 / +2 EV` 无损暗部提亮查验细节。
- **客户选片模式 (`Tab`)** 在黑色背景上展示当前筛选结果。多选两项及以上时仅展示这些素材。用 `←` / `→` 翻页，`P` 或 `1` 切换保留和待审，`Tab` 或 `Esc` 退出。保留标记会写入审片进度。界面隐藏本机路径，出现保存错误时，退出后可查看详情和重试。
- **幻灯片** 在客户模式按空格播放或暂停，可切换 2、3、5、8 秒间隔，默认 5 秒，可选循环。等照片加载完成后开始计时。手动翻页、标记、放大、切换窗口、图片加载失败或遇到视频时暂停。交互参考 [Gwenview 幻灯片](https://github.com/KDE/gwenview/blob/master/doc/index.docbook#L324-L353)。

#### 组合筛选与逐轮优选

1. 打开目录后，点击搜索框右侧的筛选图标，或按 `Ctrl+F`。先用「待审配对」「高星保留」「仅 RAW」或「缺标签或描述」试选，再按需添加条件。底部显示当前目录、侧栏和搜索范围内的匹配数及样片。点「应用筛选」后生效，同时退出「仅看连拍」。结果上方可重新编辑或单独清除。
2. 选择全部、任一或全部不满足。拍摄日期按相机记录的日历日比较，日期范围可用两条条件限定上下界。文件名可匹配主文件和伴随 RAW，文件大小按两者合计的 MiB 计算。每个方案最多 12 条条件，本机可保存 50 个方案。换目录后手动载入，方案只保存规则及其中填写的文字。交互参考 [Shotwell 保存搜索](https://shotwell-project.org/doc/html/search.html)。
3. 网格或胶片条多选至少两张照片，按 `V`，或点击「逐轮优选」。在并排对比中可直接使用当前候选。最多 10000 张，视频自动跳过，奇数张时每轮末张轮空。用 `←` / `→` 选择 A 或 B，用 `Backspace` 或 `Ctrl+Z` 撤回一步。退出时可放弃本次选择。参考 [Photo Culling Tool](https://github.com/lucafluri/photo_culling_tool) 的两两选片方式。
4. `1` 至 `4` 切换并排、滑动、叠加和差异。拖动分界线或用下方滑条查看细节。滑条有焦点时左右键调节数值。滚轮同步缩放，按住 `Alt` 拖动可对齐 B，`0` 复位。差异图按屏幕预览计算，越暗越接近，文件内容是否相同请用精确查重。固定参考图时只能预览。交互参考 [DiffLens](https://github.com/SohamTilekar/DiffLens) 和 [VGG Image Compare](https://github.com/ox-vgg/image-compare)。
5. 结束后可仅选中、只把优选标为保留，或二次确认后保留优选并将同组其他照片标为去除。提交前核对原文件和 RAW 配对。标记可整批撤销，不移动或删除原片。若标记后照片不再符合筛选，可清除条件查看。

以上功能在项目内独立实现，无需上传照片或安装新服务。

#### 本地查重与相似图

在网格点 **查重与相似图**，或按 `D`。默认使用当前筛选结果，多选后也可以选择「仅多选项」。一次处理一个审片单元，跨目录项目可一起查找。

- **精确查重** 会核对照片、视频的文件内容。不同名称也能匹配。成对照片与 RAW 必须分别逐字节相同，单独一张 JPG 不会与一组 JPG + RAW 合并。XMP 与软件内的审片状态不参与判定，请另行检查。
- **以图找相似** 以当前照片为参考，当前项是视频或不在范围内时，使用范围内第一张照片。按预览图的色彩、构图和宽高比排序，跳过视频。默认显示 90% 及以上的候选，可在 70% 至 100% 之间即时调节。分数只作选片参考，100% 也不代表文件字节相同。重新裁剪、旋转和 RAW 内嵌预览质量会影响结果。
- **使用结果**。可整组选中，或勾选 2 至 4 项送入并排对比。相似候选至少两张时，点「逐张对照」固定左侧参考图，按 `←` / `→` 更换右图，保留同步缩放与平移。此时标记快捷键只作用于右图。按 `D` 或 `Esc` 返回结果，`G` 回网格。
- 查找可取消，完全在本机完成。不会自动保留、去除或删除任何文件。无法读取、已改变或没有可用预览的素材会提示跳过。切换目录后请重新查找。

连拍按目录和相机型号分别分组，同型号的多台机身可能归在一起。锐度推荐对当前筛选内至少两张可见的连拍分批评测，可停止并继续。整组评分齐全后才显示最佳帧。

交互参考了 [digiKam 相似图视图](https://docs.digikam.org/en/left_sidebar/similarity_view.html)、[Geeqie 图片比对](https://www.geeqie.org/help/GuideReferenceSimilarityAlgorithms.html) 和 [darktable 色标快捷键](https://docs.darktable.org/usermanual/development/en/lighttable/overview/)。本项目使用现有 Rust 和 React 依赖独立实现。

#### 选片册与回单

在网格点 **选片册与回单** 或按 `B`。先确认导出范围，可选当前选中、筛选内已保留或当前筛选全部。折叠的连拍仍按组内照片计数。导出跳过视频，若包含标为去除的照片会提示。默认隐藏文件名，可加标题、文字水印、切换深浅底色或单独复制文件名。

1. **导出给客户**。离线选片册是一个可直接发送的 HTML 文件，内含长边最多 1280 像素的预览，最多 300 张。可设置客户勾选上限。用于微信发图或打印时，可改选宽 2160 像素的 JPEG 编号联系表，每页 12、20 或 30 张，最多 1000 张。文件较大时按提示分批导出。
2. **收集选择**。客户在支持 JavaScript 的浏览器中打开 HTML，点照片看大图，点编号或爱心选择。大图可用方向键、空格和 Esc。点「生成回单」复制结果或保存 TXT，关闭前把回单发给摄影师。离线页面不自动传回结果。若聊天软件拦截 HTML，可发 JPEG 联系表，请对方回复册号和选中的编号，如 `IS-A12B34C56D 0001, 0008`。
3. **核对原片**。在导出时使用的电脑和账户下打开原目录，按 `B`，点「导入回单」。粘贴回单或打开 UTF-8 TXT / 单列 CSV。也可直接输入文件名，支持空格、逗号分隔、带双引号的字段和「文件夹名/文件名」。纯数字文件名须带扩展名。命名方式不变的 JPG 可匹配只有 RAW 的原片。重名会提示，隐藏在筛选外的同名项也参与判断。
4. **选中或提取**。核对缩略图和保留、待审、去除计数。「选中匹配项」仅更改选择，「提取匹配项」先打开确认窗，默认复制。JPG 与配对 RAW 只算一个审片单元。导入本身不会改星级、标签、XMP 或删除原片。

本机只保存册号对应的文件版本索引。移动、更换原片或删除索引后，编号可能无法对应，请改用文件名核对。水印写入预览像素，预览仍可被另存，请留意共享范围。导出的 JPEG 联系表位于素材目录内时，递归扫描会略过符合本程序命名规则的页面，直接打开该联系表目录仍能查看。

参考 [MediaMosaic](https://github.com/DanielBrownAG/MediaMosaic) 的多页联系表、[Shotpik](https://github.com/homeassistantnerd/Shotpik-selfhost) 的限选及本地 RAW 匹配，以及 [Nextcloud Proofing Gallery](https://github.com/soerennb/nextcloud-proofing_gallery) 的客户选择与本地标记核对方式。使用现有 Rust、React 和浏览器绘图能力独立实现，生成和处理回单均可离线完成。

### 3. 「项目」管理与「历史文件夹」自动进度保存
- **自动保存审片进度**：每次打开文件夹或变更标记（保留 / 去除 / 待审），系统会自动将**已审数量 / 总数 / 保留数**保存至历史列表，点击侧边栏即可断点续审。
- **多文件夹「项目」合并审片**：支持新建项目并将多个独立拍摄目录加入同一项目，实现跨目录合并浏览、全局筛选检索与联合提取；也可随时点击项目下的单个目录独立审片。
- **虚拟备注（不改硬盘原目录名）**：支持为项目、项目下各目录、历史文件夹自定义显示备注，同时保留原目录名提示，**不会修改硬盘上的真实文件夹名称**。
- **全 Unicode / 中文路径兼容**：采用 Windows 原生 UTF-16 `IFileOpenDialog` 目录选择框及 UTF-16 剪贴板编码，支持包含中文、空格及特殊字符的目录与文件名。

### 4. 标签、描述、EXIF 直方图与 SQLite FTS5 秒搜
- **本地 SQLite + FTS5 检索**：每个已审目录自动生成 `.image_select.db`（WAL 模式），支持文件名、标签与自然语言描述毫秒级联合搜索。
- **XMP Sidecar 互通**：可选开启与 Adobe `.xmp` 伴随文件同步，自动读写 `xmp:Rating`（`1~5` 星 / `-1` 去除 / `0` 未审）、`xmp:Label`（红/黄/绿/蓝/紫 5 色标）、`dc:subject`（标签）、`dc:description`（描述）及拷卡时注入的摄影师/版权/主题，方便与 Lightroom / Capture One / Bridge 互通。
- **多维筛选与安全回收站**：侧边栏实时统计保留率并支持按 **星级、色标、机身、镜头/焦段、拍摄日期** 快速筛选；已去除或选中素材支持二次确认后成组安全移入 **系统回收站 / 废纸篓**（连同 `JPG + RAW + .xmp` 一并回收，绝不静默误删）。
- **右侧检查器**：展示相机型号、镜头、焦距、光圈、快门、ISO、拍摄时间、分辨率，以及**双主题自适应** RGB + 亮度 64-bin 实时直方图；支持照片与视频快速触发 AI 审片及最多 50 步 `撤销 (Ctrl+Z)` / `重做 (Ctrl+Shift+Z)`。

### 5. 新手教程、内置无版权例图与设置中心
- **首次启动自动引导**：初次打开软件自动弹出手把手交互式教程（支持随时点击跳过或按 `Esc` 退出，后续启动不再打扰）。
- **零版权内置示例图库**：点击「载入例图并开始教学」会在本地由算法实时合成 6 组无版权例图（含 `JPG+ARW` 成对、`清晰 vs 手抖模糊` 对比组、竖构图、`纯RAW .DNG` 与色彩参考卡，并内嵌完整模拟 EXIF），一步步引导体验多选、标注、局部放大、并排对比与导出。
- **右上角设置面板 (`⚙`)**：随时重新打开新手教程、一键重置/载入示例图库，以及配置自动跳下一张、XMP 同步、子目录扫描、**Apple 暗房双主题外观切换（纯净浅灰 / 深炭暗黑）**与清理缩略图缓存。

### 6. 一键拷卡、安全提取与剪贴板调用
- **一键拷卡导入 (`IngestModal`)**：自动识别 SD / CFexpress 等可移动相机存储卡并展示容量与 `DCIM` 状态，支持增量续传、原子临时文件写入、写入后回读校验、双盘热备、按日期/项目/拍摄日/素材类型自动归档、**成对 JPG+RAW+XMP 同步按模板重命名（`YYYYMMDD_项目_序号`）**、自动注入 **XMP 摄影师/版权/图集署名**、安全弹出存储卡以及拷完自动打开审片。
- **多维度提取弹窗 (`ExtractModal`)**：
  - 可提取全部已保留素材、筛选内保留项、当前筛选全部结果或仅当前选中项。多选后默认提取选中项。
  - 每次打开默认复制。选移动时请确认目标目录和范围。跨盘移动会在删除源文件前逐字节回读核对。
  - 支持 JPG + RAW 成对提取、仅 JPG 或仅 RAW。照片格式选项不排除视频，界面会显示跳过的项目数。
  - 目录组织：平铺放入 / 按类型分类（`JPG` / `RAW` / `Video`） / 按主标签分目录 / 保留原文件夹相对结构（并自动携带 `.xmp` 文件）
- **一键复制实体文件**：`Ctrl+C` 或右键可直接将所选照片/视频文件写入系统剪贴板，在微信、Premiere、达芬奇、Photoshop 或任意文件夹中直接 `Ctrl+V` 粘贴。

### 7. AI 视觉大模型智能审片与视频打标（可选联网 / 本地 Ollama 离线）
- **多协议统一适配 (`ai.rs`)**：纯 Rust 异步客户端同时支持 **OpenAI 兼容接口**（硅基流动 / 阿里云百炼 / 火山方舟 / 智谱 GLM-4V / OpenAI / 自定义端点）、**Google Gemini 原生协议** 与 **Ollama 本地视觉模型**，不修改原图且默认关闭、绝不自动删除或移入回收站。
- **AI 视频抽帧审片与 Gemini 原生低清直传 (`video_ai.rs`)**：
  - **全模型多帧均匀抽帧**：支持为视频抽取 `2 / 4 / 6 / 8 / 10` 帧关键画面，兼容 OpenAI 兼容、Ollama 与 Gemini 接口；优先使用系统 `ffmpeg`，无 `ffmpeg` 时在 Windows 端自动使用原生 **Media Foundation** 解码抽帧，或提取封面帧兜底。
  - **Gemini 原生压缩直传省流**：使用 Gemini 协议时支持自动/强制直传低分辨率 H.264 2fps 代理（可选 **`360p` / `480p` / `720p`**）并配置 `mediaResolution`（`LOW` / `MEDIUM` / `HIGH`）大幅节省视频 Token；较大片段自动通过 **Gemini Files API 断点上传 → 轮询就绪 → 完成后自动 `DELETE` 云端文件**。
- **可控打标数量与 Word/TXT/自然语言范围导入**：支持设置每项标签上限（`1~15`，工作台预设 `3 / 5 / 8 / 10 / 12`），支持 **「自由打标 / 优先采用范围 / 严格仅从范围选择」** 三种约束；词库可通过 **「导入 Word (`.docx`) / TXT」**（亦支持 `.md` / `.csv`）导入或直接填写自然语言规则。
- **Gemini 模型选型与实时预算参考 (`aiCost.ts`)**：内置 Gemini 视觉模型预设及官方参考单价，自动探测所选视频时长，实时估算批次总 Token、参考花费（USD / 约合 RMB）以及低清降维节省量。
- **批量初筛与双应用模式**：支持连通性测试、图片分辨率（`768 / 1024 / 1536 px`）与批次上限控制、实时进度与中途取消；提供**「仅生成建议（安全预览）」**（单张/一键采纳）与**「自动写入星级/标签/状态」**，所有写入均支持 `Ctrl+Z` 撤销并同步 `.xmp`。
- **AI 连拍优选与检查器联动**：并排对比支持**「AI 优选」**结合局部锐度与视觉评估标出最佳抓拍；检查器同时支持单张照片、单段视频（**「AI 视频审片」**）与混选多素材一键启动 AI 审片。

### 8. MCP（Model Context Protocol）Agent 操控与无头/联动双模 (`mcp.rs`)
- **单文件 `--mcp` 无头服务**：以 `image-select --mcp` 启动时自动作为标准 **MCP `stdio` JSON-RPC 2.0** 服务端运行（不弹出桌面窗口），即使桌面端未打开，外部 AI Agent（Antigravity、Claude Code、Cursor 等）也可直接扫描图库、搜索 FTS5 索引、分析局部锐度、获取照片或视频多关键帧多模态预览、打标写 `.xmp` 及预演/提取成对素材。
- **桌面端实时 UI 控制桥**：当桌面窗口已打开时，后端自动在仅限本机的 `127.0.0.1` 随机端口开启 Bearer Token 鉴权控制桥（连接信息写入应用数据目录下的 `mcp_bridge.json`）；Agent 可实时遥控桌面端打开目录/项目、切换视图与筛选条件，并在写入选片标记时原子压入 `Ctrl+Z` 撤销栈。
- **15 个工具与安全护栏**。支持目录与项目扫描、精确查重、相似图检索、FTS5 搜索、EXIF 与直方图、看图与视频关键帧、局部锐度排序、审片打标、词库导入、`dry_run` 提取和桌面撤销。库摘要会剥离 `ai_config.api_key`，不提供移入回收站或删除文件的工具。

---

## 键盘快捷键

| 功能分类 | 快捷键 | 说明 |
| :--- | :--- | :--- |
| **筛片与标记** | `P` / `1` | 标记当前（或多选）素材为**保留** |
| | `X` / `2` | 标记当前（或多选）素材为**去除** |
| | `U` / `0` | 重置为**待审核** |
| | `Shift + 1~5` / `0` | 设置 **1~5 星**评级（`Shift+0` 清零） |
| | `F1` 至 `F5` | 红、黄、绿、蓝、紫。单项或多选统一设置，重复同色清除。支持撤销和重做 |
| | `D` | 打开查重与相似图，或从对比页返回查找结果 |
| | `B` | 打开选片册、编号联系表与回单核对 |
| | `Ctrl + F` | 多条件筛选、保存和载入方案 |
| | `V` | 双图对比与多选逐轮优选 |
| | `1–4` / `0` | 优选窗口切换对比方式 / 复位 |
| | `←` / `→` / `Backspace` | 选择 A / B / 撤回上一次选择 |
| | `T` | 聚焦标签输入框（回车添加后留在本页） |
| | `Ctrl + Z` / `Ctrl + Shift + Z` | 撤销 / 重做操作 |
| **浏览与对比** | `←` / `→` / `↑` / `↓` / `Enter` | 网格方向键、大图上下翻页、`Enter` 进入大图 |
| | `G` / `C` / `Tab` | 切换网格大图 (`G`)、并排对比 (`C`)、客户选片 (`Tab`) |
| | `Z` / `L` / `K` | 光标缩放 (`Z`)、悬停放大镜 (`L`)、1:1 焦点特写 (`K`) |
| | `F` / `J` / `E` | 合焦辅助 (`F`)、过曝斑马纹 (`J`)、暗部提亮 (`E`) |
| | `Alt + 拖拽` | 并排对比模式下独立微调单张构图对齐 |
| | `Space` | 播放 / 暂停视频，客户模式下播放 / 暂停照片幻灯片 |
| **多选与调用** | `Ctrl + 点击` | 增减多选（网格与胶片条通用） |
| | `Shift + 点击` | 连续范围多选 |
| | `Ctrl + A` / `Esc` | 全选当前筛选结果 / 取消多选或复位缩放 |
| | `Ctrl + C` | 复制选中文件到系统剪贴板 |
| | `?` | 打开快捷键速查弹窗 |

---

## MCP 使用指南（外部 Agent 接入与操控）

Image Select 内置标准 **Model Context Protocol (`stdio` JSON-RPC 2.0，协议版本 `2024-11-05`)** 服务端，无需额外安装 Node/Python 桥接脚本，主程序本身加上 `--mcp` 参数即可作为 MCP Server 被任意兼容客户端调用。

### 1. 在 MCP 客户端中配置接入

将下面配置添加到 **Antigravity / Claude Code / Cursor / Claude Desktop** 等客户端的 MCP 配置文件中（按你的实际系统与安装方式三选一填写 `command` 路径）：

**Windows 安装版（`.msi` 默认安装路径）：**

```json
{
  "mcpServers": {
    "image-select": {
      "command": "C:\\Program Files\\Image Select\\image-select.exe",
      "args": ["--mcp"]
    }
  }
}
```

**Windows 便携版（将路径替换为便携包解压后的实际位置）：**

```json
{
  "mcpServers": {
    "image-select": {
      "command": "D:\\Tools\\ImageSelect_Portable\\image-select.exe",
      "args": ["--mcp"]
    }
  }
}
```

**macOS（从源码或 `.dmg` 构建安装后的内部可执行文件）：**

```json
{
  "mcpServers": {
    "image-select": {
      "command": "/Applications/Image Select.app/Contents/MacOS/image-select",
      "args": ["--mcp"]
    }
  }
}
```

> **提示**：也可以用环境变量 `IMAGE_SELECT_DATA_DIR` 指定独立的数据目录（存放 `library.json` 与桥接文件），方便自动化测试隔离。

---

### 2. 两种工作模式：无头后台 vs 桌面端实时联动

| 模式 | 触发条件 | 工作方式与特点 |
| :--- | :--- | :--- |
| **无头后台模式（Headless）** | 仅 Agent 启动 `--mcp`，桌面端窗口**未运行** | **不弹出任何窗口**，直接在后台扫描目录、分析锐度、生成预览图、搜索与写入 `.image_select.db` + `.xmp`。 |
| **桌面端联动模式（Live UI Bridge）** | 你手动**打开了 Image Select 桌面窗口**，同时让 Agent 操作 | 桌面端启动时自动监听 `127.0.0.1:<随机端口>` 并写入带随机 Bearer Token 的 `mcp_bridge.json`；`open_folder` / `open_project` / `set_ui_view` / `search_media(apply_to_ui: true)` / `update_media_cull` / `undo_last_ui_action` 会**实时刷新桌面画面，并压入桌面端 `Ctrl+Z` 撤销栈**。 |

#### 无窗口回归测试

在项目根目录执行 `cargo test --manifest-path src-tauri/Cargo.toml --locked --test mcp_stdio`。测试自动创建临时样片和独立项目库，通过 `--mcp` 启动程序，验证重启换卡后的预览、打标、XMP 和搜索。它不会连接正在使用的桌面窗口。

如需单独运行隔离测试，可为 MCP 子进程设置独立的 `IMAGE_SELECT_DATA_DIR`，用 `get_app_state` 确认 `live_ui.connected` 为 `false`。素材目录仍由工具参数决定，扫描和打标会在指定目录写入索引或 XMP，请使用样片副本。

---

### 3. 可调用的 15 个 MCP 工具一览

| 工具名 | 作用与核心参数 |
| :--- | :--- |
| `get_app_state` | 检测桌面端控制桥是否在线，并读取当前打开的目录/项目、`view_mode`、当前选中素材与筛选条件 |
| `list_library` | 列出已保存的多文件夹项目、历史文件夹及非涉密 AI 就绪状态（**自动剥离 `ai_config.api_key`**） |
| `open_folder` | 在桌面端打开指定目录 `dir_path`（可选 `recursive`、`focus_file`）；桌面未开时自动转为无头扫描 |
| `open_project` | 按 `project_id` 或项目 `name` 打开多文件夹项目；桌面未开时转为无头合并扫描 |
| `scan_media` | 分页列出目录下素材（含成对 `JPG+RAW` 与视频），支持按 `status` / `media_type` / `tag` 过滤与 `offset`/`limit` 分页 |
| `search_media` | 基于 SQLite FTS5 搜索文件名、标签与自然语言描述；传入 `apply_to_ui: true` 可同步在桌面端过滤显示 |
| `set_ui_view` | 遥控运行中的桌面窗口：切换 `grid` / `single` / `compare` 视图、聚焦 `active_id`、批量选中 `selected_ids`、设置筛选或开关合焦辅助 (`focus_assist`) / 过曝斑马纹 (`exposure_clipping`) |
| `get_media_details` | 读取详细 EXIF（机身/镜头/焦距/光圈/快门/ISO/分辨率）、64-bin RGB 直方图统计、对焦点框及视频分辨率/时长 |
| `get_media_preview` | **多模态直接看图/看视频**：将照片或视频（均匀抽取 `frame_count: 2~8` 帧关键画面）缩放编码为 JPEG Base64 MCP 图像块返回，支持直接视觉识别，不依赖软件内置 AI Key |
| `analyze_sharpness` | 对候选照片批量计算局部微反差锐度得分与对焦热点区域，按从清晰到模糊排序 |
| `find_media_matches` | 要求显式指定 `dir_path`，`recursive` 默认关闭，单次最多 5000 项。`mode` 默认为 `exact`，选 `similar` 需提供同一范围内的 `reference_id`，可传整数 `minimum`（70 至 100，默认 90）。返回 `groups`、`checked`、`skipped` 和最多 5 条 `errors`。相似组首项为参考图，其余按分数递减。扫描可更新索引与预览缓存，不写审片标记 |
| `update_media_cull` | 修改素材 `status`（`keep`/`reject`/`pending`）、`rating`（`0~5`）、`color_label`（红/黄/绿/蓝/紫）、`tags` / `add_tags` / `remove_tags` 与 `description`，自动写库并按 `sync_xmp` 同步 `.xmp`（桌面在线时走撤销栈） |
| `import_tag_scope` | 解析本地 `.docx` / `.txt` / `.md` / `.csv` 词库文档作为规范化打标范围参考 |
| `extract_kept_files` | 将已保留素材（或指定 `item_ids`）按成对策略（`both`/`jpg_only`/`raw_only`）和目录结构（`flat`/`by_type`/`by_tag`/`preserve_rel`）复制或移动至 `target_dir`；**支持 `dry_run: true` 先预览数量** |
| `undo_last_ui_action` | 在桌面端打开时触发撤销或重做（`direction`: `undo` / `redo`） |

---

### 4. 常见对话用法示例

接好 MCP 后，您可以直接对 AI Agent 这样下达指令：

- **全自动无头初筛（不开窗口）**：
  > 「调用 `image-select` 扫描 `D:\Photos\2026-活动`，先按 `analyze_sharpness` 对每组连拍算锐度，并用 `get_media_preview` 查看候选照片画面；把清晰的标为 `keep` + 5 星 + 标签 `清晰人像`，模糊或闭眼的标为 `reject` 并同步 `.xmp`。」
- **桌面端边看边控（打开软件窗口时）**：
  > 「把 Image Select 桌面窗口切换到 `D:\Photos\旅拍`，只筛选 5 星保留项并切到 `compare` 并排对比模式；如果刚才那批打标有误，帮我撤销上一步。」
- **多模态视频审片与安全导出**：
  > 「帮我看下这个文件夹里所有视频的关键帧预览（抽 6 帧），挑出构图稳定的标为保留并打上场景标签，然后先用 `dry_run` 预演统计要导出到 `D:\Selected` 的 `JPG+RAW` 文件数，我确认后再实际复制导出。」

> **安全边界**：出于防误删保护，MCP **刻意不提供**移入系统回收站或删除原文件的工具；Agent 最多将素材标记为 `reject`，不会静默删除硬盘中的原始照片或视频。

---

## 技术栈与项目结构

```text
Image_Select/
├── index.html                    # 暗黑/浅色主题同步首屏 Splash (#0b0b0d / #f5f5f7) 与根挂载节点
├── package.json                  # 前端依赖与 Vite/Tauri 脚本
├── src/
│   ├── main.tsx                  # 应用入口与 Apple/Claude 离线可变字体挂载 (Inter / Newsreader / JetBrains Mono)
│   ├── App.tsx                   # 主应用状态机、快捷键、多目录加载、进度自动保存与 MCP UI 控制响应
│   ├── types.ts                  # MediaItem / HistoryEntry / Project / LibraryStore 等类型定义
│   ├── index.css                 # 方案 A 苹果暗房双主题配色系统、CDS v5 角色语义与自适应直方图变量
│   ├── utils/
│   │   ├── aiCost.ts             # Gemini 视觉模型选型表与实时 Token / 费用估算引擎
│   │   └── platform.ts           # 跨平台快捷键提示检测 (Ctrl / ⌘)
│   └── components/
│       ├── Sidebar.tsx           # 左侧边栏（项目管理、历史进度、类型/状态/标签筛选、缓存清理）
│       ├── GridView.tsx          # 虚拟滚动网格视图与卡片密度控制
│       ├── Filmstrip.tsx         # 大图底部虚拟滚动胶片条（支持滚轮左右滚动）
│       ├── FocusImageStage.tsx   # 大图/对比画布峰值对焦与 AF 对焦点叠加层
│       ├── IngestModal.tsx       # 一键拷卡弹窗（自动识卡、增量续传、双盘热备）
│       ├── CompareView.tsx       # 2~4 张同步平移缩放并排对比视图
│       ├── InspectorPanel.tsx    # 右侧 EXIF / 直方图 / 标签 / 描述 / 批量操作检查器
│       ├── MediaThumb.tsx        # 基于 IntersectionObserver 的缩略图懒加载与缓存组件
│       ├── AiAssistantModal.tsx  # AI 视觉审片工作台与多模型接口配置弹窗
│       ├── ExtractModal.tsx      # 保留素材提取导出对话框与实时进度条
│       ├── ContextMenu.tsx       # 网格与胶片条右键菜单
│       ├── ShortcutsModal.tsx    # 快捷键速查弹窗
│       ├── SettingsModal.tsx     # 软件设置弹窗（教程重开、例图重置、工作流偏好）
│       ├── TutorialOverlay.tsx   # 可跳过聚光灯交互式新手引导组件
│       ├── SegmentedControl.tsx  # 分段切换控件
│       ├── ToggleSwitch.tsx      # 开关控件
│       ├── CdsButton.tsx         # CDS v5/v18 标准化按钮原语（Clay/Primary/Accent 三角色隔离 + 15 阶弹簧按压）
│       └── CdsDialog.tsx         # CDS 标准化模态对话框容器（平滑进出与滚动渐变）
└── src-tauri/
    ├── Cargo.toml                # Rust 依赖 (tauri 2, rusqlite bundled, reqwest 0.12, zip 2, windows 0.62 MediaFoundation, image)
    ├── tauri.conf.json           # 窗口配置、暗黑背景色及 assetProtocol 作用域
    └── src/
        ├── main.rs               # Windows GUI / `--mcp` 无头服务入口（release 下隐藏控制台黑框）
        ├── lib.rs                # 扫描配对、Win32/macOS 原生文件/目录选框、缩略图/RAW 预览、提取与测试
        ├── mcp.rs                # MCP stdio JSON-RPC 2.0 服务端与 127.0.0.1 Bearer 鉴权 UI 控制桥
        ├── ai.rs                 # 多协议 AI 视觉审片引擎（OpenAI 兼容 / Gemini Files API 原生视频 / Ollama）
        ├── video_ai.rs           # Word (.docx) / TXT 标签范围解析、MP4 时长探测、ffmpeg / Windows MF 抽帧与低清代理转码
        ├── db.rs                 # 每目录 SQLite WAL + FTS5 全文检索（含旧 JSON 迁移）
        ├── focus.rs              # 多品牌 MakerNotes/EXIF 对焦点解析与峰值梯度图计算
        ├── ingest.rs             # 存储卡识别、增量原子拷卡、回读校验与安全弹出
        ├── library.rs            # 全局项目库、历史进度、拷卡预设与教程状态 JSON 持久化
        ├── media.rs              # EXIF 读取、方向校正、64-bin 直方图与 WIC Shell 缩略图
        ├── tutorial.rs           # 零版权算法例图合成与标准 EXIF 写入生成器
        └── xmp.rs                # Adobe XMP Sidecar 读写同步
```

---

## 本地开发与构建

### 环境要求
- **Node.js**（已测试通过 Vite 6 + TypeScript 5.6）
- **Rust 工具链**（`cargo` / `rustc`）
- （可选）系统 `PATH` 中包含 `ffmpeg`（Mac 端建议 `brew install ffmpeg`），用于高规格 10-bit 视频（如 Sony XAVC S）的完整多帧抽帧与 Gemini 低清 proxy 转码；未安装时 Windows 端仍可通过内置 Media Foundation 处理标准 MP4/MOV。

### 修复后的版本更新

**每完成一轮修复并通过验证，交付前将补丁号加一。** 同一轮可包含多个修复，重试构建或重复测试沿用本轮版本。下一轮修复必须使用新版本号。

在项目根目录运行 `npm run version:patch -- "本轮修复摘要"`，把引号中的文字换成本轮实际改动。命令会同步前端、Tauri、Rust、两份锁文件和项目文档，并在[修复版本记录](./PROJECT_PROGRESS.md#修复版本记录)顶部写入日期和摘要。Windows PowerShell 可使用 `npm.cmd`。

运行 `npm run version:check` 可单独检查版本一致性。`npm run build` 会先执行这项检查。交付时核对软件设置、MCP 初始化响应中的 `serverInfo.version`、程序文件属性和发布包名称。旧版归档保留原号。

### 常用命令

#### Windows（PowerShell 中推荐使用 `npm.cmd`，Tauri 已通过 `tauri.windows.conf.json` 自动适配）

```powershell
# 安装前端依赖
npm.cmd install

# 启动开发模式（热更新）
npm.cmd run tauri dev

# 运行 Rust 后端单元与集成测试（Release 模式）
cargo test --manifest-path src-tauri/Cargo.toml --release --locked -- --nocapture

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
