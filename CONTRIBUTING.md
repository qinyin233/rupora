# 贡献指南

感谢关注 RUPORA。

## 开发环境

- Rust 1.92 或更高版本
- Windows、macOS，或带 Wayland/X11 的 Linux

各平台的构建依赖见[快速开始](README.md#1-准备环境)。
默认 2.x 原生应用不需要 Node.js、Tauri CLI 或 WebView 开发环境。

## 本地开发

```bash
git clone https://github.com/qinyin233/rupora.git
cd rupora
cargo run --locked
```

如需与 [CI](.github/workflows/native-ci.yml) 使用相同的 Rust 版本，可在仓库根目录运行以下命令。

```bash
rustup toolchain install 1.92.0 --profile minimal --component rustfmt,clippy
rustup override set 1.92.0
```

这个版本设置只对本机的当前目录和子目录生效。在仓库根目录运行 `rustup override unset` 即可取消。

提交前请运行：

```bash
cargo fmt --all -- --check
cargo test --all-targets --locked
cargo clippy --all-targets --locked -- -D warnings
cargo build --release --locked
```

## 代码结构

- `native/src/app.rs`：窗口、菜单、文件对话框与模块组合
- `native/src/session.rs`：文档成员、活动身份和延迟结果的条件写回
- `native/src/document.rs`：文档版本、快照、编辑事务、历史、编码和原子读写
- `native/src/editor/`：源码/所见即所得输入、IME、选区和分栏视图
- `native/src/rendering.rs`：渲染准备、布局、命中和缓存失效
- `native/src/external_changes.rs`：外部变更扫描、冲突处理和逐文档错误去重
- `native/src/background.rs`：后台任务生命周期与完成结果
- `native/src/editing.rs`：查找替换、格式命令和字符位置映射
- `native/src/markdown.rs`：Markdown 解析、块范围、大纲、统计和 HTML
- `native/src/wysiwyg.rs`：统一排版/编辑投影、逐字形命中与 UTF-8 Markdown 源码边界映射
- `native/src/extensions.rs`：进程外扩展配置、权限、超时与 JSON 协议
- `native/src/app_state.rs`：持久状态、快捷键和应用命令
- `native/src/native_preview.rs`：数学公式、Mermaid 与生成 SVG 缓存
- `native/src/recovery.rs`：崩溃恢复快照
- `native/src/workspace.rs`：工作区目录树
- `assets/icons/`：桌面窗口和安装包使用的跨平台图标

## 提交要求

使用 Conventional Commits：

- `feat:` 新功能
- `fix:` 缺陷修复
- `refactor:` 不改变行为的重构
- `test:` 测试
- `docs:` 文档
- `chore:` 构建与维护

涉及文档保存的修改必须补充编码、换行、冲突或失败路径测试。涉及编辑器位置的修改必须覆盖
中文或 emoji，不能把 UTF-8 字节位置当成字符位置。

新增文档命令使用 `Document::edit`，由文档捕获真实编辑基线；延迟结果携带文档快照，
通过 `DocumentSession::edit_if_current` 提交。正文变回原样不会恢复旧快照的有效性。
原生 `TextEdit` 保留首次修改才捕获全文的适配路径，避免空闲帧克隆正文。
术语见 [`CONTEXT.md`](CONTEXT.md)，模块所有权见 [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)。

不要把分屏预览描述成完整所见即所得。当前实现边界见
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) 和 [`docs/ROADMAP.md`](docs/ROADMAP.md)。

贡献内容以项目的 MIT 许可证发布。
