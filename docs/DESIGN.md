# Clipboard Manager — 设计文档

## 1. 概述

一款 macOS 原生剪切板管理器，后台监控剪切板变化，记录历史，支持快捷键唤出搜索/粘贴界面。

### 核心功能
- 自动记录剪切板历史（文本、图片、文件）
- 全局快捷键唤出搜索浮窗，快速选择历史条目并粘贴
- 菜单栏常驻图标，可查看/清理历史
- 隐私保护：忽略指定应用（如密码管理器）
- 持久化存储，重启后历史不丢失

---

## 2. 技术选型

| 领域       | 方案                          | 理由 |
|-----------|-------------------------------|------|
| 语言       | Rust (edition 2024)           | 性能好、内存安全、已有项目骨架 |
| UI 框架    | Tauri v2 + React              | 跨平台能力、UI 开发效率高、Rust 后端无缝集成 |
| 剪切板读写  | `arboard` + macOS `NSPasteboard` | arboard 处理通用场景，macOS 专有 API 处理富文本/文件 |
| 全局热键   | `tauri-plugin-global-shortcut` | Tauri 生态插件，API 成熟 |
| 数据存储   | SQLite (`rusqlite`)           | 轻量、可靠、支持复杂查询 |
| 配置管理   | `serde` + `serde_json`        | Rust 社区标准 |
| 异步运行时  | `tokio`                       | 异步任务调度（剪切板轮询、后台清理） |

---

## 3. 架构总览

```
┌──────────────────────────────────────────────────────────┐
│                    前端 (React)                           │
│  ┌──────────────┐  ┌──────────────┐  ┌────────────────┐ │
│  │ Menu Bar     │  │ Search Popup │  │ Settings Page  │ │
│  │ Panel        │  │ (Quick Pick) │  │                │ │
│  └──────────────┘  └──────────────┘  └────────────────┘ │
├──────────────────────────────────────────────────────────┤
│               Tauri 桥接层 (invoke/event)                 │
├──────────────────────────────────────────────────────────┤
│                 Rust 后端 (src/)                          │
│                                                          │
│  ┌──────────────────────────────────────────────────┐   │
│  │             Application Layer                     │   │
│  │  ┌────────────┐  ┌────────────┐  ┌────────────┐  │   │
│  │  │ Hotkey     │  │ Paste      │  │ Privacy     │  │   │
│  │  │ Manager    │  │ Engine     │  │ Filter      │  │   │
│  │  └────────────┘  └────────────┘  └────────────┘  │   │
│  ├──────────────────────────────────────────────────┤   │
│  │              Domain Layer                         │   │
│  │  ┌────────────┐  ┌────────────┐  ┌────────────┐  │   │
│  │  │ Clipboard  │  │ History    │  │ Content     │  │   │
│  │  │ Monitor    │  │ Service    │  │ Types       │  │   │
│  │  └────────────┘  └────────────┘  └────────────┘  │   │
│  ├──────────────────────────────────────────────────┤   │
│  │           Infrastructure Layer                    │   │
│  │  ┌────────────┐  ┌────────────┐  ┌────────────┐  │   │
│  │  │ Storage    │  │ Config     │  │ macOS APIs  │  │   │
│  │  │ (SQLite)   │  │ Manager    │  │ (FFI/objc)  │  │   │
│  │  └────────────┘  └────────────┘  └────────────┘  │   │
│  └──────────────────────────────────────────────────┘   │
└──────────────────────────────────────────────────────────┘
```

---

## 4. 模块详细设计

### 4.1 Clipboard Monitor（剪切板监控器）

**职责**：持续监控系统剪切板，检测变化后触发处理。

```
┌─ 定时轮询 (500ms 间隔) ──────────────────────────┐
│  poll_change_count() → changeCount 变了？        │
│    ├── 是 → read_clipboard() → 解析内容类型        │
│    │         → 去重判断 (hash 比对)                 │
│    │         → 存入 Storage                         │
│    │         → emit "clipboard-changed" 事件        │
│    └── 否 → skip                                  │
└─────────────────────────────────────────────────┘
```

