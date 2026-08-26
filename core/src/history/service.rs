//! 历史记录服务实现。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use uuid::Uuid;

use crate::config::Config;
use crate::error::CoreResult;
use crate::model::{ClipboardItem, HistoryStats};
use crate::storage::{ClipboardStorage, ListFilter};

/// 一次 `record` 调用的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOutcome {
    /// 新插入，附带新条目 id。
    Inserted(Uuid),
    /// 命中去重，仅刷新已有条目的最近使用时间，附带已有条目 id。
    Deduplicated(Uuid),
    /// 内容为空，未记录。
    SkippedEmpty,
}

/// 历史记录服务：把「去重 + 限额清理」等编排逻辑集中到一处，
/// 供 CLI / GUI 复用，避免 MVP 阶段在多个命令里重复实现。
///
/// 限额用原子量存储，支持运行时热更新（设置面板保存后立即生效）。
pub struct HistoryService {
    storage: Arc<dyn ClipboardStorage>,
    max_items: Arc<AtomicUsize>,
    max_bytes: Arc<AtomicU64>,
}

impl HistoryService {
    pub fn new(storage: Arc<dyn ClipboardStorage>, config: &Config) -> Self {
        Self::with_limits(
            storage,
            config.general.max_history_items,
            config.general.max_storage_bytes,
        )
    }

    /// 显式指定上限（测试或需要覆盖配置时使用）。
    pub fn with_limits(
        storage: Arc<dyn ClipboardStorage>,
        max_items: usize,
        max_bytes: u64,
    ) -> Self {
        Self {
            storage,
            max_items: Arc::new(AtomicUsize::new(max_items)),
            max_bytes: Arc::new(AtomicU64::new(max_bytes)),
        }
    }

    /// 读取当前限额 `(max_items, max_bytes)`。
    pub fn limits(&self) -> (usize, u64) {
        (
            self.max_items.load(Ordering::Relaxed),
            self.max_bytes.load(Ordering::Relaxed),
        )
    }

    /// 热更新限额：下一次 `record` 即按新值清理。
    pub fn set_limits(&self, max_items: usize, max_bytes: u64) {
        self.max_items.store(max_items, Ordering::Relaxed);
        self.max_bytes.store(max_bytes, Ordering::Relaxed);
    }

    /// 记录一条剪切板内容：去重 → 保存 → 触发限额清理。
    pub fn record(&self, item: ClipboardItem) -> CoreResult<RecordOutcome> {
        if item.is_empty() {
            return Ok(RecordOutcome::SkippedEmpty);
        }

        // 去重：命中已有 hash 时只更新最近使用时间。
        if let Some(existing) = self.storage.find_by_hash(&item.content_hash)? {
            self.storage.update_last_used(&existing.id)?;
            return Ok(RecordOutcome::Deduplicated(existing.id));
        }

        let id = item.id;
        self.storage.save(&item)?;

        // 限额清理（超出才删，未超出不产生副作用）。
        let max_items = self.max_items.load(Ordering::Relaxed);
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        self.storage.evict_oldest_over_count(max_items)?;
        self.storage.evict_oldest_over_size(max_bytes)?;

        Ok(RecordOutcome::Inserted(id))
    }

    pub fn list(&self, filter: &ListFilter) -> CoreResult<Vec<ClipboardItem>> {
        self.storage.list(filter)
    }

    /// 按关键字搜索文本内容。
    pub fn search(&self, query: &str, limit: usize) -> CoreResult<Vec<ClipboardItem>> {
        let mut filter = ListFilter::recent(limit);
        filter.query = Some(query.to_string());
        self.storage.list(&filter)
    }

    pub fn get(&self, id: &Uuid) -> CoreResult<Option<ClipboardItem>> {
        self.storage.get_by_id(id)
    }

    pub fn delete(&self, id: &Uuid) -> CoreResult<usize> {
        self.storage.delete(id)
    }

    pub fn clear(&self) -> CoreResult<usize> {
        self.storage.clear()
    }

    /// 刷新最近使用时间（例如用户粘贴了某条历史）。
    pub fn touch(&self, id: &Uuid) -> CoreResult<()> {
        self.storage.update_last_used(id)
    }

    pub fn set_favorite(&self, id: &Uuid, favorite: bool) -> CoreResult<()> {
        self.storage.set_favorite(id, favorite)
    }

    pub fn set_pinned(&self, id: &Uuid, pinned: bool) -> CoreResult<()> {
        self.storage.set_pinned(id, pinned)
    }

    pub fn stats(&self) -> CoreResult<HistoryStats> {
        self.storage.stats()
    }

    pub fn total_count(&self) -> CoreResult<usize> {
        self.storage.total_count()
    }

    /// 导出全部历史为 JSON 字符串（按创建时间倒序）。
    pub fn export_json(&self) -> CoreResult<String> {
        let items = self.storage.list_all()?;
        Ok(serde_json::to_string_pretty(&items)?)
    }

