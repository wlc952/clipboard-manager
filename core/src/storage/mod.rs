//! 存储层：定义持久化接口与 SQLite 实现。

mod db;

pub use db::{Database, ListFilter, ListOrder};

use crate::error::CoreResult;
use crate::model::{ClipboardItem, HistoryStats};
use uuid::Uuid;

/// 存储层核心 trait — 剪切板历史的持久化接口。
///
/// 相比 MVP，这里把「去重」「限额」等编排逻辑移出存储层，
/// 存储层只负责忠实读写；业务编排交给 `HistoryService`。
pub trait ClipboardStorage: Send + Sync {
    fn save(&self, item: &ClipboardItem) -> CoreResult<()>;
    fn list(&self, filter: &ListFilter) -> CoreResult<Vec<ClipboardItem>>;
    /// 返回全部记录（不分页），供导出等场景使用。
    fn list_all(&self) -> CoreResult<Vec<ClipboardItem>>;
    fn get_by_id(&self, id: &Uuid) -> CoreResult<Option<ClipboardItem>>;
    fn find_by_hash(&self, hash: &str) -> CoreResult<Option<ClipboardItem>>;
    /// 返回实际删除的行数。
    fn delete(&self, id: &Uuid) -> CoreResult<usize>;
    /// 清空全部历史（保留收藏/固定以外的所有记录）。返回删除行数。
    fn clear(&self) -> CoreResult<usize>;
    fn update_last_used(&self, id: &Uuid) -> CoreResult<()>;
    fn set_favorite(&self, id: &Uuid, favorite: bool) -> CoreResult<()>;
    fn set_pinned(&self, id: &Uuid, pinned: bool) -> CoreResult<()>;
    fn total_count(&self) -> CoreResult<usize>;
    fn stats(&self) -> CoreResult<HistoryStats>;
    /// 超出数量上限时清理最旧的未固定条目，返回删除行数。
    fn evict_oldest_over_count(&self, max_items: usize) -> CoreResult<usize>;
    /// 超出容量上限时清理最旧的未固定条目，返回删除行数。
    fn evict_oldest_over_size(&self, max_bytes: u64) -> CoreResult<usize>;
}
