# 剪切板管理器 · Rust 初学者学习指南

> 面向 Rust 新手的项目导读。本文不讲 Rust 语法本身（那请看《The Rust Programming Language》），
> 而是带你**借着这个真实项目**，把「所有权、trait、错误处理、并发、测试」这些核心概念串起来，
> 知道它们在工程里**长什么样、为什么这么写**。

---

## 1. 这是什么项目？

一个 macOS 剪切板管理器：后台监控剪切板变化 → 去重后存入 SQLite → 在 GUI（或 CLI）里搜索、收藏、复制历史。

它「麻雀虽小，五脏俱全」，几乎覆盖了 Rust 工程化的所有常见场景：

| 你会接触到的 | 对应代码位置 |
|---|---|
| Cargo 工作区（多 crate 组织） | 根 `Cargo.toml` |
| 领域建模（struct / enum） | `core/src/model.rs` |
| trait 抽象与动态分发 | `core/src/storage/mod.rs`、`core/src/monitor/source.rs` |
| 错误处理（thiserror / anyhow / `?`） | `core/src/error.rs`、`cli/src/main.rs` |
| SQLite 持久化 | `core/src/storage/db.rs` |
| 序列化 / 配置 | `core/src/config/`、导出导入 |
| 并发：线程 + 通道 + 原子量 + 读写锁 | `core/src/monitor/poller.rs`、`gui/src/main.rs` |
| 单元测试与依赖注入（mock） | `core/src/monitor/poller.rs` 底部 `mod tests` |
| 条件编译与 FFI（objc2） | `core/src/monitor/source.rs` |
| egui 即时模式 GUI | `gui/src/main.rs` |

**为什么适合初学者**：核心库 `clipboard-core` 刻意不依赖任何 UI 框架，逻辑都能用纯单元测试验证——你可以放心改、放心跑 `cargo test`，立刻看到对错。

---

## 2. 先跑起来

```bash
cargo run -p clipboard-gui          # 桌面应用（推荐先看这个）
cargo run -p clipboard-cli -- list  # 命令行
cargo test --workspace              # 跑全部 45 个测试
cargo clippy --workspace --all-targets -- -D warnings  # 静态检查
```

> 小提示：`-p` 是 `--package` 缩写，在 workspace 里指定要运行哪个 crate。

建议的学习顺序：**先读 `core`（纯逻辑）→ 再读 `cli`（薄壳）→ 最后读 `gui`（含并发与 UI）**。

---

## 3. 项目结构导读

```
clipboard-manager/
├── Cargo.toml          # workspace 根：声明成员 + 统一依赖版本
├── core/               # clipboard-core —— 纯核心引擎（无 UI 依赖，可独立测试）★ 重点
│   └── src/
│       ├── lib.rs      # 模块声明 + 再导出（对外的「门面」）
│       ├── error.rs    # 统一错误类型 CoreError
│       ├── model.rs    # 领域模型：ClipboardItem / ContentType / ItemSummary
│       ├── config/     # 配置读写（serde + 默认值合并）
│       ├── privacy/    # 隐私过滤（bundle id 通配符匹配）
│       ├── history/    # HistoryService：去重 + 限额编排（业务核心）
│       ├── monitor/    # 监控：读剪切板、来源解析、轮询、changeCount
│       └── storage/    # ClipboardStorage trait + SQLite 实现
├── cli/                # clipboard-cli —— 命令行薄壳（clap + anyhow）
├── gui/                # clipboard-gui —— egui 桌面应用（线程 + 通道）
└── docs/               # 设计与本学习指南
```

**关键设计思想**：业务逻辑全部收敛在 `core`，`cli` 和 `gui` 只是「壳」。
这样换界面（比如以后加个 Web 前端）不用动核心；核心也能被充分单测。
这就是「**关注点分离 / 六边形架构**」的朴素实践。

---

## 4. 知识点详解（结合本项目代码）

### 4.1 所有权与借用 —— 看 GUI 如何避免借用冲突

**概念**：Rust 的核心规则——同一时刻，要么有一个可变借用，要么有多个不可变借用，不能同时。

**项目实例**：`gui/src/main.rs` 里的 `ListAction`。

渲染列表时，我们在 `egui` 的闭包里遍历 `self.items`（不可变借用 self），
但点击按钮又需要修改 self（可变借用）。如果当场就改，会同时存在两种借用 → 编译报错。

解法是「**先记录意图，循环结束后再执行**」：