    /// 从 JSON 导入历史；逐条走 `record`（自动去重、限额清理）。
    /// 返回实际新插入的条数。
    pub fn import_json(&self, json: &str) -> CoreResult<usize> {
        let items: Vec<ClipboardItem> = serde_json::from_str(json).map_err(|e| {
            crate::error::CoreError::Invalid(format!("导入内容不是合法 JSON: {}", e))
        })?;
        let mut inserted = 0;
        for item in items {
            if let RecordOutcome::Inserted(_) = self.record(item)? {
                inserted += 1;
            }
        }
        Ok(inserted)
    }

    /// 暴露底层存储，供需要直接访问（如 GUI / CLI 扩展命令）的场景使用。
    pub fn storage(&self) -> &Arc<dyn ClipboardStorage> {
        &self.storage
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Database;

    fn service_with_limits(max_items: usize, max_bytes: u64) -> HistoryService {
        let db = Database::open_in_memory().expect("打开内存数据库");
        HistoryService::with_limits(Arc::new(db), max_items, max_bytes)
    }

    #[test]
    fn record_inserts_new_item() {
        let svc = service_with_limits(100, u64::MAX);
        let item = ClipboardItem::new_text("first".into(), None);
        let outcome = svc.record(item.clone()).unwrap();
        assert_eq!(outcome, RecordOutcome::Inserted(item.id));
        assert_eq!(svc.total_count().unwrap(), 1);
    }

    #[test]
    fn record_dedups_same_content() {
        let svc = service_with_limits(100, u64::MAX);
        let a = ClipboardItem::new_text("same".into(), None);
        let b = ClipboardItem::new_text("same".into(), None); // 同内容

        svc.record(a.clone()).unwrap();
        let outcome = svc.record(b).unwrap();
        assert_eq!(outcome, RecordOutcome::Deduplicated(a.id));
        assert_eq!(svc.total_count().unwrap(), 1, "去重后不应新增行");
    }

    #[test]
    fn record_skips_empty() {
        let svc = service_with_limits(100, u64::MAX);
        let empty = ClipboardItem::new_text(String::new(), None);
        let outcome = svc.record(empty).unwrap();
        assert_eq!(outcome, RecordOutcome::SkippedEmpty);
        assert_eq!(svc.total_count().unwrap(), 0);
    }

    #[test]
    fn record_enforces_count_limit() {
        let svc = service_with_limits(3, u64::MAX);
        for i in 0..6 {
            svc.record(ClipboardItem::new_text(format!("item-{}", i), None))
                .unwrap();
        }
        // 精确断言：超出数量上限后应恰好保留上限条数（而非被误删为 0）。
        assert_eq!(svc.total_count().unwrap(), 3);
    }

    #[test]
    fn record_enforces_size_limit() {
        // 每条 10 bytes 且内容各不相同（避免命中去重）；上限 25 bytes → 最多保留 2 条。
        let svc = service_with_limits(100, 25);
        for i in 0..5 {
            svc.record(ClipboardItem::new_text(format!("aaaaaaaaa{}", i), None))
                .unwrap();
        }
        let stats = svc.stats().unwrap();
        assert!(
            stats.total_bytes <= 25,
            "总字节数应不超过上限, got {}",
            stats.total_bytes
        );
        assert_eq!(stats.total_items, 2, "应保留最新的 2 条 (2*10=20 <= 25)");
    }

    #[test]
    fn set_limits_hot_update_takes_effect() {
        let svc = service_with_limits(100, u64::MAX);
        for i in 0..5 {
            svc.record(ClipboardItem::new_text(format!("hot-{}", i), None))
                .unwrap();
        }
        assert_eq!(svc.total_count().unwrap(), 5);

        // 热收紧限额到 2：下一次 record 即触发清理。
        svc.set_limits(2, u64::MAX);
        assert_eq!(svc.limits(), (2, u64::MAX));
        svc.record(ClipboardItem::new_text("hot-trigger".into(), None))
            .unwrap();
        assert_eq!(svc.total_count().unwrap(), 2, "热更新后的限额应立即生效");
    }

    #[test]
    fn export_import_round_trip() {
        let src = service_with_limits(100, u64::MAX);
        src.record(ClipboardItem::new_text("export me".into(), None))
            .unwrap();
        src.record(ClipboardItem::new_text("and me too".into(), None))
            .unwrap();
        let json = src.export_json().unwrap();

        // 导入到全新数据库：两条都应插入。
        let dst = service_with_limits(100, u64::MAX);
        let inserted = dst.import_json(&json).unwrap();
        assert_eq!(inserted, 2);
        assert_eq!(dst.total_count().unwrap(), 2);

        // 重复导入：全部命中去重，不应新增。
        let inserted_again = dst.import_json(&json).unwrap();
        assert_eq!(inserted_again, 0);
        assert_eq!(dst.total_count().unwrap(), 2);
    }

    #[test]
    fn import_invalid_json_is_error() {
        let svc = service_with_limits(100, u64::MAX);
        assert!(svc.import_json("{ not valid json").is_err());
    }

    #[test]
    fn search_filters_by_keyword() {
        let svc = service_with_limits(100, u64::MAX);
        svc.record(ClipboardItem::new_text("hello world".into(), None))
            .unwrap();
        svc.record(ClipboardItem::new_text("goodbye".into(), None))
            .unwrap();

        let hits = svc.search("hello", 10).unwrap();
        assert_eq!(hits.len(), 1);
    }
}
