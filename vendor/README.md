# Linux 辅助功能依赖的临时修复

Linux 上的 AccessKit 用 AT-SPI 和 D-Bus 提供辅助功能。当前依赖中，
`accesskit_unix 0.21.1`、`atspi-common 0.13.0` 和 `atspi-proxies 0.13.0`
都要求 zbus 5.x。[RUSTSEC-2026-0724](https://github.com/RustSec/advisory-db/blob/main/crates/zbus/RUSTSEC-2026-0724.md)
涉及旧版 zbus 解析扩展字段和标志位时可能中断连接的问题。上游修复从 6.9.0 开始。
[AT-SPI 的迁移工作](https://github.com/odilia-app/atspi/pull/391)仍需在 AccessKit 这条依赖链上落地。

## 来源和改动

本目录保留 [zbus 5.18.0 官方 crate](https://static.crates.io/crates/zbus/zbus-5.18.0.crate)
的库源码、说明和 [MIT 许可](zbus/LICENSE)。上游源码提交为
[3948314](https://github.com/z-galaxy/zbus/tree/39483146d1e625a0a6da297b3aa1749ddf4bfe2a/zbus)。
归档 SHA-256 为 `fe18fb60dc696039e738717b76eaea21e7a4489bbb1885020b43c94236d7e98a`。

- [Cargo.toml](zbus/Cargo.toml) 标记本地版本 `5.18.0+rupora.1`，禁止发布，去掉未引入的示例、外部测试、基准和开发依赖。主项目与 fuzz 工作区用各自的 `[patch.crates-io]` 指向同一目录。
- [field_code.rs](zbus/src/message/field_code.rs) 和 [fields.rs](zbus/src/message/fields.rs) 参考[上游修复](https://github.com/z-galaxy/zbus/pull/2251)，区分保留编号 0、已知字段和扩展字段。5.x 沿用现有的值解码与校验，在读取完整的扩展值后继续处理后续字段。编号 0 和已知字段的错误类型仍会被拒绝。
- [header.rs](zbus/src/message/header.rs) 按 [D-Bus 消息规范](https://dbus.freedesktop.org/doc/dbus-specification.html#message-protocol) 保留已知标志位，忽略未定义的位。

## 验证和移除

[协议测试](../tests/linux_dbus.rs)在内存中验证两种字节序、扩展前后的字段、已知标志和非法字段。Linux 上执行 `cargo test --locked --test linux_dbus`。使用 Windows 或 macOS 时，默认应用构建不引入此依赖。

本地路径依赖不会按注册表依赖的方式匹配安全公告。Native Rust CI 另外执行
[校验脚本](../scripts/check_zbus_backport.py)，逐个比对原始归档和已审查的四个文件，检查两份锁文件、额外文件和 RustSec 的 zbus 公告。新公告或公告内容变化都会中止检查。复现时将参数替换为本地原始归档和最新公告目录。

```sh
python3 scripts/check_zbus_backport.py zbus-5.18.0.crate advisory-db/crates/zbus
cargo tree --locked --target x86_64-unknown-linux-gnu -i zbus
cargo tree --locked --manifest-path fuzz/Cargo.toml --target x86_64-unknown-linux-gnu -i zbus
```

上游可用后，优先切换到覆盖此公告的正式版。移除两个工作区的补丁、Linux 专用测试依赖和对应的临时校验，再更新两份锁文件。核对 Linux 两个架构均使用已修复的来源，重新验证辅助功能、依赖检查和完整 CI。若迁移到 6.x，按新 API 调整协议测试。
