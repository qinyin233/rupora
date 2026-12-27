<p align="center">
  <img src="assets/icons/128x128.png" width="96" height="96" alt="RUPORA icon">
</p>

<h1 align="center">RUPORA</h1>

<p align="center">
  <strong>原生 Rust Markdown 编辑器，专注单画布所见即所得写作。</strong>
  <br>
  Native window · Native layout · Native rendering · No WebView
</p>

<p align="center">
  <a href="https://github.com/qinyin233/rupora/actions/workflows/native-ci.yml"><img src="https://github.com/qinyin233/rupora/actions/workflows/native-ci.yml/badge.svg" alt="Native Rust CI"></a>
  <a href="https://github.com/qinyin233/rupora/releases"><img src="https://img.shields.io/badge/version-2.0.0--alpha.4-f59e0b" alt="Version 2.0.0-alpha.4"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.92%2B-000000?logo=rust" alt="Rust 1.92 or newer"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2563eb" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#为什么选择-rupora">核心能力</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#原生架构">原生架构</a> ·
  <a href="#参与开发">参与开发</a> ·
  <a href="docs/ROADMAP.md">路线图</a>
</p>

> [!IMPORTANT]
> RUPORA 2 当前处于 `2.0.0-alpha.4` 阶段。可从 [Releases](https://github.com/qinyin233/rupora/releases)
> 下载 Windows、macOS 和 Linux 预发布安装包；使用前请保留重要文档的独立备份。

![左侧文稿架、顶部格式工具、中央正文、右侧大纲和底部视图切换](docs/editor-workspace.png)

*开发版写作视图，使用 egui 离屏渲染。已发布的 alpha.4 仍使用旧界面。另见[深色主题](docs/editor-dark.png)和[界面验证记录](docs/FRONTEND-QA.md)。*

## 为什么选择 RUPORA

RUPORA 使用原生 Rust 处理窗口、输入、Markdown 编辑、布局、渲染、文档生命周期和导出。

| | |
|---|---|
| **写作就是排版** | 默认使用单画布 WYSIWYG。标题、列表、引用、任务、行内代码和其他格式直接呈现最终视觉效果，不需要在源码与预览之间来回对照。 |
| **从输入到渲染都原生** | 基于 `eframe` / `egui` 和 RUPORA 自己的视觉投影、布局与命中系统；默认构建不需要 Node.js、Vue、Vditor、Tauri 或 WebView。 |
| **把文档安全放在首位** | 保留原文件编码与换行风格，提供原子保存、文件锁、外部修改三方合并、崩溃恢复和会话恢复。 |
| **面向真实桌面工作流** | 多标签、工作区、目录树、大纲、查找替换、HTML/PDF 导出、系统打印、深浅主题和跨平台安装包流水线。 |

## 功能概览

### 专注写作

- 默认使用单画布所见即所得编辑，底栏切换写作、源码、分栏与阅读
- 源码与分栏左侧以不同颜色标出标题、强调、链接、引用、任务和代码，保留所有 Markdown 符号。页边距能容纳行号时显示原文行号，编辑时突出光标所在行
- 写作模式首次打开文稿时，光标从首个可编辑位置开始。例如打开 `# 雨后` 后输入「山」，原文会变成 `# 山雨后`。已记录的位置和明确跳转优先
- 顶栏可直接设置标题、粗体、斜体、删除线、链接、引用和行内代码
- 选中单行文字或把光标放进已有链接，点击顶栏的链接图标或按 `Ctrl/Cmd + Shift + K`。可编辑地址、显示文字和说明，或移除链接并保留原来的文字。`Ctrl/Cmd + K` 仍可快速插入链接语法
- 链接窗口里的「本篇标题」支持按标题或锚点搜索。「工作区文稿」按文件名或目录搜索，自动填写相对路径。未命名文稿以工作区根目录为基准。方向键选择，Enter 填入，再按一次 Enter 应用。Esc 返回或取消
- 链接窗口处理单行的行内链接，支持网址、`mailto:`、相对路径和标题锚点。引用式链接、自动链接、图片链接及超过 32 KiB 的链接请在源码中编辑
- CommonMark 与 GFM 常用语法：标题、强调、删除线、链接、列表、任务、引用和代码
- GFM 表格、脚注、交叉引用、front matter、标题 ID 与自动目录
- 原生数学公式、Mermaid 图表、语法着色代码块和可视化表格编辑
- 写作时，单击即可在原位编辑单元格。Tab 切换到下一格，Enter 移到下一行，按住 Shift 可反向移动。输入竖线或粘贴多行文本会保留在当前单元格内
- 阅读和分栏预览按列对齐表格，长内容在单元格内换行，宽表可横向滚动。双击普通单元格打开表格编辑器，单击链接仍可跳转
- 表格编辑器会定位到原单元格。用 Tab 切换列，Enter 移到下一行，配合 Shift 反向移动。按 Ctrl + Enter（macOS 用 ⌘ + Enter）应用到正文，文稿仍可撤销
- 原文已变更或关闭时，可复制表格草稿中的 Markdown。退出前会先处理尚未应用的表格修改
- 中文 IME、Emoji、鼠标点击/拖选、键盘导航和 Markdown 智能续行
- 中文自动换行时尽量让逗号、句号和后引号跟着前文，避免前引号或左括号落在行末。调整窗口宽度不会改变手动换行、复制或保存的内容

### 组织文档

- 左侧文稿架集中显示正在编辑的文稿、工作区和最近文件，支持拖放打开和上次会话恢复
- 打开大文稿或一批文件时，底栏显示读取进度。继续编辑会让新文稿在后台打开。按 `Esc` 或点击取消可停止后续打开，失败后可在底栏重试
- 收起文稿架后，顶栏保留当前文件名和关闭按钮。多文稿时通过「所有文稿」菜单切换
- 用 `Ctrl + Tab` 和 `Ctrl + Shift + Tab` 按文稿架顺序循环切换。每篇保留自己的光标位置和撤销记录
- 用顶栏左右箭头、鼠标侧键或 `Alt + ←` 和 `Alt + →` 返回和前进。macOS 使用 `⌘ + [` 和 `⌘ + ]`。也可从「更多 → 外观与导航」或命令面板操作
- 在链接、大纲、查找、转到行、打开和切换文稿后，可找回原视图与选区。阅读模式可回到长段落中间。原文已改写时只定位光标。关闭或重载文稿会移除对应位置，当前会话最多记住 64 个位置
- 点击左上角的太阳或月亮切换主题，也可以使用「更多 → 外观与导航」
- 通过工作区目录树、相对文档链接和本地附件打开文件
- 阅读时可点击网页、邮件和标题链接。工作区内的 Markdown 和文本文件在编辑器里打开，常见图片和 PDF 交给系统应用。其他文件或文件夹会先显示实际路径，确认后才会打开
- 带标题锚点的链接也能在后台打开大文稿。目标文稿已打开时，按标签内最新内容定位，保留未保存的修改
- 大纲会标出当前章节。聚焦标题后用上下键浏览，左右键前往上一级或第一个子标题，也可用 Home、End 和翻页键。按回车或空格跳转，保留当前视图
- 侧栏「快速打开」统一搜索已打开的文稿、最近文件和工作区目录。输入 `春天 读书` 可定位 `春天/读书笔记.md`，同名文件按所在目录区分
- 按 `Ctrl/Cmd + Shift + F` 或点击工作区目录旁的放大镜搜索正文。优先查当前文稿和其他标签，包括未保存的修改。未打开文件夹时也能查所有打开的文稿
- 支持单行文字，最多 256 个字符。`Aa` 切换英文大小写匹配。上下键选择，回车定位，Esc 关闭。搜索框旁的刷新按钮重查已列出的文件。若目录新增了文件，请先在侧栏刷新工作区
- 结果显示前 500 处。每次最多读取 256 MiB 磁盘文件，已打开的文稿合计最多取 64 MiB。达到上限或文件无法读取时会提示。搜索只读，不会替换其他文稿里的文字
- 按 `Ctrl/Cmd + G` 或点击源码、分栏底部的行列位置，输入行号或 `行:列`。行列从 1 开始，按原文换行计数，中文标点和全角数字也可输入。确认前会显示目标内容。写作视图无法直接定位的空行、代码围栏和表格会提示转到源码，阅读视图保持只读
- 工作区在后台读取，刷新时保留现有目录。可以取消读取，或在出错后重试。选中文件树后可用方向键展开、折叠和移动，按回车打开
- 查找/替换、常用格式命令、可配置快捷键及文档级撤销/重做
- 查找时，写作、源码、分栏和阅读视图都会标出当前屏幕中的匹配，当前项加下划线并显示序号。阅读时可直接跳转，目标藏在链接地址等 Markdown 语法中时自动在源码中选中
- 查找和「全部替换」都按原始 Markdown 计算不重叠的匹配项。取消「区分大小写」时忽略英文 A–Z 的大小写。查找词超过 64 KiB 时仍可手动查找和替换，省略实时计数与高亮
- 展开「更多」后，用 ↑ ↓ 或 Tab、Shift + Tab 循环浏览可用命令，Home 和 End 跳到首尾，→ 进入子菜单，← 返回。Enter 或空格执行，Esc 收起菜单并回到正文或原来的查找框
- 从「更多 → 外观与导航 → 快捷键设置」修改键位。确认组合有效且没有冲突后点「应用」，按 Esc 可取消本次修改
- 跨解析稳定块 ID，让前方编辑不会打乱当前活动块和组件状态

### 可靠保存

- UTF-8、UTF-8 BOM、UTF-16 LE/BE BOM、GBK/GB18030 检测与往返保存
- 文稿出现乱码时，可点击底栏编码。也可从「更多 → 保存与编码」或命令面板选择「按编码重新打开…」。解码失败时点「指定编码…」。用 ↑ ↓ 切换预览，Enter 打开，Esc 取消
- 可手动选择 UTF-8、GBK、GB18030、Big5、Shift_JIS、EUC-JP、EUC-KR、Windows-1252、UTF-16 LE/BE。无标记的 UTF-16 保存后仍不带 BOM
- 请先保存当前修改。更换编码会清空该篇的撤销记录，预览和重新打开都不会写入原文件。手动选择仅对当前标签页及其草稿恢复生效，关闭后再次打开会重新识别
- 按 `Ctrl/Cmd + S` 保存已有文件。大文稿和旧编码文稿在后台写入，可继续输入和切换文稿。保存只包含按键时的内容，新输入需要再次保存
- 底栏会显示保存进度。连续保存时，每篇只保留最后一次等待写入的版本。点击失败提示可查看原因、定位文稿、重试或另存为
- 保存或导出期间退出，可以点「继续编辑」撤回退出请求。首次保存、另存为、全部保存和关闭单篇文稿需要等待此前的保存结束
- 原编码无法表示新增字符时，可在「更多 → 保存与编码」或命令面板中选择「另存为 UTF-8…」，转换后保留原换行风格
- 保留 LF、CRLF 或 CR 换行风格，并精确跟踪未保存状态
- 多篇文稿有修改时，点击文稿架上的「全部保存」和数量即可依次保存。也可从「更多 → 保存与编码」或命令面板执行
- 中途取消、发生错误或拒绝覆盖时会停在该文稿。已完成的保存仍然有效，其余文稿保留修改
- 退出时可以全部保存、放弃修改或继续编辑。草稿写入失败时可从底栏重试。如果上次的备份暂时无法读取或版本过新，原备份会受到保护。请手动保存本次修改，再重新启动
- 输入、撤销或重做时，底栏会更新非空白字符数。悬停可查看总行数和按空白分隔的词数。大段粘贴后会短暂显示「统计中」
- 约每五秒检查一次未保存的文稿，通常在后台备份。悬停底栏的字符统计可查看进度。草稿只备份到本机，仍需手动保存文件
- 单次恢复记录最多 100 篇、64 MiB。超大批次可能需要等待，容量不足时底栏会提示未能备份的情况
- 原子写入、并发文件锁和后台文件变更检查
- 其他程序修改文件后，未编辑的文稿会自动重载。有本地修改时，点「比较」对照当前文稿与磁盘版本。F7 和 Shift+F7 切换改动。跨页长段落会自动定位到首个不同的字。点每栏右上角的复制按钮可复制该片段或当前页，行号和增删标记不会被复制
- 点「查看合并」，或直接选择「三方合并」。没有冲突的改动会自动合并。有冲突时可以查看共同原文，逐处保留当前内容、采用磁盘内容或依次保留两者。预览后可返回调整，应用后可撤销正文修改，手动保存时才写入磁盘
- 文件被移动后可「重新定位」。手动重载和重新关联也可先核对内容，按 Esc 取消。大范围重写时需要选择要保留的整篇文稿。如需留存独立副本，请先另存为
- 启动时在后台恢复已备份的草稿。恢复完成前关闭窗口会保留原备份。恢复页上提前输入的文字会在新草稿中打开
- 恢复时会自动合并不冲突的修改。有冲突时保留草稿原文，点「三方合并」核对后再保存。其他文稿也需要处理时，点底栏「待核对」可以逐篇跳转
- 原文件被占用时，草稿会作为未命名副本打开，可直接另存为。原文件被移走或删除时，可重新定位，或在保存时确认重建
- 恢复记录带校验、损坏隔离和版本迁移

### 粘贴图片

- 复制图片后选择「更多 → 插入 → 粘贴剪贴板图片」。PNG 在后台生成，保留原始尺寸，放在文稿旁的 `assets` 目录。若文稿未命名且已打开工作区，则放在工作区的 `assets` 目录
- 位置未变时，图片链接会插入光标处或替换选中文字。撤销可恢复原文和选区，已插入的图片文件会保留
- 如果处理期间继续输入、改变选区或切换文稿，底栏会提示确认。可点「返回原稿」，选好位置后点「插入此处」或「替换选区」。取消粘贴会丢弃临时图片
- 未保存文稿且没有打开工作区时，先选择 PNG 保存位置。点「不插入」也会保留这份文件。建议先保存文稿再插图，避免把本机绝对路径写进 Markdown
- 图片展开为 RGBA 后最多 256 MiB。单张 PNG 超过 8 MiB、任一边超过 8192 px 或像素总数超过 16,777,216 时会提示导出限制。请缩小原图后再导出或打印，调整显示宽度不会改变原图

### 导出与扩展

- HTML/PDF 导出、系统打印，以及 PNG、JPEG、GIF、BMP、WebP、ICO、SVG 图片
- 选好文件后可继续写作或切换标签。后台任务使用开始时的正文、标题、资源目录和主题，图片按后台读取时的内容导出。底栏显示进度，写入文件或提交打印前可以取消
- 导出期间退出时会等待当前任务，点击「继续编辑」可撤销退出。导出失败会保留窗口，可在底栏查看或复制失败原因
- 正在编辑的文件不能作为导出目标。若目标在处理期间被其他程序更改，检测到变化后会停止替换。打印命令超时后请先核对系统打印队列，以免重复提交
- 写作模式中，将指针移到单独成段的本地图片上，拖动右边缘调整宽度。按 Esc 取消拖动，松开后可一步撤销。点减号或加号每次调整 16 px，点中间的宽度还原
- 用 Tab 聚焦图片右侧手柄后，按左右方向键微调 1 px，按住 Shift 则每次调整 16 px
- 宽度保存在原图片语法后，如 `![白鹭](bird.png)<!-- rupora-width=320 -->`。可设 16 到 4096 px，显示时按可用空间等比缩小。其他 Markdown 阅读器可能忽略这条注释
- HTML 保留矢量公式和图表。PDF 和打印按纸张等比缩小图片，用双倍分辨率位图显示公式和图表。跨页图片会缩到较大的一侧，另一侧可能留白。系统打印始终使用浅色
- Ed25519 签名的更新清单、SHA-256 校验、CycloneDX SBOM 和构建来源证明
- 默认关闭的进程外扩展服务，具备显式权限、超时和输入/输出资源上限
- Windows、Linux、macOS CI，以及 x86_64/ARM64 六种发布目标

## 快速开始

### 1. 准备环境

安装 [Git](https://git-scm.com/downloads) 和 [Rust](https://www.rust-lang.org/tools/install) `1.92` 或更高版本。

**Windows** 使用默认的 MSVC 工具链时，可通过 Visual Studio Installer 安装
[MSVC C++ 生成工具和 Windows SDK](https://rust-lang.github.io/rustup/installation/windows-msvc.html)，
无需安装完整的 Visual Studio IDE。MSVC 提供链接器 `link.exe`，Windows SDK 提供系统库和资源编译器
`rc.exe`，供 [build.rs](build.rs) 嵌入图标和版本信息。安装后重新打开终端。

**Debian/Ubuntu** 还需要安装原生窗口依赖。

```bash
sudo apt-get update
sudo apt-get install -y libgtk-3-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev
```

### 2. 获取并运行

```bash
git clone https://github.com/qinyin233/rupora.git
cd rupora
cargo run --locked
```

首次构建需要下载和编译 Rust 依赖，因此会比后续启动更久。

### 3. 构建发布版

```bash
cargo build --release --locked
```

生成的程序位于：

- Windows：`target/release/rupora.exe`
- Linux/macOS：`target/release/rupora`

Windows 的调试版和发布版都使用 GUI 子系统，直接启动 `rupora.exe` 不会额外弹出命令行窗口。

## 原生架构

RUPORA 1.x 使用 Tauri + Vue + Vditor：Rust 负责文件命令，编辑、解析和渲染核心仍运行在
WebView 中。RUPORA 2 将默认应用路径完整迁移到 Rust：

| 层级 | 2.x 实现 |
|---|---|
| 窗口、输入、控件与渲染 | `eframe` / `egui` |
| Markdown 解析 | `pulldown-cmark` |
| WYSIWYG 布局与编辑 | RUPORA `VisualProjection`、原生块组件和逐字形命中 |
| 公式、图表与图片 | RaTeX、`mermaid-svg`、`egui` 图片加载器 |
| 文档、编码、恢复和文件生命周期 | RUPORA Rust 文档模型 |
| 文件对话框 | `rfd` 原生对话框 |

```text
键盘 / IME / 鼠标
        │
        ▼
RUPORA 原生编辑与布局 ── 可逆视觉投影 ── Markdown 源码
        │                                      │
        ├── 图片 / 公式 / Mermaid              ├── 解析与大纲
        ├── 逐字形点击与选择                    ├── 保存与恢复
        └── 单画布渲染                          └── HTML / PDF 导出
```

更完整的不变量、数据流和安全边界见[原生重写架构](docs/ARCHITECTURE.md)。

## 所见即所得的边界

默认模式采用稳定块 ID、统一原生 galley 和可逆视觉投影：编辑态与排版态共用布局，视觉位置会
映射回准确的 Markdown UTF-8 边界。代码块、独立图片、公式和图表在跨块选择时作为原子内容
处理，避免产生无法恢复的半块文档。

当前仍有这些明确限制：

- 尚未提供多光标。
- 行内图片使用紧凑占位；独立图片块才展开为实际图片。
- 远程图片默认不自动联网加载。
- 文内链接、图片预览与导出会检查解码后的路径。请使用相对路径引用已打开的共享目录内的资源，文稿不能直接指定网络共享路径。
- 进程外扩展提供隔离和资源限制，但不是操作系统级沙箱，只应配置可信程序。
- Windows Authenticode 与 Apple 签名/公证仍需要维护者提供外部证书。

遇到不适合视觉编辑的 Markdown，可以随时切换到源码模式。完整完成情况见
[P1–P8 路线图](docs/ROADMAP.md)。

<details>
<summary><strong>常用快捷键</strong></summary>

| 快捷键 | 功能 |
|---|---|
| `Ctrl/Cmd + N` | 新建文档 |
| `Ctrl/Cmd + W` | 关闭当前文稿，有修改时先询问是否保存 |
| `Ctrl + Tab` / `Ctrl + Shift + Tab` | 下一篇 / 上一篇文稿，macOS 同样使用 Control 键 |
| `Ctrl/Cmd + O` | 打开文件 |
| `Ctrl/Cmd + P` | 快速打开。按文件名或路径筛选，用上下键选择，按回车打开 |
| `Ctrl/Cmd + Shift + F` | 搜索工作区和打开的文稿，选择匹配的原文 |
| `Ctrl/Cmd + G` | 转到行。输入 `42` 或 `42:8` 预览目标，按回车定位，按 Esc 取消 |
| `Alt + ←`、`Alt + →` | 返回上一位置、前进到下一位置。macOS 使用 `⌘ + [` 和 `⌘ + ]` |
| `Ctrl/Cmd + Shift + O` | 打开工作区 |
| `Ctrl/Cmd + S` | 保存 |
| `Ctrl/Cmd + Shift + S` | 另存为 |
| `Ctrl/Cmd + Z` | 撤销 |
| `Ctrl/Cmd + A` | 写作模式先选择当前块，再按一次全选文档；源码模式全选文档 |
| `Ctrl + Home` / `Ctrl + End` | 写作模式定位全文首尾；加 `Shift` 扩展选区 |
| `PageUp` / `PageDown` | 写作模式跨段翻页；加 `Shift` 扩展选区 |
| `Ctrl/Cmd + Shift + Z` / `Ctrl/Cmd + Y` | 重做 |
| `Ctrl/Cmd + F` | 打开查找并选中原有查找词 |
| `Ctrl/Cmd + H` | 已有查找词时进入替换框，否则先输入查找词 |
| `Enter` / `Shift + Enter` | 查找框中跳到下一处 / 上一处。替换框中按回车替换当前匹配并继续查找 |
| `F3` / `Shift + F3` | 使用上次的查找词跳到下一处 / 上一处，可在首尾循环 |
| `Ctrl/Cmd + Shift + P` | 打开命令面板。输入搜索词或用上下键选择，按回车执行 |
| `Esc` | 关闭快速打开、工作区搜索、命令面板或查找，回到当前选区 |
| `F3` / `Shift + F3` | 下一个 / 上一个匹配 |
| `Ctrl/Cmd + B` | 粗体 |
| `Ctrl/Cmd + I` | 斜体 |
| `Ctrl/Cmd + K` | 快速插入链接语法 |
| `Ctrl/Cmd + Shift + K` | 插入、编辑或移除链接 |

</details>

## 参与开发

欢迎提交缺陷报告、功能建议、文档改进和代码贡献：

- 阅读[贡献指南](CONTRIBUTING.md)了解构建流程、代码结构和提交规范。
- 通过 [Issues](https://github.com/qinyin233/rupora/issues) 报告可复现问题或提出功能建议。
- 开始较大的修改前，建议先创建 Issue 说明目标和交互方案。
- 涉及编辑位置的修改必须覆盖中文或 Emoji；涉及保存的修改必须覆盖失败路径。

提交前运行与 CI 对齐的质量门禁：

```bash
cargo fmt --all -- --check
cargo test --all-targets --locked
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo run --release --locked --example perf_guard
cargo deny check --hide-inclusion-graph
cargo check --manifest-path fuzz/Cargo.toml --bins --locked
```

测试体系包括单元测试、可重放 GUI/IME 场景、HTML/PDF 视觉回归、Unicode 属性测试、故障注入、
三个 libFuzzer 目标和大文档性能预算。具体说明见[质量与性能门禁](docs/QUALITY.md)。

## 打包与发布

本地安装包使用固定版本的 Cargo Packager：

```bash
cargo install cargo-packager --locked --version 0.11.8
cargo packager --release
```

Windows 也可以运行：

```powershell
./scripts/package.ps1 -Format nsis
```

推送与 `Cargo.toml` 版本一致的 `v2.*` 标签时，GitHub Actions 会为 Windows、Linux、macOS 的
x86_64/ARM64 目标构建架构命名安装包，并在全部产物验证成功后原子发布。签名密钥、平台证书、
来源证明和回滚步骤见[发布指南](docs/RELEASE.md)。

## 扩展

扩展默认关闭，并作为独立进程通过 stdin/stdout 上的一次性 JSON 协议运行。第三方动态库不会
载入编辑器地址空间；每项服务必须使用绝对程序路径，并显式申请 `read_document`、
`read_document_path` 或 `replace_document` 权限。

仓库提供最小 Rust 示例：

```bash
cargo build --locked --example extension_uppercase
```

配置格式、协议与安全边界见[扩展文档](docs/EXTENSIONS.md)。

## 文档

| 文档 | 内容 |
|---|---|
| [架构](docs/ARCHITECTURE.md) | 原生重写边界、编辑投影、文档不变量和数据流 |
| [整体评估](docs/PROJECT-ASSESSMENT-2026-09-10.md) | 源码行为评估、架构升级依据、验证和剩余限制 |
| [路线图](docs/ROADMAP.md) | P1–P8 完成情况与后续边界 |
| [质量](docs/QUALITY.md) | 测试层次、性能预算和依赖策略 |
| [可靠性](docs/RELIABILITY.md) | 输入、保存、恢复的行为契约与持续验收任务 |
| [发布](docs/RELEASE.md) | 多平台打包、签名、验证与回滚 |
| [扩展](docs/EXTENSIONS.md) | 进程外协议、权限和资源限制 |
| [变更记录](CHANGELOG.md) | 版本演进与已知限制 |

## License

RUPORA 基于 [MIT License](LICENSE) 发布。