**关键数据结构**：
```rust
struct ClipboardMonitor {
    last_change_count: i64,
    polling_interval: Duration,
    storage: Arc<dyn Storage>,
    privacy_filter: Arc<PrivacyFilter>,
}

struct ClipboardItem {
    id: Uuid,
    content_type: ContentType,
    content_hash: String,       // SHA-256 去重
    text_content: Option<String>,
    image_data: Option<Vec<u8>>,
    file_paths: Option<Vec<String>>,
    source_app_bundle_id: Option<String>,
    byte_size: u64,
    created_at: DateTime<Utc>,
}
```

**关键实现细节**：
- 用 `NSPasteboard.general.changeCount` 检测变化（比轮询内容高效）
- 对内容做 SHA-256 哈希，相同 hash 不重复存储，只更新 `last_used_at`
- 读取时检测来源应用（`NSWorkspace.frontmostApplication.bundleIdentifier`）

### 4.2 History Service（历史记录服务）

**职责**：管理剪切板历史记录的增删查。

```
提供接口：
  list(filter: ListFilter) → Vec<ClipboardItem>
  get_by_id(id: Uuid) → Option<ClipboardItem>
  delete(id: Uuid)
  clear_all()
  search(query: String) → Vec<ClipboardItem>
  get_stats() → HistoryStats
```

**数据流**：
```
Monitor → HistoryService.insert(item)
                │
                ├─ 去重 (hash)
                ├─ 写入 SQLite
                ├─ 更新 LRU 内存缓存
                ├─ 检查数量上限 → 超出则删除最旧
                └─ 检查容量上限 → 超出则删除最旧图片/文件条目
```

**数量/容量限制**：
- 默认 500 条（可在设置中更改）
- 默认 50MB 总存储容量（避免图片占满磁盘）

### 4.3 Content Types（内容类型系统）

```rust
enum ContentType {
    Text,           // 纯文本
    RichText,       // RTF / attributed string
    Html,           // HTML
    ImagePng,       // PNG 图片
    ImageTiff,      // TIFF 图片
    FileList,       // 文件路径列表
    Url,            // URL（自动识别）
    Unknown,        // 未识别类型
}
```

**内容提取流程**：
```
read_clipboard() →
  1. 检查 pasteboard 中可用的类型
  2. 按优先级匹配：Text > RichText > Html > Image > FileList
  3. 提取内容并生成 hash
  4. 如果内容超过阈值（图片 > 10MB），标记为大对象，单独管理
```

### 4.4 Hotkey Manager（热键管理器）

**职责**：注册/注销全局快捷键，触发前台弹窗。

```rust
struct HotkeyManager {
    registered_hotkeys: HashMap<String, HotkeyConfig>,
}

struct HotkeyConfig {
    key_combo: String,        // "Cmd+Shift+V"
    action: HotkeyAction,
}

enum HotkeyAction {
    ToggleQuickPick,
    PasteLastItem,
    ToggleMute,              // 暂停监控
}
```

**快捷键设计**：
| 快捷键              | 功能             |
|--------------------|-----------------|
| Cmd+Shift+V        | 唤出搜索浮窗（可自定义） |
| Cmd+Shift+Option+V | 粘贴上一条       |
| Cmd+Shift+Option+M | 暂停/恢复监控    |

**实现方案**：使用 `tauri-plugin-global-shortcut` 注册全局快捷键，监听触发事件后通过 Tauri event 通知前端显示/隐藏窗口。

### 4.5 Paste Engine（粘贴引擎）

**职责**：将用户选中的历史条目写入剪切板，并模拟粘贴。

```
用户选择条目 → PasteEngine
  1. 获取条目的原始内容
  2. 写入 NSPasteboard.general（支持多种类型）
  3. 模拟 Cmd+V 按键 (CGEvent 或 Accessibility API)
  4. 如果模拟粘贴失败 → 仅复制到剪切板，弹通知提示用户手动粘贴
```