```rust
enum ListAction {
    Select(usize),
    Copy(usize),
    Delete(usize),
    Favorite(usize, bool),
}

// 渲染时只把「想做什么」写进 action，不改 self
let mut action: Option<ListAction> = None;
for (idx, item) in self.items.iter().enumerate() {
    row_ui(ui, item, idx, ..., &mut action);   // 闭包里只写 action
}
// 循环结束，借用释放后，才真正执行
if let Some(a) = action {
    self.handle_action(a);
}
```

> 💡 这是 GUI / 游戏循环里非常经典的模式：**事件延迟处理**。
> 你以后写任何「遍历时不能改集合」的场景都会用到它。

---

### 4.2 trait 与动态分发 —— 让「剪切板来源」可以被 mock

**概念**：trait 定义行为契约；`Box<dyn Trait>` 实现运行时多态（动态分发）。

**项目实例**：`core/src/monitor/source.rs`。

```rust
pub trait ClipboardSource: Send {
    fn read_text(&mut self) -> CoreResult<Option<String>>;
}
pub trait SourceAppResolver: Send {
    fn frontmost_bundle_id(&self) -> Option<String>;
}
```

生产环境用真实实现（`ArboardSource` 走 arboard、`MacResolver` 走 NSWorkspace）；
监控器只依赖 trait，不关心具体实现：

```rust
pub struct ClipboardMonitor {
    source: Box<dyn ClipboardSource>,       // 动态分发
    resolver: Box<dyn SourceAppResolver>,
    ...
}
```

**好处在测试里体现得淋漓尽致**（`poller.rs` 的 `mod tests`）：

```rust
struct ScriptedSource { frames: Vec<Option<String>>, index: usize }
impl ClipboardSource for ScriptedSource {
    fn read_text(&mut self) -> CoreResult<Option<String>> {
        let v = self.frames.get(self.index).cloned().unwrap_or(None);
        self.index += 1;
        Ok(v)   // 按「剧本」吐出预设内容，无需真实剪切板
    }
}
```

> 💡 「**面向接口编程 + 依赖注入**」是 Rust 可测试性的基石。
> 记住这个套路：把「会变化的外部依赖」抽象成 trait，测试时塞进假的。

---

### 4.3 枚举与模式匹配 —— 用类型表达「所有可能」

**概念**：`enum` 的每个变体可以携带数据；`match` 强制你处理每一种情况（编译器帮你兜底）。

**项目实例**：`core/src/history/service.rs` 的 `RecordOutcome`：

```rust
pub enum RecordOutcome {
    Inserted(Uuid),       // 新插入，带 id
    Deduplicated(Uuid),   // 命中去重，带已有 id
    SkippedEmpty,         // 内容为空
}
```

调用方必须 `match` 三种情况，**不可能漏掉**某个分支——这就是「让非法状态不可表示」。
对比一下：如果用布尔返回值或魔法数字，很容易遗漏边界。

其它例子：`ContentType`（内容类型）、`gui` 里的 `MonitorEvent` / `View`。

---

### 4.4 错误处理 —— `Result`、`?`、thiserror、anyhow

**概念**：Rust 用 `Result<T, E>` 表达可能失败的操作；`?` 运算符在出错时提前返回。

**分层策略**（本项目的约定，也是社区惯例）：

- **库（core）用 `thiserror`** 定义结构化错误，让调用方能精确匹配：
  ```rust
  #[derive(Debug, Error)]
  pub enum CoreError {
      #[error("存储错误: {0}")]
      Storage(#[from] rusqlite::Error),   // #[from] 自动生成 From 实现
      #[error("剪切板访问错误: {0}")]
      Clipboard(String),
      ...
  }
  pub type CoreResult<T> = Result<T, CoreError>;
  ```
- **应用（cli/gui）用 `anyhow`** 快速向上传播、最终打印给用户：
  ```rust
  fn cmd_clear(ctx: &Ctx) -> Result<()> {   // anyhow::Result
      let count = ctx.service.clear()?;      // ? 自动把 CoreError 转成 anyhow::Error
      println!("已清空 {} 条记录", count);
      Ok(())
  }
  ```

> 💡 记住口诀：**「库用 thiserror 定义错误，应用用 anyhow 甩锅」**。
> `#[from]` 让 `?` 能自动做错误类型转换，非常省事。

---

### 4.5 并发与共享状态 —— 本项目最精彩的部分

监控跑在后台线程，UI 在主线程，两边要安全地交换数据和配置。项目用了 4 种工具：

