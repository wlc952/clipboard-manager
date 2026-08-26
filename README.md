# 剪切板管理器（Clipboard Manager）

一个 macOS 剪切板管理器：后台监控剪切板变化，去重后存入 SQLite，支持搜索、收藏、固定、复制历史、隐私过滤与限额清理。

**纯 Rust 实现**——核心引擎与界面完全分离，GUI 使用 [egui](https://github.com/emilk/egui)，无 Node / WebView 依赖。

## 快速开始

```bash
cargo run -p clipboard-gui           # 桌面应用（启动即开始监控）
cargo run -p clipboard-cli -- list   # 命令行查看历史
cargo test --workspace               # 运行全部测试
```

GUI 快捷键：`⌘F` 聚焦搜索 · `↑`/`↓` 选择条目 · `Enter` 复制选中项 · 双击行复制。

## 文档导航

| 文档 | 适合谁 |
|---|---|
| [docs/LEARNING.md](docs/LEARNING.md) | **Rust 初学者**：项目导读 + 知识点详解 + 学习路线 + 练习 |
| [docs/REDESIGN.md](docs/REDESIGN.md) | 想了解架构设计与演进历程的人 |
| [docs/DESIGN.md](docs/DESIGN.md) | 长期愿景（部分与当前实现不同，以 REDESIGN 为准） |
| [CLAUDE.md](CLAUDE.md) | 给 AI 编码助手的项目约定 |

## 工作区结构

```
core/    clipboard-core —— 纯核心引擎（模型/存储/配置/隐私/历史/监控），无 UI 依赖
cli/     clipboard-cli  —— 命令行薄壳
gui/     clipboard-gui  —— egui 桌面应用（后台线程监控 + 事件驱动刷新）
```

## 主要特性

- 📋 自动记录文本历史，SHA-256 去重（重复内容只更新最近使用时间）
- ⚡️ macOS `changeCount` 快路径优化，空闲轮询开销极低
- 🔍 搜索、收藏、固定、按来源应用展示
- 🔒 隐私过滤：忽略指定应用（默认含 1Password / 钥匙串等，支持 `*` 通配符）
- ⚙️ 设置面板：数量 / 容量上限、轮询间隔、忽略列表，保存即热生效
- 📤 数据导出 / 导入（JSON，自动去重）
- 🧪 45 个单元测试，`cargo clippy -D warnings` 保持干净
