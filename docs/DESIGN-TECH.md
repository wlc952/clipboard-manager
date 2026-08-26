# 核心骨架 - 详细技术方案 & Agent 开发计划

> 对应设计文档 Phase 1：跑通 监控→存储→列表 全链路

---

## 1. MVP 目标

启动应用后，后台自动记录剪切板文本变化，前端窗口实时展示历史列表。

```
「剪切板变化 → Rust Monitor 捕获 → SQLite 写入 → 前端展示」
```

---

## 2. 详细技术细节

### 2.1 项目初始化

#### Cargo.toml 依赖锁定

```toml
[package]
name = "clipboard-manager"
version = "0.1.0"
edition = "2021"

[lib]
name = "clipboard_manager_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = ["tray-icon"] }
tauri-plugin-opener = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
rusqlite = { version = "0.31", features = ["bundled"] }
uuid = { version = "1", features = ["v4"] }
chrono = { version = "0.4", features = ["serde"] }
sha2 = "0.10"
tokio = { version = "1", features = ["rt-multi-thread", "sync", "time", "macros"] }
log = "0.4"
env_logger = "0.11"
thiserror = "1"
anyhow = "1"
objc2 = "0.5"
objc2-foundation = "0.2"
objc2-app-kit = "0.2"
parking_lot = "0.12"
```

**要点**：
- `edition = "2021"`：Tauri 2 的 proc macro 对 edition 2024 兼容性有问题，先稳定用 2021
- `rusqlite` 用 `bundled` feature，编译时自动编 SQLite，不需要系统安装
- 不引入 `arboard`：MVP 阶段直接用 `objc2` 调 NSPasteboard，减少依赖复杂度

#### Tauri 初始化

```bash
# 安装 Tauri CLI
cargo install tauri-cli --version "^2"

# 在项目根目录初始化前端
npm create vite@latest ui -- --template react-ts
cd ui && npm install @tauri-apps/api @tauri-apps/plugin-opener
```

#### Tauri 配置

`src-tauri/tauri.conf.json`（关键字段）：
```json
{
  "productName": "Clipboard Manager",
  "identifier": "com.clipboard-manager.app",
  "build": {
    "frontendDist": "../ui/dist"
  },
  "app": {
    "windows": [
      {
        "title": "Clipboard Manager",
        "width": 380,
        "height": 560,
        "visible": false,
        "decorations": true,
        "resizable": true
      }
    ],
    "security": {
      "csp": null
    }
  }
}
```

`src-tauri/Cargo.toml`（Tauri 侧）：
```toml
[package]
name = "clipboard-manager"
version = "0.1.0"
edition = "2021"

[lib]
name = "clipboard_manager_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = ["tray-icon"] }
tauri-plugin-opener = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
rusqlite = { version = "0.31", features = ["bundled"] }
uuid = { version = "1", features = ["v4"] }
chrono = { version = "0.4", features = ["serde"] }
sha2 = "0.10"
tokio = { version = "1", features = ["rt-multi-thread", "sync", "time", "macros"] }
log = "0.4"
env_logger = "0.11"
thiserror = "1"
anyhow = "1"
objc2 = "0.5"
objc2-foundation = "0.2"
objc2-app-kit = "0.2"
parking_lot = "0.12"
```

---

### 2.2 数据库模块 (`src/storage/`)

#### 文件：`src/storage/db.rs`

**职责**：SQLite 连接管理、建表、基本 CRUD。