#### (a) 通道 `mpsc`：线程间传消息
```rust
let (tx, rx) = mpsc::channel();          // gui/src/main.rs
spawn_monitor(ctx, service, tuning, tx); // 后台线程持有发送端
// UI 线程每帧排空接收端
while let Ok(ev) = self.rx.try_recv() { ... }
```
**思想**：不要共享可变内存，而是「**通过通信来共享内存**」（消息传递）。

#### (b) `Arc<RwLock<T>>`：多读单写的共享配置
```rust
pub type SharedTuning = Arc<RwLock<MonitorTuning>>;  // core/src/monitor/poller.rs
```
- `Arc`（原子引用计数）让多个线程**共同拥有**同一份数据的所有权；
- `RwLock` 允许多个读者、但写者独占。
- 监控线程每轮 `read()` 拿间隔/暂停；设置面板 `write()` 热更新——**改配置不用重启**。

#### (c) 原子量 `AtomicUsize/AtomicU64`：无锁的单个数字
```rust
max_items: Arc<AtomicUsize>,   // core/src/history/service.rs
```
限额只需一个数字，用原子量比加锁更轻量，`set_limits()` 热更新。

#### (d) `Mutex`：保护内部可变性
```rust
pub struct Database { conn: Mutex<Connection> }   // core/src/storage/db.rs
```
`Connection` 本身不是 `Sync`，用 `Mutex` 串行化访问，让 `Database` 能安全地跨线程共享。

> 💡 **怎么选？**
> - 传数据/事件 → 通道 `mpsc`
> - 共享的、读多写少的结构体 → `Arc<RwLock<T>>`
> - 共享的单个计数器/标志 → `Arc<Atomic…>`
> - 把非线程安全的东西变成可共享 → `Mutex<T>`

---

### 4.6 序列化与配置 —— serde

`core/src/config/mod.rs` 展示了 serde 的两个实用技巧：

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]                 // 反序列化时，缺失字段回落 Default
pub struct Config { ... }
```
- `#[serde(default)]`：旧版配置文件缺新字段也能读，**向前兼容**。
- 导出/导入直接把 `Vec<ClipboardItem>` 和 JSON 互转：
  ```rust
  serde_json::to_string_pretty(&items)?       // 导出
  let items: Vec<ClipboardItem> = serde_json::from_str(json)?  // 导入
  ```

---

### 4.7 测试与依赖注入 —— 怎么测「读剪切板」这种外部行为？

看 `core/src/monitor/poller.rs` 底部的 `mod tests`：

1. **用 trait 注入假实现**（见 4.2 的 `ScriptedSource`）；
2. **内存数据库**避免污染真实文件：
   ```rust
   #[cfg(test)]
   pub fn open_in_memory() -> CoreResult<Self> { ... }
   ```
3. **tempfile** 提供临时目录测配置读写；
4. 每个测试只验证一件事，用中文写清楚断言意图：
   ```rust
   assert!(m.poll_once().unwrap().is_none(), "相同内容不应重复上报");
   ```

> 💡 运行单个测试：`cargo test -p clipboard-core record_dedups_same_content`。

---

### 4.8 条件编译与 FFI —— 跨平台的边界怎么处理？

来源应用检测、changeCount 优化只在 macOS 有意义，用 `#[cfg]` 隔离：

```rust
#[cfg(target_os = "macos")]
pub struct MacResolver;

pub fn default_resolver() -> Box<dyn SourceAppResolver> {
    #[cfg(target_os = "macos")]   { Box::new(MacResolver) }
    #[cfg(not(target_os = "macos"))] { Box::new(NoopResolver) }
}
```

调用原生 API（objc2）时把 `unsafe` **集中在一个小模块**并写清 Safety 注释：

```rust
mod macos {
    //! NSPasteboard changeCount 读取。unsafe 边界集中于此。
    pub fn pasteboard_change_count() -> Option<i64> {
        // SAFETY: generalPasteboard / changeCount 均为 AppKit 只读查询。
        let pb = NSPasteboard::generalPasteboard();
        Some(pb.changeCount() as i64)
    }
}
```

> 💡 原则：**unsafe 不是禁区，但要把它关进最小的笼子里**，并说明为什么安全。

---

### 4.9 egui 即时模式 GUI —— 和 React/Vue 有何不同？

`gui/src/main.rs` 用 `eframe`/`egui`。它是「**即时模式（immediate mode）**”：
每一帧都**重新执行** `ui()` 函数来描述整个界面，而不是维护一棵虚拟 DOM 树。

```rust
impl eframe::App for ClipboardApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 每帧都会执行：排空事件 → 画底部栏 → 画列表/设置 → 画弹窗
    }
}
```

