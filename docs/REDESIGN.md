# Clipboard Manager — 重新设计与实施计划（v0.2）

> 本文档描述 2026-08 的重新设计成果与后续计划。
> `DESIGN.md` 仍代表长期愿景；本文档说明**当前实际架构**与之的差异和演进路线。

---

## 1. 重新设计目标

MVP 是一个「能跑」的单体 CLI，但存在几个结构性问题：

| 问题 | 后果 |
|------|------|
| 去重逻辑散落在 `cmd_read` / `cmd_monitor` 两处 | 行为不一致、改一处漏一处 |
| 无配置系统 | 轮询间隔、数量上限全部硬编码 |
| 无隐私过滤 | 密码管理器的内容也会被记录 |
| 无搜索 / 收藏 / 限额清理 | 历史只能按时间翻，无法沉淀 |
| `source_app` 恒为 `None` | 无法追溯来源，隐私过滤也无从谈起 |
| 存储层与展示逻辑耦合 | 无法在 CLI 之外复用（如 GUI） |

重新设计的核心原则：

1. **核心与界面彻底分离** —— 业务逻辑全部收敛到纯 Rust 的 `clipboard-core`，
   不依赖任何 UI 框架；CLI 与 GUI 都是它的薄壳。
2. **编排逻辑单点化** —— 「去重 → 保存 → 限额清理」只在 `HistoryService::record` 出现一次。
3. **可测试性优先** —— 存储、监控、过滤都通过 trait 抽象，单测可注入 mock，
   无需真实剪切板/数据库文件。
4. **配置驱动** —— 轮询间隔、限额、忽略应用均来自 `config.json`，带默认值合并。

---

## 2. 新架构

### 2.1 Workspace 结构

```
clipboard-manager/
├── Cargo.toml          # workspace 根，统一依赖版本
├── core/               # clipboard-core —— 纯核心引擎（无 UI 依赖）
│   └── src/
│       ├── lib.rs      # 模块声明 + 便捷再导出
│       ├── error.rs    # CoreError（thiserror 结构化错误）
│       ├── model.rs    # ClipboardItem / ContentType / ItemSummary / HistoryStats
│       ├── config/     # Config + ConfigManager（serde_json，默认值合并）
│       ├── privacy/    # PrivacyFilter（bundle id 通配符匹配）
│       ├── history/    # HistoryService（去重 + 限额编排）
│       ├── monitor/    # ClipboardSource / SourceAppResolver / ClipboardMonitor
│       └── storage/    # ClipboardStorage trait + SQLite 实现
├── cli/                # clipboard-cli —— 命令行薄壳（二进制名 clipboard-manager）
├── gui/                # clipboard-gui —— egui/eframe 桌面应用（纯 Rust，无 Node）
└── docs/               # 设计与计划文档
```

### 2.2 分层与数据流

```
┌───────────────┐     ┌───────────────┐
│ clipboard-cli │     │ clipboard-gui │      界面层（薄壳，只做参数解析/渲染）
└──────┬────────┘     └──────┬────────┘
       │                     │ mpsc 通道 + request_repaint
       └──────────┬──────────┘
                  ▼
        ┌───────────────────┐
        │   HistoryService  │  编排层：去重 → 保存 → 限额清理
        └─────┬───────┬─────┘
              │       │
     ┌────────▼──┐ ┌──▼────────────┐
     │ Storage   │ │ PrivacyFilter │  领域层
     │ (SQLite)  │ │ + Config      │
     └───────────┘ └───────────────┘
              ▲
     ┌────────┴────────────────────────┐
     │ ClipboardMonitor                 │  采集层：
     │  ├─ ClipboardSource (arboard)    │   轮询读剪切板、hash 比对
     │  └─ SourceAppResolver (NSWorkspace)│  解析前台应用 bundle id
     └──────────────────────────────────┘
```

### 2.3 关键设计决策（相对 MVP 与 DESIGN.md 的取舍）

| 决策 | 说明 |
|------|------|
| 保留 arboard 读剪切板 | 跨平台、稳定；`changeCount` 优化列为后续项 |
| 内容 hash 比对检测变化 | 与 MVP 一致；每 500ms 读一次全文，CPU 开销可忽略 |
| `SourceAppResolver` trait + objc2 NSWorkspace | 来源应用检测集中在一个小 unsafe 边界模块，失败优雅降级为 `None` |
| 阻塞线程轮询（非 tokio） | GUI 里监控跑在独立 `std::thread`，经 mpsc 通道推事件；避免 core 依赖异步运行时 |
| GUI 用 egui/eframe 而非 Tauri | 纯 Rust、无 Node/WebView 依赖；代价是观感非原生 |
| 迁移 = 建表 + 按列补齐 | `PRAGMA table_info` + `ALTER TABLE ADD COLUMN`，兼容旧 MVP 数据库（已实测升级成功） |
| core 用 thiserror，应用层用 anyhow | 库返回结构化错误，二进制自行决定呈现 |

### 2.4 数据库 Schema（v0.2）

```sql
CREATE TABLE clipboard_history (
    id            TEXT PRIMARY KEY,        -- UUID
    content_type  TEXT NOT NULL,           -- text/rich_text/html/image/file_list/url/unknown
    content_hash  TEXT NOT NULL,           -- SHA-256，去重键
    text_content  TEXT,
    image_data    BLOB,                    -- 预留（当前未采集）
    file_paths    TEXT,                    -- 预留，JSON 数组
    source_app    TEXT,                    -- 前台应用 bundle id
    byte_size     INTEGER NOT NULL DEFAULT 0,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    pinned        INTEGER NOT NULL DEFAULT 0,  -- 固定条目不被限额清理
    last_used_at  TEXT NOT NULL,           -- RFC 3339
    created_at    TEXT NOT NULL
);
-- 索引：created_at DESC / last_used_at DESC / content_hash / content_type
```