```rust
use rusqlite::{Connection, params};
use std::path::PathBuf;
use parking_lot::Mutex;

pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    pub fn new(app_data_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&app_data_dir)?;
        let db_path = app_data_dir.join("clipboard.db");
        let conn = Connection::open(db_path)?;

        // 开启 WAL 模式，提升并发读写性能
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;

        let db = Self { conn: Mutex::new(conn) };
        db.run_migrations()?;
        Ok(db)
    }

    fn run_migrations(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch("
            CREATE TABLE IF NOT EXISTS clipboard_history (
                id            TEXT PRIMARY KEY,
                content_type  TEXT NOT NULL,
                content_hash  TEXT NOT NULL,
                text_content  TEXT,
                source_app    TEXT,
                byte_size     INTEGER NOT NULL DEFAULT 0,
                last_used_at  TEXT NOT NULL,
                created_at    TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE INDEX IF NOT EXISTS idx_created_at
                ON clipboard_history(created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_content_hash
                ON clipboard_history(content_hash);
        ")?;
        Ok(())
    }

    pub fn insert_item(&self, item: &ClipboardItem) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO clipboard_history
                (id, content_type, content_hash, text_content, source_app, byte_size, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                item.id.to_string(),
                item.content_type.as_str(),
                item.content_hash,
                item.text_content,
                item.source_app,
                item.byte_size as i64,
                item.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_recent(&self, limit: usize) -> Result<Vec<ClipboardItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content_hash, text_content, source_app, byte_size, created_at
             FROM clipboard_history
             ORDER BY created_at DESC
             LIMIT ?1"
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            // ... row → ClipboardItem mapping
        })?;
        // ... collect results
        todo!()
    }

    pub fn find_by_hash(&self, hash: &str) -> Result<Option<ClipboardItem>> {
        // 去重查询
        todo!()
    }

    pub fn update_last_used(&self, id: &str) -> Result<()> {
        // 更新 last_used_at 时间戳
        todo!()
    }

    pub fn delete_oldest_except_pinned(&self, keep_count: usize) -> Result<usize> {
        // 超出数量限制时，删除最旧的非固定条目
        todo!()
    }
}
```

**关键决策**：
- 用 `parking_lot::Mutex<Connection>` 而非 `r2d2` 连接池：SQLite 写操作用互斥锁串行化足够，避免连接池复杂度
- WAL 模式：允许并发读 + 一个写，写不阻塞读
- `text_content` 存储：MVP 只存纯文本，不存 RTF/HTML blob
- 迁移方案：初期用 `CREATE TABLE IF NOT EXISTS` 简单方式，不做复杂版本迁移

#### 文件：`src/storage/mod.rs`

```rust
pub use db::Database;

// MVP 阶段接口
pub trait ClipboardStorage: Send + Sync {
    fn save(&self, item: &ClipboardItem) -> Result<()>;
    fn list(&self, limit: usize) -> Result<Vec<ClipboardItem>>;
    fn deduplicate(&self, hash: &str) -> Result<Option<String>>;  // 返回已有 id 或 None
}
```

---

### 2.3 剪切板监控 (`src/monitor/`)

#### 文件：`src/monitor/poller.rs`

**核心机制**：定时轮询 `NSPasteboard.changeCount`

```rust
use objc2::rc::Retained;
use objc2_foundation::{NSInteger, NSObject};
use objc2_app_kit::NSPasteboard;
use tokio::time::{interval, MissedTickBehavior};
use std::time::Duration;

pub struct ClipboardPoller {
    pb: Retained<NSPasteboard>,
    last_change_count: NSInteger,
    interval_ms: u64,
}

impl ClipboardPoller {
    pub fn new(interval_ms: u64) -> Self {
        unsafe {
            let pb = NSPasteboard::generalPasteboard();
            let last_change_count = pb.changeCount();
            Self { pb, last_change_count, interval_ms }
        }
    }

    pub async fn run(
        &mut self,
        on_change: impl Fn(ClipboardItem) -> Result<()>,
    ) {
        let mut ticker = interval(Duration::from_millis(self.interval_ms));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            ticker.tick().await;
            unsafe {
                let current = self.pb.changeCount();
                if current == self.last_change_count {
                    continue;
                }
                self.last_change_count = current;

                if let Some(item) = self.read_clipboard() {
                    if let Err(e) = on_change(item) {
                        log::error!("处理剪切板变化失败: {}", e);
                    }
                }
            }
        }
    }

    unsafe fn read_clipboard(&self) -> Option<ClipboardItem> {
        // 1. 用 NSPasteboard.stringForType 读纯文本
        // 2. 构造 ClipboardItem
        // 3. SHA-256 hash
        // 4. 获取 source app
        // 5. 返回
        todo!()
    }
}
```