- **布局**用「面板」：`Panel::top/bottom` 占据边缘，`CentralPanel` 占剩余空间。
- **交互**即判断：`if ui.button("清空").clicked() { ... }`。
- **后台线程要刷新 UI** 时调 `ctx.request_repaint()` 请求重绘。
- 中文需要手动加载 CJK 字体（`setup_cjk_fonts`），因为默认字体不含汉字。

---

## 5. 推荐学习路线（循序渐进）

**第 1 阶段 · 看懂数据流（1–2 天）**
1. 读 `core/src/model.rs`：理解 `ClipboardItem` 有哪些字段、`preview()` 怎么做字符安全截断。
2. 读 `core/src/history/service.rs` 的 `record()`：去重 → 保存 → 限额清理的完整链路。
3. 跑 `cargo test -p clipboard-core`，改一个断言看它变红，体会 TDD 反馈。

**第 2 阶段 · 理解抽象（2–3 天）**
4. 读 `core/src/monitor/source.rs` 的三个 trait，想清楚「为什么要抽象」。
5. 读 `poller.rs` 的 `poll_once()` 和它的测试，理解两级变化检测（changeCount → hash）。
6. 读 `core/src/error.rs`，然后在 `cli/src/main.rs` 里找 `?` 的用法。

**第 3 阶段 · 攻克并发（3–5 天，最难也最值）**
7. 读 `gui/src/main.rs` 的 `new()`：服务、tuning、通道是怎么装配的。
8. 跟踪一条数据的旅程：`复制文本 → 监控线程 record → tx.send → UI try_recv → refresh → 列表刷新`。
9. 试着回答：为什么 `paused` 用 `RwLock` 里的字段，而不是单独的 `AtomicBool`？（提示：单一事实来源）

**第 4 阶段 · 动手改（见下方练习）**

---

## 6. 动手练习（由易到难）

> 建议每做一个就跑 `cargo test` + `cargo clippy` 验证。

1. **【入门】** 给 `format_bytes` 增加 `GB` 单位，并补一个单元测试。
2. **【入门】** 在 CLI 加一个 `clipboard-manager newest` 子命令，打印最近一条的完整内容。
3. **【进阶】** 给 `ContentType` 增加 `Code` 类型，让 `icon()` 返回 `"💻"`，并更新 `from`/`as_str` 的映射与测试。
4. **【进阶】** 实现「按来源应用过滤」：在 `ListFilter` 加 `source_app: Option<String>`，让 GUI 搜索框支持 `app:safari` 语法。
5. **【挑战】** 给历史列表加「图片预览」：`ClipboardItem` 已有 `image_data` 字段，尝试用 egui 的 `ColorImage` 渲染缩略图。
6. **【挑战】** 实现全局快捷键唤出窗口（可了解 `global-hotkey` crate）。

---

## 7. 常见坑（本项目踩过 / 容易踩的）

| 坑 | 说明 / 本项目的解法 |
|---|---|
| `u64::MAX as i64` 溢出成 `-1` | 容量限额转 i64 前要 `min(i64::MAX as u64)`，否则 SQL `running > -1` 会误删全部（见 `db.rs` `evict_oldest_over_size`） |
| 遍历时改集合 | 用 `ListAction` 延迟执行（见 4.1） |
| 后台线程改 UI | 不能直接改，要 `tx.send` + `request_repaint`（消息传递） |
| 中文显示为方框 | egui 默认字体无 CJK，需 `setup_cjk_fonts` 加载系统字体 |
| 配置缺字段就崩 | 全部 `#[serde(default)]`，缺啥补啥 |
| `Mutex` 锁住后忘记释放 / panic | 用作用域限定锁的范围；`lock().unwrap()` 在简单场景可接受 |

---

## 8. 延伸阅读

- **官方教程**：[The Rust Book](https://doc.rust-lang.org/book/)（第 4 章所有权、第 6 章枚举、第 10 章 trait、第 15 章智能指针、第 16 章并发）
- **Rust By Example**：<https://doc.rust-lang.org/rust-by-example/>
- **错误处理**：anyhow / thiserror 的 README 都写得很好
- **egui 官方示例**：<https://github.com/emilk/egui>（`egui_demo` 是最好的 widget 字典）
- **本项目文档**：`docs/REDESIGN.md`（架构与演进）、`docs/DESIGN.md`（长期愿景）

---

> 学完这个项目，你应该能独立回答：
> 「**为什么核心库不依赖 UI？为什么要用 trait 抽象？多线程之间到底该怎么共享数据？**」
> 如果能，恭喜，你已经跨过了 Rust 工程化的第一道门槛。🎉
