# RUPORA 2.0.0-alpha.5 发布核对与 Windows 输入复测

2026-12-29，关联 [#6](https://github.com/qinyin233/rupora/issues/6) 和 [#43](https://github.com/qinyin233/rupora/issues/43)。公开发布包和本机开发包分别记录。标签之后的修复仅在 `main`，已发布的文件保持不变。

## 公开的 GitHub 预发布版

[Native Rust CI #209](https://github.com/qinyin233/rupora/actions/runs/52472922743) 对 [0493f15](https://github.com/qinyin233/rupora/commit/0493f15922f8900bddc9d63bd9ec6e14b462b9a9) 的五项检查通过。Windows、Linux、macOS 分别通过 1,369、1,367、1,365 项常规测试，各跳过 4 项。Windows 本机另跑 3 项，剩余 1 项由保存中断测试作为子进程调用。

标签 [v2.0.0-alpha.5](https://github.com/qinyin233/rupora/releases/tag/v2.0.0-alpha.5) 指向同一提交。公开文件由 [Native release #5](https://github.com/qinyin233/rupora/actions/runs/52475213777) 生成。 发布后通过 GitHub CLI 重新下载 26 个文件，共 141,761,099 字节。发布页标为预发布，正文与仓库中的[发布说明](releases/2.0.0-alpha.5.md)一致，最新稳定版仍为 [v1.1.0](https://github.com/qinyin233/rupora/releases/tag/v1.1.0)。

| 公开下载 | 字节 | SHA-256 |
| --- | ---: | --- |
| [Windows x64](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_x64-setup-windows-x86_64.exe) | 14014309 | `1075b8167998a9c7e8c9ebb6ebb5386e9c349c954c74a08bec459c3434414b43` |
| [Windows ARM64](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_arm64-setup-windows-aarch64.exe) | 12711901 | `d081c701c63142c1a54a1fb67960cd4ba1426328883107511116c34d9f12c0b5` |
| [macOS Intel](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/RUPORA_2.0.0-alpha.5_x64-macos-x86_64.dmg) | 19554315 | `78d2af8107be9f45d31cf4260d1aa7bcfe88e66c660bd0e25d32064221fb78ce` |
| [macOS Apple Silicon](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/RUPORA_2.0.0-alpha.5_aarch64-macos-aarch64.dmg) | 18605369 | `498d5b822a405b9f6beab093271760601db3166684b392601077f8d0259d327c` |
| [Linux x86_64 deb](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_amd64-linux-x86_64.deb) | 19160370 | `fd47405e4eadcac0184ec3150ae7d8af393a2eda02278239275aca613d79c4b6` |
| [Linux x86_64 AppImage](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_x86_64-linux-x86_64.AppImage) | 18745848 | `42601aafa402b58f101dfed0b629bffd32cdc997aaf651f71539971947dec778` |
| [Linux ARM64 deb](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_arm64-linux-aarch64.deb) | 18044076 | `4b4091660c5103fc5382020a934e0aeb7a682723f6cf44687b6585f3fac1606b` |
| [Linux ARM64 AppImage](https://github.com/qinyin233/rupora/releases/download/v2.0.0-alpha.5/rupora_2.0.0-alpha.5_aarch64-linux-aarch64.AppImage) | 17680904 | `aeae447f61d01647d3e596e16a0fe98bac5b9a17faad35d28415c99a84410e94` |

### 包完整性和来源

- 26 个文件逐项匹配 GitHub 列表中的大小和 SHA-256。6 份 SHA256SUMS 合计列出 20 个不同的文件。6 份 CycloneDX 1.3 物料清单均包含组件列表且主包版本一致。
- 用 `gh attestation verify` 核验 Windows x64 安装包，限定源标签、完整提交、`.github/workflows/native-release.yml` 和 GitHub 托管运行器。核对同一份 SLSA 来源证明中的 26 个文件名和摘要，全部与本次下载一致。
- 用仓库公钥和候选提交的更新器验证 6 份 Ed25519 清单，逐个核对 8 个安装包的目标、版本、文件名、链接、字节数和哈希。另用[离线验包命令](RELEASE.md#一次核对六个平台的安装包)及上一版 `v2.0.0-alpha.4` 的更新器源码复核。旧源码单独使用本次锁定的依赖构建，用于验证协议兼容性。
- 提取主程序并检查 PE、Mach-O 和 ELF 文件头。8 个二进制均匹配下载标注的架构，包含本次版本和预期更新公钥。两个 DMG 中均声明 `com.rupora.app`，支持 Markdown 和 txt 文件。两份 deb 和两份 AppImage 的桌面入口均为 `rupora %F`，声明 `text/markdown` 和 `text/plain`。

Windows x64 解出的 `rupora.exe` 为 38,263,296 字节，SHA-256 为 `7db867e0a3584aec9a0f3a9f64122fe3996034c93dbf094970397a5b5425d15d`。两个 Windows 安装程序和该可执行文件均无 Authenticode 签名。macOS 未做 Developer ID 签名或公证。本次没有运行从 GitHub 下载的 Windows 程序，也未做安装、卸载、系统默认打开方式或就地升级验收。下文 Windows 实测使用本机从指定提交编译的程序。

### 更新通道

在线调用候选提交的更新器，传入 `1.1.0` 返回当前版本，传入 `2.0.0-alpha.4` 返回本次发布页及经验证的 Windows x64 更新清单。传入 `2.0.0-alpha.5` 再次检查时，匿名请求触发了共享网络上的 GitHub 限流。同一版本的本地开发包已在真实窗口完成在线检查，见 P57、P58。

另通过已登录的 GitHub CLI 读取公开发行列表，在本地回放当前和上一版的更新器。用已下载的响应和指定目标替代网络读取与本机架构选择，保留版本比较、清单验签和结果生成代码。两版更新器各对六个目标验证三种输入，36 个结果符合预期。稳定版本维持在 `1.1.0`，`alpha.4` 能发现 `alpha.5`，`alpha.5` 提示当前已是最新版本。没有运行或安装旧发行包。

## Windows 测试环境与本机构建

- Windows 11 Pro x64 10.0.26300，主屏 1920 × 1080，96 DPI（100%）。微软拼音 ChsIME 10.0.26100.9818，简体中文布局 0804。Codex 通过 Computer Use 在当前桌面操作合成样稿，未另建账户或虚拟机。
- 本机 MSVC release，版本 2.0.0-alpha.5。每次用 cargo-packager 0.11.8 生成 `rupora_2.0.0-alpha.5_x64-setup.exe`，经 7-Zip 校验并解出 8 项。运行解出的 `rupora.exe`，哈希与该次编译结果一致。安装包和程序均未签名，未安装。这些测试包没有公开下载链接、签名更新清单或构建来源证明。
- 启动器只传入合成样稿并等待程序退出。实际按键和鼠标操作在解包程序里完成。P 编号指单独的样稿或测试会话。辅助功能文本、退出状态和文件核对结果留在本机。画面在操作时核对，没有上传或归档原始屏幕。

| 源码 | 样稿 | NSIS SHA-256 | 解包后程序 SHA-256 |
| --- | --- | --- | --- |
| [0493f15](https://github.com/qinyin233/rupora/commit/0493f15922f8900bddc9d63bd9ec6e14b462b9a9) | P51、P52 | `4EC5DC8A6988727D68EC1150AEDA73D966AE94D9135EDE7C5A3A936889FB9EF8` | `B9B41566C86570A2CDC043679C81E432F368365F0BDE2722170D5F2E2BAA44DB` |
| [afc07ee](https://github.com/qinyin233/rupora/commit/afc07eefe05596fd700bb1a1edc6cae5cf972b14) | P53、P54 | `C7FD4D439CC474195F2F5C1711EC33FB5326D66A68CA4E4DDAD03ED7C44E09C2` | `94977B6E61A1A702FDD4A19027DA27DDFFE79232C57DFC8DDB621768F105483F` |
| [207e4fa](https://github.com/qinyin233/rupora/commit/207e4fa2f9e8679a058c4ea74d1eef6191a09eef) | P55 至 P58 | `7A613EC1502D8DD421A3525A5FD64364C0960D38565C9AE070C42BECD0682464` | `FF8517797BB00D03ED9C709D02C2DCD11DEC72BCC13927357550E6CCE6E76284` |
| [b74ef95](https://github.com/qinyin233/rupora/commit/b74ef95ec383de178e3d38b162b6dc8e4522ad14) | P61、P62 | `AE0A8E48660A26ADE0E6807B7665B6E878F3686389CA622186C806D675A9A9E1` | `F5AAB6EDF394EB7FF4AF8C5D5368AAF9AD7E1BEB343D30F55C1A87797F4ED200` |

## Windows 开发包 P51、P52

预期在窗口最小化时打开另一份 Markdown 文稿，第二个进程把文件交给主窗口。切回、选择候选字或保存时，操作始终属于屏幕上的文稿。

1. 在南岸文稿中最小化 1320 × 860 的窗口。用同一个解包程序打开北岸文稿，两篇的长文件名只差“南”和“北”。原窗口还原并切到北岸。第二个进程以 0 退出。
2. 缩小到 820 × 560 客户区，在分栏、大纲、深色主题下核对标题、文件路径、UTF-8 和 LF。相似的长文件名只弹出一层完整提示。
3. Ctrl+P 后用微软拼音输入 `nan`。选定“南”后，即使只剩一项，仍能看到“南岸”和父目录 `p51`。按 Enter 回到第 1 篇南岸。Ctrl+Tab 切回第 2 篇北岸，按 Ctrl+S，两个 33 字节原件的 SHA-256 都与启动前一致。退出后无恢复快照。
4. 在帮助菜单检查更新。共享网络的匿名请求当时已达 GitHub 上限，底栏提示可悬停查看，完整提示包含“约 57 分钟后重试”和手动入口。“关于”显示 `2.0.0-alpha.5` 和 `windows / x86_64`。
5. 发现 Esc 不能关闭“关于”。点关闭或从菜单检查更新后，无障碍焦点留在窗口。事件回放另证实“关于”打开时 Ctrl+N 会在背后新建文稿。后续修复单独验收。

## 标签之后的焦点修复 P53、P54

`afc07ee` 在本地构建并解包，未包含在上面的预发布版里。写作视图打开“关于”后，关闭按钮得到焦点。Ctrl+N 没有新建文稿，按 Enter 回到同一个编辑块。重复最小化、第二次启动和收窄到 820 × 560 的操作后，在分栏中继续核对。

| 场景 | 实际结果 |
| --- | --- |
| 浅色，查找 `12`，左移一位，打开“关于”，Esc 后直接按 3 | 查找框变成 `132`，查找栏仍然打开 |
| 深色，替换 `46`，左移一位，打开“关于”，鼠标点关闭，再按 5 | 替换框变成 `456`，查找框仍是 `132` |
| 北岸源码，打开“关于”，Ctrl+Tab，Esc | 没有切到南岸，光标回到“北”前 |
| 直接输入 `nan`，按 1 选“南” | 候选阶段保留北岸预览，提交后源码、预览和大纲均显示“南北岸”，仅北岸标记未保存 |
| Ctrl+Z、Ctrl+Y、Ctrl+Z，保存并退出 | 标题依次为“北岸”“南北岸”“北岸”，两个原件的哈希不变 |

另外，点击侧栏主题按钮、文稿架或大纲后，查找或替换框丢失下一个字符。改标题后可见大纲已经更新，但辅助功能列表项可能仍是旧名。数字输入也能复现，移动光标后才读到新标题。

## 外观按钮与大纲复测 P55、P56

`207e4fa` 的写作视图中，Shift+End 选中“南岸”，打开大纲后按 5，只替换所选标题。Ctrl+Z 恢复。最小化后再次用北岸打开原窗口，切换到分栏和 820 × 560，继续用鼠标和键盘测试。

- 查找 `12`，左移一位，点侧栏按钮切成深色后按 3，得到 `132`。选中 3，收起文稿架，按 4 得到 `142`。重新展开后按 5 得到 `1452`。
- 替换框输入 `46`，左移一位，展开大纲后按 5，得到 `456`。Ctrl+A 全选替换框内容，切回浅色后按 7，只有替换框变成 `7`。查找内容仍为 `1452`，正文未被改写。
- 退出查找后在“北”前用微软拼音输入 `nan`，按 1 选“南”，再撤销。用 Windows UI Automation 的 `GetCurrentPropertyValue(NameProperty)` 只读查询这个进程的大纲选项，预编辑、确认、撤销三个阶段分别为“北岸”“南北岸”“北岸”。Ctrl+S 后两份原件的哈希不变，正常退出后没有恢复快照。

系统当前值和 Computer Use 的辅助功能树可能在不同时间刷新。输入 `891` 后第一次读树仍为 `89`，随后查询系统属性已为 `891`。中文选词后也有同样差异。没有进行语音朗读验收。独立 egui 回归验证了原行改名后同一选项保留焦点，切换文稿后同名选项拥有独立标识。

## 线上更新与保存焦点 P57、P58

在 `207e4fa` 的写作视图选中南岸标题，点顶栏的「保存」后选区仍在。但在查找框输入 `46` 并左移一位，点同一按钮，系统焦点落到了窗口。最小化后用另一进程打开北岸，在 820 × 560 分栏里将光标放到替换词 `79` 中间，从「更多 → 保存与编码 → 保存」也会丢失替换框焦点。两份文件的字节不变。

对照操作先用 Ctrl+F 输入 `12`，左移一位，按 Ctrl+S 后按 5，得到 `152`。Shift+左反选 5，从「更多 → 帮助 → 检查更新」发起请求。底栏先显示正在检查，再显示“当前已是最新版本（2.0.0-alpha.5）”。查找框仍有焦点。直接按 3 得到 `132`，替换框仍为 `79`。Esc 后回到北岸源码，原文未变，两个进程正常退出。

自动回放复现保存丢字。将光标放在查找词“春风”中间，点保存后输入“和”，结果应为“春和风”，修复前仍为“春风”。修复后用真实临时文件验证顶栏保存、菜单保存和全部保存，覆盖查找和替换两种输入框。文稿架的「全部保存」另验证了两篇有未保存修改的文稿和反向选区。

## 保存与草稿复测 P61、P62

在 `b74ef95` 的 Windows 本机包中重复上述操作。写作视图先选中南岸标题，点保存后按 Ctrl+F。查找词为 `46`，左移一位，点顶栏保存再按 5，得到 `456`。最小化后再次启动打开北岸，原窗口还原。缩小到 820 × 560 的分栏视图，Ctrl+H 后在替换框输入 `79`，左移一位，从菜单保存再按 8，得到 `789`。查找词仍是 `456`。

随后用同一对临时文件复测「全部保存」，每次用 UTF-8、LF 和原有的空行、emoji、末尾换行逐字节核对。

1. 在北岸分栏源码的标题末尾用微软拼音输入 `xin`，预编辑期间预览仍为“北岸”。按 1 确认“新”。Ctrl+Tab 回到南岸写作视图，原来的标题选区还在，按 End 后加 1。两篇都标出未保存，磁盘原件仍各 33 字节。
2. 验证恢复快照中的原生路径、正文、共同原文和文档数组的 SHA-256。草稿分别为“南岸1”（34 字节）、“北岸新”（36 字节），共同原文各 33 字节。
3. 在替换框反选 `789` 的最后一位，点文稿架「全部保存 · 2」再按 0，替换词变为 `780`。查找词不变。两个文件分别写入 34、36 字节，未保存标记和快照消失。
4. 在两篇文稿各按一次 Ctrl+Z，两份修改都撤销。磁盘仍为刚保存的 34、36 字节。再次验证快照，草稿各为 33 字节，共同原文分别为 34、36 字节。
5. 在北岸分栏中按 Ctrl+F 全选 `456`，从菜单点「全部保存」再按 3，只有查找框变成 `3`，替换框仍是 `780`。Esc 回到源码。Ctrl+Y 恢复一个“新”，Ctrl+Z 回到“北岸”。两个原件的 SHA-256 均回到测试前的值。正常退出后没有残留快照。

## 范围和证据

`b74ef95` 本机通过格式、Clippy、1,379 项常规测试、3 项专项测试和 11 个性能场景。应用依赖检查、模糊测试目标编译及其独立锁文件的公告和来源检查均通过。

本机留存的操作记录在 `target/quality/desktop-package-p<N>.json`，N 为每组首个样稿的编号。P55 的系统辅助功能属性和 P61 的两份文件、两次快照核对结果分别保存在 `desktop-package-p55-uia.json` 和 `desktop-package-p61-saves.json`。这些文件只保存合成样稿的观察结果，未提交到仓库。下载检查记录包括 `target/quality/alpha5-verifier/checked-1.json` 和 `attestation-1.json`。

Windows ARM64、macOS 和 Linux 只核对了下载物，未做原生输入或启动验收。未覆盖第二种输入法、其他 DPI 或屏幕阅读器朗读。完整范围见[原生验收表](NATIVE-ACCEPTANCE.md)。