**关键决策**：
- 间隔 500ms：在响应速度与 CPU 占用间折中
- `MissedTickBehavior::Skip`：如果 tick 任务执行时间超过间隔，积压的 tick 直接跳过，不会雪崩
- 用 `changeCount` 判断变化：比读完整内容高效得多
- `unsafe` 块：objc2 的 msg_send! 宏是 unsafe 的，需要集中封装

#### 读取纯文本的 objc 细节

```rust
unsafe fn read_plain_text(pb: &NSPasteboard) -> Option<String> {
    use objc2_foundation::NSString;

    // 对应 NSPasteboardTypeString = "public.utf8-plain-text"
    let string_type = NSString::from_str("public.utf8-plain-text");
    let data = pb.dataForType(&string_type)?;
    let ns_str = NSString::from_utf8_data(&data)?;
    Some(ns_str.to_string())
}
```

#### 获取当前活跃应用

```rust
unsafe fn current_app_bundle_id() -> Option<String> {
    use objc2_app_kit::{NSWorkspace, NSRunningApplication};

    let workspace = NSWorkspace::sharedWorkspace();
    let app = workspace.frontmostApplication()?;
    let bundle_id = app.bundleIdentifier()?;
    Some(bundle_id.to_string())
}
```

---

### 2.4 数据模型 (`src/model.rs`)

```rust
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: Uuid,
    pub content_type: ContentType,
    pub content_hash: String,
    pub text_content: Option<String>,
    pub source_app: Option<String>,
    pub byte_size: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContentType {
    Text,
    #[serde(other)]
    Unknown,
}

impl ContentType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContentType::Text => "text",
            ContentType::Unknown => "unknown",
        }
    }
}

impl ClipboardItem {
    pub fn new_text(text: String, source_app: Option<String>) -> Self {
        use sha2::{Sha256, Digest};
        let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
        Self {
            id: Uuid::new_v4(),
            content_type: ContentType::Text,
            content_hash: hash,
            byte_size: text.len() as u64,
            text_content: Some(text),
            source_app,
            created_at: Utc::now(),
        }
    }

    /// 截断用于列表展示的预览文本
    pub fn preview(&self, max_len: usize) -> &str {
        match &self.text_content {
            Some(t) => {
                let single_line = t.lines().next().unwrap_or("");
                if single_line.len() > max_len {
                    &single_line[..max_len]
                } else {
                    single_line
                }
            }
            None => "",
        }
    }
}
```

---

### 2.5 应用状态管理 (`src/app_state.rs`)

```rust
use std::sync::Arc;
use tokio::sync::broadcast;
use crate::model::ClipboardItem;
use crate::storage::Database;

pub struct AppState {
    pub db: Arc<Database>,
    pub event_tx: broadcast::Sender<AppEvent>,
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    NewItem(ClipboardItem),
    MonitorStatus(bool),
}

impl AppState {
    pub fn new(db: Database) -> Self {
        let (event_tx, _) = broadcast::channel::<AppEvent>(256);
        Self {
            db: Arc::new(db),
            event_tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.event_tx.subscribe()
    }
}
```

**广播通道设计**：
- `broadcast::channel(256)`：容量 256，够缓存几秒内的高速复制操作
- 事件接收用 `subscribe()` 订阅模式，方便多个监听者（前端刷新 + 日志等）

---

### 2.6 Tauri 命令层 (`src/commands.rs`)

```rust
use tauri::State;
use crate::app_state::AppState;
use crate::model::ClipboardItem;

#[tauri::command]
pub fn list_items(state: State<AppState>, limit: Option<usize>) -> Result<Vec<ClipboardItem>, String> {
    state.db.list_recent(limit.unwrap_or(50))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_item(state: State<AppState>, id: String) -> Result<Option<ClipboardItem>, String> {
    state.db.get_by_id(&id)
        .map_err(|e| e.to_string())
}
```

---

### 2.7 主入口 (`src/lib.rs` & `src/main.rs`)

#### `src/main.rs`
```rust
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    clipboard_manager_lib::run();
}
```