---

## 3. 本次实施内容（已完成）

### Phase R1 —— 核心重构 ✅
- [x] workspace 拆分：core / cli / gui
- [x] 数据模型扩展：收藏、固定、图片/文件字段预留、按字符安全截断的预览
- [x] 存储层：动态参数化查询（搜索/类型/收藏过滤）、LRU 排序、限额清理（数量 + 容量，跳过 pinned）、统计
- [x] 旧库兼容迁移（按列补齐）
- [x] 配置管理：`config.json` 读写 + 默认值合并 + 损坏文件报错不 panic
- [x] 隐私过滤：bundle id 通配符匹配（`*`/`?`），默认忽略 1Password/Keychain 等
- [x] HistoryService：去重 + 限额单点编排
- [x] 监控器重构：`poll_once` 单步可测；来源应用检测（objc2 NSWorkspace）
- [x] 40 个单元测试全部通过；`cargo clippy -D warnings` 干净

### Phase R2 —— egui GUI 原型 ✅
- [x] 后台监控线程 + mpsc 事件通道 + `request_repaint` 实时刷新
- [x] 搜索（防抖 200ms 在服务端过滤）、只看收藏、暂停监控
- [x] 列表行：类型图标、预览、来源、相对时间、大小；双击复制回剪切板
- [x] 删除、收藏切换、清空（带确认对话框）、底部统计状态栏
- [x] 中文字体加载（系统字体候选列表，实测加载 Hiragino Sans GB）

### CLI 同步增强 ✅
`list/ls`（--query/--favorites/--order used）、`search`、`read`、`monitor`、
`get`、`remove/rm`、`favorite`、`pin`、`stats`、`config show|path|init`，
ID 支持 8 位前缀。

---

## 3.5 质量完善轮（v0.3）✅

本轮聚焦质量，四项全部落地：

### 设置面板（GUI，实时生效）
- GUI 新增 `⚙ 设置` 视图：编辑数量上限、容量上限（MB）、轮询间隔、忽略应用列表（增删）；
- 保存即写入 `config.json` 并**热应用**，无需重启：
  - 限额 → `HistoryService::set_limits`（原子量，`record()` 每次读取）；
  - 轮询间隔 + 隐私过滤 → `SharedTuning`（`Arc<RwLock<MonitorTuning>>`），监控线程每轮读取；
- 原「暂停监控」也从独立 `AtomicBool` 并入 `MonitorTuning.paused`，单一事实来源。

### changeCount 轮询优化（macOS）
- 新增 `ChangeCounter` trait + objc2 `NSPasteboard.changeCount` 实现；
- 两级变化检测：changeCount 未变 ⇒ 直接跳过（连内容都不读）；变了才读文本做 hash 比对；
- 非 macOS 平台自动退化为纯 hash 比对（`default_change_counter()` 返回 `None`）；
- 实测返回真实计数；单测用 mock 计数序列验证跳过逻辑。

### 数据导出 / 导入
- `HistoryService::export_json / import_json`（导入逐条走 `record`，自动去重 + 限额）；
- 存储层新增 `list_all()`；CLI 新增 `export <path>` / `import <path>` 子命令；
- 往返单测 + CLI 冒烟（重复导入正确去重为 0 条）。

### 测试扩充
- 新增 5 个单测：限额热更新、changeCount 跳过、隐私热更新、导出导入往返、非法 JSON 报错；
- 覆盖从 40 → 45 个，`cargo clippy -D warnings` 保持干净。

---

## 4. 后续计划

### Phase R3 —— 内容类型扩展（建议下一步）
- [ ] 图片采集：arboard `get_image` → PNG 编码入库；列表缩略图渲染
- [ ] 文件列表采集：`NSPasteboard` file URLs（需 objc2 读 pasteboard 类型）
- [ ] 大对象策略：>10MB 只存缩略图/摘要（DESIGN.md §11）

### Phase R4 —— 交互完善
- [ ] 全局快捷键唤出（`global-hotkey` crate）：快速搜索浮窗
- [ ] 菜单栏托盘（`tray-icon` crate）：最近 N 条 + 暂停/退出
- [ ] 粘贴引擎：写回剪切板 + 模拟 Cmd+V（需辅助功能权限，`core-graphics`/CGEvent）
- [ ] 开机自启（SMAppService / launch agent）

### Phase R5 —— 打磨
- [x] 设置界面（GUI 内编辑 config：限额、间隔、忽略列表）— 见 §3.5
- [x] `changeCount` 检测优化（objc2 读 NSPasteboard，替代每轮读全文）— 见 §3.5
- [x] 数据导出/导入 — 见 §3.5
- [ ] 加密存储选项（敏感内容保护）
- [ ] 打包发布（`cargo bundle` / DMG）

---

## 5. 验证方式

```bash
cargo test --workspace            # 40 个核心单测
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p clipboard-cli -- --help
cargo run -p clipboard-gui        # 桌面应用（后台自动开始监控）
cargo run -q -p clipboard-core --example source_app   # 验证来源应用检测
```