**粘贴数据类型优先级**：
```
原始类型 > 降级类型
  例如：RichText 原始存在 → 写入 RTF + plainText 两种类型
       如果是 Image → 写入 TIFF + PNG
       如果是 FileList → 写入 file URLs
```

### 4.6 Privacy Filter（隐私过滤器）

**职责**：根据规则过滤敏感剪切板内容。

```rust
struct PrivacyFilter {
    ignored_apps: HashSet<String>,  // bundle IDs
    // 未来可扩展：正则规则匹配内容
}
```

**工作流程**：
```
Monitor 检测到剪切板变化
  → 获取 frontmostApp.bundleIdentifier
  → 在 ignored_apps 中？→ 跳过，不记录
  → 不在 → 继续正常流程
```

**默认忽略列表**：
- `com.apple.keychainaccess`
- `com.agilebits.onepassword*` (1Password)
- `com.1password.1password`
- 用户可在设置中自定义

### 4.7 Storage Layer（存储层）

**SQLite 表设计**：

```sql
CREATE TABLE clipboard_history (
    id            TEXT PRIMARY KEY,          -- UUID
    content_type  TEXT NOT NULL,             -- "text", "image_png", "file_list" ...
    content_hash  TEXT NOT NULL,             -- SHA-256 hex
    text_content  TEXT,                      -- 文本内容 (或 RTF/HTML 源码)
    image_blob    BLOB,                      -- 图片二进制数据
    file_paths    TEXT,                      -- JSON 数组: ["/path/to/file1", ...]
    source_app    TEXT,                      -- bundle ID
    byte_size     INTEGER NOT NULL DEFAULT 0,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    last_used_at  TEXT NOT NULL,             -- ISO 8601
    created_at    TEXT NOT NULL DEFAULT (datetime('now')),
    pinned        INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_history_created_at ON clipboard_history(created_at DESC);
CREATE INDEX idx_history_content_type ON clipboard_history(content_type);
CREATE INDEX idx_history_content_hash ON clipboard_history(content_hash);
```

**数据库操作封装**：
```rust
trait Storage {
    fn insert(&self, item: &ClipboardItem) -> Result<()>;
    fn get(&self, id: &Uuid) -> Result<Option<ClipboardItem>>;
    fn list(&self, filter: ListFilter) -> Result<Vec<ClipboardItem>>;
    fn search(&self, query: &str) -> Result<Vec<ClipboardItem>>;
    fn delete(&self, id: &Uuid) -> Result<()>;
    fn clear(&self) -> Result<()>;
    fn update_last_used(&self, id: &Uuid) -> Result<()>;
    fn get_stats(&self) -> Result<StorageStats>;
}
```

### 4.8 Config Manager（配置管理）

**配置文件位置**：`~/.config/clipboard-manager/config.json`

```json
{
  "general": {
    "max_history_items": 500,
    "max_storage_bytes": 52428800,
    "polling_interval_ms": 500,
    "launch_at_login": true
  },
  "hotkeys": {
    "quick_pick": "Cmd+Shift+V",
    "paste_last": "Cmd+Shift+Option+V"
  },
  "privacy": {
    "ignored_apps": [
      "com.apple.keychainaccess"
    ],
    "mute_on_app_switch": false
  },
  "ui": {
    "theme": "system",
    "preview_lines": 3,
    "window_position": "cursor"
  }
}
```

---

## 5. Tauri 前端设计

### 5.1 Quick Pick 搜索浮窗

```
┌─────────────────────────────────────┐
│  🔍 [搜索框: 输入过滤...          ]  │
├─────────────────────────────────────┤
│  ┌─📝 ──────────────────────────┐  │
│  │  用户选中的某段文本...        │  │  ← 高亮选中
│  │  2分钟前 · Safari            │  │
│  ├──────────────────────────────┤  │
│  │  📋 https://github.com/...   │  │
│  │  5分钟前 · Terminal          │  │
│  ├──────────────────────────────┤  │
│  │  🖼️ image_2026.png (245KB)   │  │
│  │  10分钟前 · Finder           │  │
│  └──────────────────────────────┘  │
├─────────────────────────────────────┤
│  Enter=粘贴  Cmd+C=复制  Del=删除   │
│  Cmd+1~9=快速选择  Esc=关闭         │
└─────────────────────────────────────┘
```