#### `src/lib.rs`
```rust
mod model;
mod storage;
mod monitor;
mod commands;
mod app_state;

use app_state::AppState;
use monitor::ClipboardPoller;
use tauri::Manager;
use std::sync::Arc;

pub fn run() {
    env_logger::init();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir()
                .expect("无法获取应用数据目录");

            let db = storage::Database::new(app_data_dir)
                .expect("数据库初始化失败");

            let state = AppState::new(db);
            app.manage(state);

            // 启动剪切板轮询（在后台 tokio 任务中）
            let app_handle = app.handle().clone();
            let db_for_monitor = app_handle.state::<AppState>().db.clone();
            let event_tx = app_handle.state::<AppState>().event_tx.clone();

            tauri::async_runtime::spawn(async move {
                // 获取 Tauri 窗口，用于后续显示
                let window = app_handle.get_webview_window("main").unwrap();

                let mut poller = ClipboardPoller::new(500);
                poller.run(move |item| {
                    // 1. 存到数据库
                    db_for_monitor.save(&item)?;
                    // 2. 广播事件
                    let _ = event_tx.send(app_state::AppEvent::NewItem(item.clone()));
                    // 3. 通知前端
                    let _ = window.emit("clipboard-changed", &item);
                    Ok(())
                }).await;
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_items,
            commands::get_item,
        ])
        .run(tauri::generate_context!())
        .expect("启动失败");
}
```

---

### 2.8 前端 (`ui/src/`)

#### 类型定义 `ui/src/types.ts`
```typescript
export interface ClipboardItem {
  id: string;
  content_type: "Text" | "Unknown";
  text_content: string | null;
  source_app: string | null;
  byte_size: number;
  created_at: string;
}

export type AppEvent =
  | { type: "NewItem"; data: ClipboardItem }
  | { type: "MonitorStatus"; data: boolean };
```

#### 主页面 `ui/src/App.tsx`
```tsx
import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ClipboardItem } from "./types";

function App() {
  const [items, setItems] = useState<ClipboardItem[]>([]);

  useEffect(() => {
    // 初始加载
    invoke<ClipboardItem[]>("list_items", { limit: 50 }).then(setItems);

    // 监听实时变化
    const unlisten = listen<ClipboardItem>("clipboard-changed", (event) => {
      setItems((prev) => {
        // 去重后插到头部
        const filtered = prev.filter((i) => i.id !== event.payload.id);
        return [event.payload, ...filtered].slice(0, 100);
      });
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  return (
    <div className="app">
      <h2>Clipboard History</h2>
      <ul className="item-list">
        {items.map((item) => (
          <li key={item.id} className="item">
            <span className="item-preview">
              {preview(item.text_content ?? "", 80)}
            </span>
            <span className="item-meta">
              {formatBytes(item.byte_size)} · {item.source_app}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function preview(text: string, maxLen: number): string {
  const line = text.split("\n")[0] ?? "";
  return line.length > maxLen ? line.slice(0, maxLen) + "…" : line;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes}B`;
  if (bytes < 1048576) return `${(bytes / 1024).toFixed(1)}KB`;
  return `${(bytes / 1048576).toFixed(1)}MB`;
}

