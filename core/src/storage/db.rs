//! SQLite 存储实现。
//!
//! 设计要点：
//! - `Mutex<Connection>` 串行化写操作；开启 WAL 允许并发读。
//! - 迁移采用「建表 + 按列补齐」策略，兼容旧版 MVP 数据库。
//! - `list()` 依据 `ListFilter` 动态拼装参数化 SQL，避免注入。

use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};
use crate::model::{ClipboardItem, ContentType, HistoryStats};

/// 列表排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListOrder {
    /// 按创建时间倒序（默认）。
    #[default]
    CreatedDesc,
    /// 按最近使用倒序（LRU 视角）。
    LastUsedDesc,
}

/// 列表查询过滤器。
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub limit: usize,
    pub offset: usize,
    /// 对 text_content 做 LIKE 模糊匹配。
    pub query: Option<String>,
    /// 仅返回指定类型。
    pub content_type: Option<ContentType>,
    /// 仅返回收藏条目。
    pub favorites_only: bool,
    pub order: ListOrder,
}

impl ListFilter {
    pub fn recent(limit: usize) -> Self {
        Self {
            limit,
            order: ListOrder::CreatedDesc,
            ..Default::default()
        }
    }
}

/// SQLite 存储实现。
pub struct Database {
    conn: Mutex<Connection>,
}

/// 期望存在的列及其声明（用于旧库补齐）。
const EXPECTED_COLUMNS: &[(&str, &str)] = &[
    ("id", "TEXT PRIMARY KEY"),
    ("content_type", "TEXT NOT NULL DEFAULT 'text'"),
    ("content_hash", "TEXT NOT NULL DEFAULT ''"),
    ("text_content", "TEXT"),
    ("image_data", "BLOB"),
    ("file_paths", "TEXT"),
    ("source_app", "TEXT"),
    ("byte_size", "INTEGER NOT NULL DEFAULT 0"),
    ("is_favorite", "INTEGER NOT NULL DEFAULT 0"),
    ("pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("last_used_at", "TEXT NOT NULL DEFAULT (datetime('now'))"),
    ("created_at", "TEXT NOT NULL DEFAULT (datetime('now'))"),
];

impl Database {
    /// 在指定目录下打开（或创建）`clipboard.db`。
    pub fn new(app_data_dir: &Path) -> CoreResult<Self> {
        std::fs::create_dir_all(app_data_dir)?;
        let db_path = app_data_dir.join("clipboard.db");
        let conn = Connection::open(db_path)?;
        Self::from_connection(conn)
    }

    /// 内存数据库，主要供测试使用。
    #[cfg(test)]
    pub fn open_in_memory() -> CoreResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> CoreResult<Self> {
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.run_migrations()?;
        Ok(db)
    }

    // ---- 迁移 ----

    fn run_migrations(&self) -> CoreResult<()> {
        let conn = self.conn.lock().unwrap();

        // 1) 全新建表（若不存在）。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clipboard_history (
                id            TEXT PRIMARY KEY,
                content_type  TEXT NOT NULL DEFAULT 'text',
                content_hash  TEXT NOT NULL DEFAULT '',
                text_content  TEXT,
                image_data    BLOB,
                file_paths    TEXT,
                source_app    TEXT,
                byte_size     INTEGER NOT NULL DEFAULT 0,
                is_favorite   INTEGER NOT NULL DEFAULT 0,
                pinned        INTEGER NOT NULL DEFAULT 0,
                last_used_at  TEXT NOT NULL DEFAULT (datetime('now')),
                created_at    TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;

        // 2) 按列补齐，兼容旧版 MVP 表结构。
        let existing: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(clipboard_history)")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (name, decl) in EXPECTED_COLUMNS {
            if !existing.iter().any(|c| c == name) {
                conn.execute_batch(&format!(
                    "ALTER TABLE clipboard_history ADD COLUMN {} {};",
                    name, decl
                ))?;
            }
        }

        // 3) 索引。
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_history_created_at
                ON clipboard_history(created_at DESC);
             CREATE INDEX IF NOT EXISTS idx_history_last_used
                ON clipboard_history(last_used_at DESC);
             CREATE INDEX IF NOT EXISTS idx_history_content_hash
                ON clipboard_history(content_hash);
             CREATE INDEX IF NOT EXISTS idx_history_content_type
                ON clipboard_history(content_type);",
        )?;

        Ok(())
    }

    // ---- 行 → 模型 ----

    fn row_to_item(row: &rusqlite::Row) -> rusqlite::Result<ClipboardItem> {
        let id_str: String = row.get("id")?;
        let ct_str: String = row.get("content_type")?;
        let created_str: String = row.get("created_at")?;
        let last_used_str: String = row.get("last_used_at")?;
        let file_paths_json: Option<String> = row.get("file_paths")?;

        let file_paths = file_paths_json.and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok());

        Ok(ClipboardItem {
            id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
            content_type: ContentType::from(ct_str.as_str()),
            content_hash: row.get("content_hash")?,
            text_content: row.get("text_content")?,
            image_data: row.get("image_data")?,
            file_paths,
            source_app: row.get("source_app")?,
            byte_size: row.get::<_, i64>("byte_size")? as u64,
            is_favorite: row.get::<_, i64>("is_favorite")? != 0,
            pinned: row.get::<_, i64>("pinned")? != 0,
            last_used_at: parse_rfc3339(&last_used_str),
            created_at: parse_rfc3339(&created_str),
        })
    }
}

