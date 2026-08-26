//! # clipboard-core
//!
//! 剪切板管理器核心引擎。纯 Rust 库，不依赖 Tauri / CLI，可被
//! 图形界面与命令行共同复用，也可独立进行单元测试。
//!
//! ## 分层
//! - [`model`]：领域模型（`ClipboardItem` / `ContentType` / 统计）。
//! - [`storage`]：持久化（SQLite + trait 抽象）。
//! - [`config`]：配置读写与默认值。
//! - [`privacy`]：隐私过滤（忽略敏感应用）。
//! - [`history`]：历史服务（去重 + 限额编排）。
//! - [`monitor`]：剪切板读取、来源解析、变化轮询。
//!
//! ## 错误
//! 统一返回 [`error::CoreResult`]，上层自行决定呈现方式。

pub mod config;
pub mod error;
pub mod history;
pub mod model;
pub mod monitor;
pub mod privacy;
pub mod storage;

// ---- 便捷再导出（最常用的类型）----
pub use config::{Config, ConfigManager};
pub use error::{CoreError, CoreResult};
pub use history::{HistoryService, RecordOutcome};
pub use model::{ClipboardItem, ContentType, HistoryStats, ItemSummary};
pub use privacy::PrivacyFilter;
pub use storage::{ClipboardStorage, Database, ListFilter, ListOrder};

/// 计算默认数据目录（macOS: `~/Library/Application Support/clipboard-manager`）。
pub fn default_data_dir() -> std::path::PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("clipboard-manager")
}