### 5.2 Menu Bar 面板

```
┌────────────────────────┐
│  最近 5 条              │
│  ─────────────────────  │
│  📝 某段文本...         │
│  📋 URL...              │
│  🖼️ 图片 (245KB)        │
│  ─────────────────────  │
│  打开 Quick Pick    ⌘V  │
│  清空历史               │
│  暂停监控               │
│  偏好设置...            │
│  退出                   │
└────────────────────────┘
```

### 5.3 Tauri 命令接口

```rust
#[tauri::command]  // 前端 invoke 调用
fn list_clipboard(query: String, offset: usize, limit: usize) -> Vec<ClipboardItemDto>
fn search_clipboard(query: String) -> Vec<ClipboardItemDto>
fn paste_item(id: String) -> Result<()>
fn delete_item(id: String) -> Result<()>
fn clear_history() -> Result<()>
fn get_config() -> Config
fn save_config(config: Config) -> Result<()>
fn get_stats() -> HistoryStats
fn toggle_monitor(enabled: bool)
```

---

## 6. 事件系统

| 事件名                    | 方向         | 说明                     |
|--------------------------|-------------|--------------------------|
| `clipboard-changed`      | Back → Front | 剪切板有新内容，前端更新列表   |
| `monitor-status-changed` | Back → Front | 监控暂停/恢复通知           |
| `show-quick-pick`        | Back → Front | 快捷键触发，前端显示搜索窗    |
| `hide-quick-pick`        | Front → Back | 用户关闭窗口               |
| `item-pasted`            | Front → Back | 用户粘贴了某个条目          |
| `config-changed`         | Front → Back | 用户修改了配置             |

---

## 7. 数据流总览

```
                    ┌──────────────┐
                    │  快捷键触发   │
                    └──────┬───────┘
                           │
  ┌──────────┐      ┌──────▼───────┐      ┌──────────────┐
  │ NSPboard │◄─────│ Paste Engine │◄─────│ 前端 Quick   │
  │ (系统)    │      └──────────────┘      │ Pick 浮窗     │
  └────┬─────┘                             └──────┬───────┘
       │                                          │
  ┌────▼────────┐                         ┌──────▼───────┐
  │ Clipboard   │──── 新条目 ──────────►  │ Tauri        │
  │ Monitor     │    (事件推送)           │ Commands     │
  └────┬────────┘                         └──────┬───────┘
       │                                          │
  ┌────▼────────┐                         ┌──────▼───────┐
  │ Privacy     │                         │ History      │
  │ Filter      │                         │ Service      │
  └────┬────────┘                         └──────┬───────┘
       │                                          │
  ┌────▼─────────────────────────────────────┬────▼───────┐
  │              Storage (SQLite)            │  Config    │
  └──────────────────────────────────────────┴────────────┘
```

---

## 8. 目录结构