fn parse_rfc3339(s: &str) -> chrono::DateTime<Utc> {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_default()
}

impl super::ClipboardStorage for Database {
    fn save(&self, item: &ClipboardItem) -> CoreResult<()> {
        let conn = self.conn.lock().unwrap();
        let file_paths_json = item
            .file_paths
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        conn.execute(
            "INSERT INTO clipboard_history
                (id, content_type, content_hash, text_content, image_data, file_paths,
                 source_app, byte_size, is_favorite, pinned, last_used_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                item.id.to_string(),
                item.content_type.as_str(),
                item.content_hash,
                item.text_content,
                item.image_data,
                file_paths_json,
                item.source_app,
                item.byte_size as i64,
                item.is_favorite as i64,
                item.pinned as i64,
                item.last_used_at.to_rfc3339(),
                item.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    fn list(&self, filter: &ListFilter) -> CoreResult<Vec<ClipboardItem>> {
        let conn = self.conn.lock().unwrap();

        // 动态拼装 WHERE 子句与参数，保持参数化防注入。
        let mut where_clauses: Vec<String> = Vec::new();
        let mut args: Vec<String> = Vec::new();

        if let Some(q) = &filter.query
            && !q.is_empty()
        {
            where_clauses.push("text_content LIKE ?".to_string());
            args.push(format!("%{}%", q));
        }
        if let Some(ct) = &filter.content_type {
            where_clauses.push("content_type = ?".to_string());
            args.push(ct.as_str().to_string());
        }
        if filter.favorites_only {
            where_clauses.push("is_favorite = 1".to_string());
        }

        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_clauses.join(" AND "))
        };

        let order_sql = match filter.order {
            ListOrder::CreatedDesc => "ORDER BY created_at DESC",
            ListOrder::LastUsedDesc => "ORDER BY last_used_at DESC",
        };

        let sql = format!(
            "SELECT id, content_type, content_hash, text_content, image_data, file_paths,
                    source_app, byte_size, is_favorite, pinned, last_used_at, created_at
             FROM clipboard_history
             {}
             {}
             LIMIT ? OFFSET ?",
            where_sql, order_sql
        );

        let mut stmt = conn.prepare(&sql)?;
        // 绑定动态 WHERE 参数 + LIMIT/OFFSET。
        let mut bound: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        for a in &args {
            bound.push(Box::new(a.clone()));
        }
        bound.push(Box::new(filter.limit as i64));
        bound.push(Box::new(filter.offset as i64));
        let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();

        let rows = stmt.query_map(refs.as_slice(), Self::row_to_item)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(CoreError::Storage)?);
        }
        Ok(items)
    }

    fn list_all(&self) -> CoreResult<Vec<ClipboardItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content_hash, text_content, image_data, file_paths,
                    source_app, byte_size, is_favorite, pinned, last_used_at, created_at
             FROM clipboard_history
             ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], Self::row_to_item)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(CoreError::Storage)?);
        }
        Ok(items)
    }

    fn get_by_id(&self, id: &Uuid) -> CoreResult<Option<ClipboardItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content_hash, text_content, image_data, file_paths,
                    source_app, byte_size, is_favorite, pinned, last_used_at, created_at
             FROM clipboard_history WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id.to_string()], Self::row_to_item)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    fn find_by_hash(&self, hash: &str) -> CoreResult<Option<ClipboardItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content_hash, text_content, image_data, file_paths,
                    source_app, byte_size, is_favorite, pinned, last_used_at, created_at
             FROM clipboard_history WHERE content_hash = ?1
             ORDER BY created_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query_map(params![hash], Self::row_to_item)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    fn delete(&self, id: &Uuid) -> CoreResult<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM clipboard_history WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(n)
    }

    fn clear(&self) -> CoreResult<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM clipboard_history", [])?;
        Ok(n)
    }

    fn update_last_used(&self, id: &Uuid) -> CoreResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE clipboard_history SET last_used_at = ?1 WHERE id = ?2",
            params![Utc::now().to_rfc3339(), id.to_string()],
        )?;
        Ok(())
    }

    fn set_favorite(&self, id: &Uuid, favorite: bool) -> CoreResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE clipboard_history SET is_favorite = ?1 WHERE id = ?2",
            params![favorite as i64, id.to_string()],
        )?;
        Ok(())
    }

    fn set_pinned(&self, id: &Uuid, pinned: bool) -> CoreResult<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE clipboard_history SET pinned = ?1 WHERE id = ?2",
            params![pinned as i64, id.to_string()],
        )?;
        Ok(())
    }

    fn total_count(&self) -> CoreResult<usize> {
        let conn = self.conn.lock().unwrap();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM clipboard_history", [], |r| r.get(0))?;
        Ok(count as usize)
    }

    fn stats(&self) -> CoreResult<HistoryStats> {
        let conn = self.conn.lock().unwrap();
        let (total_items, total_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM clipboard_history",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let favorite_items: i64 = conn.query_row(
            "SELECT COUNT(*) FROM clipboard_history WHERE is_favorite = 1",
            [],
            |r| r.get(0),
        )?;
        let pinned_items: i64 = conn.query_row(
            "SELECT COUNT(*) FROM clipboard_history WHERE pinned = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(HistoryStats {
            total_items: total_items as usize,
            total_bytes: total_bytes as u64,
            favorite_items: favorite_items as usize,
            pinned_items: pinned_items as usize,
        })
    }

    fn evict_oldest_over_count(&self, max_items: usize) -> CoreResult<usize> {
        let conn = self.conn.lock().unwrap();
        // 保留最新 max_items 条中的未固定条目之外，删除其余未固定条目。
        let deleted = conn.execute(
            "DELETE FROM clipboard_history WHERE id IN (
                SELECT id FROM clipboard_history
                WHERE pinned = 0 AND id NOT IN (
                    SELECT id FROM clipboard_history
                    ORDER BY created_at DESC
                    LIMIT ?1
                )
            )",
            params![max_items as i64],
        )?;
        Ok(deleted)
    }

    fn evict_oldest_over_size(&self, max_bytes: u64) -> CoreResult<usize> {
        let conn = self.conn.lock().unwrap();
        // `byte_size` 以 i64 存储；超过 i64::MAX 的上限一律视为「不限制」，
        // 否则 `u64::MAX as i64` 会回绕成 -1，导致误删全部记录。
        let limit = max_bytes.min(i64::MAX as u64) as i64;
        // 按创建时间从新到旧累计字节数，删除超出上限的较旧未固定条目。
        let deleted = conn.execute(
            "DELETE FROM clipboard_history WHERE id IN (
                SELECT id FROM (
                    SELECT id, SUM(byte_size) OVER (ORDER BY created_at DESC) AS running
                    FROM clipboard_history
                    WHERE pinned = 0
                )
                WHERE running > ?1
            )",
            params![limit],
        )?;
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::ClipboardStorage;

    fn db() -> Database {
        Database::open_in_memory().expect("打开内存数据库")
    }

    fn text_item(s: &str) -> ClipboardItem {
        ClipboardItem::new_text(s.into(), Some("com.test.app".into()))
    }

    #[test]
    fn save_and_get_round_trip() {
        let db = db();
        let item = text_item("hello world");
        db.save(&item).unwrap();

        let loaded = db.get_by_id(&item.id).unwrap().expect("应能查到");
        assert_eq!(loaded.text_content.as_deref(), Some("hello world"));
        assert_eq!(loaded.content_hash, item.content_hash);
        assert_eq!(loaded.source_app.as_deref(), Some("com.test.app"));
        assert_eq!(loaded.content_type, ContentType::Text);
    }

    #[test]
    fn list_orders_by_created_desc_and_applies_limit() {
        let db = db();
        for i in 0..5 {
            db.save(&text_item(&format!("item {}", i))).unwrap();
        }
        let items = db.list(&ListFilter::recent(3)).unwrap();
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn list_search_query_filters() {
        let db = db();
        db.save(&text_item("the quick brown fox")).unwrap();
        db.save(&text_item("lazy dog")).unwrap();

        let mut f = ListFilter::recent(10);
        f.query = Some("quick".into());
        let items = db.list(&f).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].text_content.as_deref().unwrap().contains("quick"));
    }

    #[test]
    fn find_by_hash_dedup() {
        let db = db();
        let item = text_item("duplicate me");
        db.save(&item).unwrap();

        let same = text_item("duplicate me"); // 相同内容 → 相同 hash
        let found = db.find_by_hash(&same.content_hash).unwrap();
        assert!(found.is_some());
        assert_eq!(found.unwrap().id, item.id);
    }

    #[test]
    fn delete_and_clear() {
        let db = db();
        let a = text_item("a");
        let b = text_item("b");
        db.save(&a).unwrap();
        db.save(&b).unwrap();
        assert_eq!(db.total_count().unwrap(), 2);

        assert_eq!(db.delete(&a.id).unwrap(), 1);
        assert_eq!(db.total_count().unwrap(), 1);

        assert_eq!(db.clear().unwrap(), 1);
        assert_eq!(db.total_count().unwrap(), 0);
    }

    #[test]
    fn favorite_and_pinned_flags() {
        let db = db();
        let item = text_item("flag me");
        db.save(&item).unwrap();

        db.set_favorite(&item.id, true).unwrap();
        db.set_pinned(&item.id, true).unwrap();
        let loaded = db.get_by_id(&item.id).unwrap().unwrap();
        assert!(loaded.is_favorite);
        assert!(loaded.pinned);

        let mut f = ListFilter::recent(10);
        f.favorites_only = true;
        assert_eq!(db.list(&f).unwrap().len(), 1);
    }

    #[test]
    fn update_last_used_changes_ordering() {
        let db = db();
        let old = text_item("old");
        let new = text_item("new");
        db.save(&old).unwrap();
        db.save(&new).unwrap();

        // 让 old 最近被使用。
        db.update_last_used(&old.id).unwrap();

        let mut f = ListFilter::recent(10);
        f.order = ListOrder::LastUsedDesc;
        let items = db.list(&f).unwrap();
        assert_eq!(items[0].id, old.id);
    }

    #[test]
    fn evict_over_count_respects_limit_and_pinned() {
        let db = db();
        for i in 0..5 {
            db.save(&text_item(&format!("i{}", i))).unwrap();
        }
        // 固定最旧的一条，确保它不被清理。
        let oldest = {
            let mut f = ListFilter::recent(10);
            f.order = ListOrder::CreatedDesc;
            db.list(&f).unwrap().into_iter().next_back().unwrap()
        };
        db.set_pinned(&oldest.id, true).unwrap();

        let deleted = db.evict_oldest_over_count(2).unwrap();
        assert!(deleted >= 1);
        assert!(
            db.get_by_id(&oldest.id).unwrap().is_some(),
            "固定条目不应被清理"
        );
    }

    #[test]
    fn stats_aggregates() {
        let db = db();
        db.save(&text_item("aaaa")).unwrap(); // 4 bytes
        db.save(&text_item("bb")).unwrap(); // 2 bytes
        let s = db.stats().unwrap();
        assert_eq!(s.total_items, 2);
        assert_eq!(s.total_bytes, 6);
    }
}