export default App;
```

#### 样式 `ui/src/App.css`（关键部分）
```css
.app { padding: 16px; font-family: -apple-system, sans-serif; }
.item-list { list-style: none; padding: 0; margin: 0; }
.item {
  padding: 8px 12px;
  border-bottom: 1px solid #eee;
  cursor: pointer;
}
.item:hover { background: #f0f0f0; }
.item-preview {
  display: block;
  font-size: 13px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.item-meta {
  display: block;
  font-size: 11px;
  color: #999;
  margin-top: 2px;
}
```

---

### 2.9 性能注意事项

| 关注点           | 措施                                          |
|-----------------|-----------------------------------------------|
| 轮询 CPU 占用    | 500ms 间隔 + `changeCount` 轻量判断，< 0.5% CPU  |
| SQLite 写阻塞   | WAL 模式，写不阻塞读                            |
| 前端列表渲染     | MVP 限制展示 100 条，后期再引入虚拟滚动           |
| 内存泄漏        | `broadcast` 通道 lag 时丢弃旧数据，不无限积累      |
| 大文本          | 限制 `text_content` 10KB，超过截断存摘要          |

---

## 3. Agent 开发计划

以下任务按依赖关系排列，标注可并行和串行。

```
任务依赖图：

T1 ─┬─ T2 ─┬─ T4 ─ T6 ─ T8（测试验证）
    │      │
    │      └─ T5 ─ T7
    │
    └─ T3 ───────── T7
```

### 阶段总览

| 批次  | 任务                          | 并行度 | 预估复杂度 |
|------|-------------------------------|--------|-----------|
| A    | T1: Tauri 项目骨架            | 串行先行 | 中        |
| B    | T2 + T3                       | 2 并行  | 中 + 中   |
| C    | T4 + T5                       | 2 并行  | 中 + 中   |
| D    | T6                           | 单独    | 中        |
| E    | T7 + T8                       | 2 并行  | 中 + 中   |

---

### T1: Tauri 项目脚手架搭建

- **描述**：在当前 Rust 项目中集成 Tauri 2，创建前端 Vite+React 项目，确保 `cargo tauri dev` 能跑通
- **文件范围**：
  - `Cargo.toml` → 改为 workspace 结构或保持单体（推荐保持单体，Tauri 侧 Cargo.toml 在 `src-tauri/`）
  - 新建 `src-tauri/` 目录，含 `Cargo.toml`、`tauri.conf.json`、`build.rs`、`src/lib.rs`、`src/main.rs`
  - 新建 `ui/` 目录（Vite + React + TypeScript）
  - 更新根 `.gitignore` 增加 `node_modules/`、`dist/`
- **验收标准**：`cargo tauri dev` 不报错，看到一个空白的 Tauri 窗口
- **依赖**：无
- **预计产出**：可运行的应用空壳

---

### T2: 数据模型 + SQLite 存储层

- **描述**：定义 `ClipboardItem` 数据模型，实现 SQLite 数据库模块（建表、CURD、去重查询）
- **文件范围**：
  - `src-tauri/src/model.rs`
  - `src-tauri/src/storage/mod.rs`
  - `src-tauri/src/storage/db.rs`
- **细节**：
  - 实现 `Database::new()` + `run_migrations()`
  - 实现 `insert_item()`、`list_recent()`、`find_by_hash()`、`update_last_used()`
  - 写单元测试 `#[cfg(test)]` 验证 CRUD 逻辑
- **验收标准**：`cargo test --lib` 通过，能插入/查询/去重
- **依赖**：T1 完成（需要 `rusqlite` 依赖已在 Cargo.toml）

---

### T3: NSPasteboard 封装层

- **描述**：独立封装 macOS NSPasteboard 读写操作，不依赖数据库和 Tauri，可独立测试
- **文件范围**：
  - `src-tauri/src/monitor/mod.rs`
  - `src-tauri/src/monitor/pasteboard.rs`
- **细节**：
  - `read_plain_text()` — 读纯文本
  - `get_change_count()` — 获取 changeCount
  - `current_app_bundle_id()` — 获取前台应用 bundle ID
  - 所有方法在 `unsafe` 下，写好 Safety 注释说明
- **验收标准**：写一个简单的集成测试，手动运行验证能读到剪切板文本
- **依赖**：T1 完成（需要 `objc2` 依赖）

---

### T4: 剪切板轮询器

- **描述**：用 tokio 定时任务轮询 changeCount，变化时读取内容并通过回调传递
- **文件范围**：
  - `src-tauri/src/monitor/poller.rs`
- **细节**：
  - `ClipboardPoller::new()` 初始化
  - `run()` — tokio loop + ticker
  - `read_clipboard()` — 调用 T3 的 pasteboard 方法 + 构造 `ClipboardItem`
  - `on_change` 回调签名：`Fn(ClipboardItem) -> Result<()>`
- **验收标准**：bin 测试能启动轮询，终端打印剪切板变化
- **依赖**：T2（需要 `ClipboardItem`）+ T3（需要 pasteboard 方法）

---

### T5: Tauri 状态管理 + 事件系统

- **描述**：AppState 封装，broadcast 事件广播，Tauri managed state 注册
- **文件范围**：
  - `src-tauri/src/app_state.rs`
- **细节**：
  - `AppEvent` enum
  - `AppState::new(db)` + `subscribe()`
  - `impl tauri::Manager` 相关
- **验收标准**：单元测试能 subscribe 并收到事件
- **依赖**：T2（需要 Database 类型）

---

### T6: Tauri Commands

- **描述**：实现前端调用的 `#[tauri::command]` 函数
- **文件范围**：
  - `src-tauri/src/commands.rs`
- **细节**：
  - `list_items(limit)` — 查数据库
  - `get_item(id)` — 查单条
- **验收标准**：前端 `invoke("list_items")` 能拿到数据
- **依赖**：T2（Database）+ T5（AppState managed state）

---

### T7: 前端列表页面 + 实时更新

- **描述**：React 页面展示剪切板历史列表，监听 `clipboard-changed` 事件实时更新
- **文件范围**：
  - `ui/src/App.tsx`
  - `ui/src/App.css`
  - `ui/src/types.ts`
- **细节**：
  - 初始加载 `invoke("list_items")`
  - `listen("clipboard-changed")` 实时插入头部
  - 文本截断展示、字节格式化
- **验收标准**：复制文本后在窗口看到新条目出现在列表顶部
- **依赖**：T6（需要 commands 可用）

---

### T8: 集成测试 & 端到端验证

- **描述**：验证全链路：复制 → 监控捕获 → 数据库存储 → 前端展示
- **测试方法**：
  1. 启动 `cargo tauri dev`
  2. 复制一段文本
  3. 观察 Tauri 窗口是否出现新条目
  4. 复制相同文本 → 确认不会重复插入（去重生效）
  5. 从不同应用复制 → 确认 source_app 正确显示
- **验收标准**：以上 5 步全部通过
- **依赖**：T1-T7 全部完成

---

## 4. Agent 执行策略

### 推荐 Agent 编排

```
第一轮（等 T1）:
  用户确认 T1 完成 → 进入下一轮

第二轮（并行 2 agents）:
  Agent-A 执行 T2（存储层）
  Agent-B 执行 T3（Pasteboard 封装）
  等待两者完成

第三轮（并行 2 agents）:
  Agent-C 执行 T4（轮询器）
  Agent-D 执行 T5（状态管理）
  等待两者完成

第四轮（单 agent）:
  Agent-E 执行 T6（Commands）

第五轮（并行 2 路）:
  Agent-F 执行 T7（前端）
  Agent-G 执行 T8（集成测试，需等 T7 完成较快的部分后验证）

或者第五轮改为：
  Agent-F 执行 T7（前端）
  用户手动验收 T8
```

### 每个 Agent 的 prompt 结构

```markdown
## 任务：T2 - 数据模型 + SQLite 存储层

### 上下文
我们在开发 macOS 剪切板管理器，Tauri 2 + Rust + React。
项目结构：src-tauri/src/ 下放 Rust 代码，ui/ 下放前端代码。

### 要求
1. 创建 `src-tauri/src/model.rs`，定义 ClipboardItem 和 ContentType
2. 创建 `src-tauri/src/storage/db.rs`，实现 SQLite 数据库初始化 + CRUD
3. 创建 `src-tauri/src/storage/mod.rs`，导出 Database 和相关 trait

### 技术约束
- 用 rusqlite bundled feature
- 表结构见设计文档 2.2 节
- 用 parking_lot::Mutex 包裹 Connection
- 写 #[cfg(test)] 单元测试
- 操作完成后 cargo test --lib 确认通过

### 文件
- 新建：src-tauri/src/model.rs
- 新建：src-tauri/src/storage/mod.rs
- 新建：src-tauri/src/storage/db.rs
```

### 开发用时预估

| 任务 | 预计耗时 | 风险点                          |
|------|---------|---------------------------------|
| T1   | 30min   | Tauri 2 版本兼容、依赖冲突       |
| T2   | 40min   | SQLite 绑定、WAL 模式配置        |
| T3   | 45min   | objc2 API 熟悉成本、unsafe 边界  |
| T4   | 35min   | tokio + objc unsafe 混用        |
| T5   | 20min   | Tauri managed state 模式        |
| T6   | 20min   | 简单的 command 桥接              |
| T7   | 45min   | React 状态管理、事件监听         |
| T8   | 20min   | 手动 E2E 验证                   |
| **合计** | **~4.5h** |                             |