```
clipboard-manager/
├── Cargo.toml
├── DESIGN.md                  ← 本文档
├── src/
│   ├── main.rs                # Tauri 入口
│   ├── lib.rs                 # 库入口，注册 commands
│   ├── monitor/
│   │   ├── mod.rs
│   │   ├── pasteboard.rs      # NSPasteboard 封装
│   │   └── poller.rs          # 轮询逻辑
│   ├── history/
│   │   ├── mod.rs
│   │   └── service.rs         # 历史记录 CRUD
│   ├── content/
│   │   ├── mod.rs
│   │   └── types.rs           # ContentType + 解析/提取
│   ├── paste/
│   │   ├── mod.rs
│   │   └── engine.rs          # 粘贴引擎
│   ├── privacy/
│   │   ├── mod.rs
│   │   └── filter.rs          # 隐私过滤
│   ├── hotkey/
│   │   ├── mod.rs
│   │   └── manager.rs         # 快捷键管理
│   ├── storage/
│   │   ├── mod.rs
│   │   ├── db.rs              # SQLite 操作
│   │   └── migrations.rs      # 数据库迁移
│   ├── config/
│   │   ├── mod.rs
│   │   └── manager.rs         # 配置读写
│   └── commands.rs            # Tauri #[tauri::command]
├── ui/                        # React 前端
│   ├── package.json
│   ├── src/
│   │   ├── main.tsx
│   │   ├── App.tsx
│   │   ├── components/
│   │   │   ├── QuickPick.tsx   # 搜索浮窗主组件
│   │   │   ├── ItemList.tsx    # 条目列表
│   │   │   ├── ItemPreview.tsx # 条目预览
│   │   │   ├── SearchBar.tsx   # 搜索框
│   │   │   ├── MenuPanel.tsx   # 菜单栏面板
│   │   │   └── Settings.tsx    # 设置页面
│   │   ├── hooks/
│   │   │   ├── useClipboardHistory.ts
│   │   │   └── useHotkey.ts
│   │   └── styles/
│   │       └── global.css
│   └── index.html
└── tests/
    └── integration/
```

---

## 9. 开发阶段规划

### Phase 1: 核心骨架（MVP）
- [x] Cargo 项目初始化
- [ ] Tauri 项目初始化，Rust + React 骨架能跑
- [ ] SQLite 数据库初始化 + 基本 CRUD
- [ ] 剪切板监控轮询 + 文本内容读取
- [ ] 最简前端：启动后在窗口里看到剪切板历史列表

### Phase 2: 交互功能
- [ ] 全局快捷键接入
- [ ] Quick Pick 浮窗 UI（搜索、选择、粘贴）
- [ ] 粘贴引擎（写入剪切板 + 模拟粘贴）
- [ ] 菜单栏图标 + 面板

### Phase 3: 完善
- [ ] 丰富内容类型支持（图片、文件、RTF）
- [ ] 隐私过滤器
- [ ] 设置页面（快捷键自定义、忽略应用等）
- [ ] 去重逻辑
- [ ] 启动项配置

### Phase 4: 打磨
- [ ] 性能优化（大图片处理、缓存策略）
- [ ] 错误处理 + 日志
- [ ] 单元测试 + 集成测试
- [ ] 打包发布（DMG 安装包）

---

## 10. 关键依赖 (Cargo.toml)

```toml
[dependencies]
tauri = { version = "2", features = ["tray-icon"] }
tauri-plugin-global-shortcut = "2"
tauri-plugin-shell = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
rusqlite = { version = "0.31", features = ["bundled"] }
uuid = { version = "1", features = ["v4"] }
chrono = { version = "0.4", features = ["serde"] }
sha2 = "0.10"
tokio = { version = "1", features = ["full"] }
arboard = "3"
objc2 = "0.5"
objc2-foundation = "0.2"
objc2-app-kit = "0.2"
log = "0.4"
env_logger = "0.11"
thiserror = "1"
anyhow = "1"
```

---

## 11. 注意事项

### 安全与权限
- **辅助功能权限**：模拟 Cmd+V 需要 Accessibility 权限，需引导用户开启
- **沙盒**：如果计划上架 App Store，需注意沙盒限制（`com.apple.security.temporary-exception-pasteboard`）
- **明文存储**：剪切板历史可能包含密码、密钥等，需提醒用户注意隐私

### 性能
- 图片超过 10MB 不存储完整数据，改为存储缩略图 + 引用
- SQLite 查询使用索引，避免全表扫描
- 前端列表使用虚拟滚动（如 react-window），应对大量条目

### 兼容性
- 目标 macOS >= 13.0 (Ventura)
- 支持 Apple Silicon (arm64) 和 Intel (x86_64)
