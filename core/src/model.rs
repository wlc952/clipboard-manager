//! 领域模型：剪切板条目与内容类型。
//!
//! 相对 MVP 的扩展：
//! - `ContentType` 预留 RichText/Html/Image/FileList/Url，为后续多媒体支持铺路；
//! - `ClipboardItem` 增加 `image_data` / `file_paths` / `is_favorite` / `pinned` 字段；
//! - 内容哈希在构造时计算，保证去重语义一致。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 剪切板内容类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    Text,
    RichText,
    Html,
    Image,
    FileList,
    Url,
    #[serde(other)]
    Unknown,
}

impl ContentType {
    /// 持久化用的字符串表示（与 serde 的 snake_case 保持一致）。
    pub fn as_str(&self) -> &'static str {
        match self {
            ContentType::Text => "text",
            ContentType::RichText => "rich_text",
            ContentType::Html => "html",
            ContentType::Image => "image",
            ContentType::FileList => "file_list",
            ContentType::Url => "url",
            ContentType::Unknown => "unknown",
        }
    }

    /// 前端展示用的图标符号。
    pub fn icon(&self) -> &'static str {
        match self {
            ContentType::Text => "📝",
            ContentType::RichText | ContentType::Html => "📄",
            ContentType::Image => "🖼️",
            ContentType::FileList => "📁",
            ContentType::Url => "🔗",
            ContentType::Unknown => "❓",
        }
    }
}

/// 从持久化字符串解析内容类型；未知值回退为 `Unknown`。
///
/// 用 `From<&str>` 而非自造 `from_str`，避免与 `std::str::FromStr` 混淆。
impl From<&str> for ContentType {
    fn from(s: &str) -> Self {
        match s {
            "text" => ContentType::Text,
            "rich_text" => ContentType::RichText,
            "html" => ContentType::Html,
            "image" => ContentType::Image,
            "file_list" => ContentType::FileList,
            "url" => ContentType::Url,
            _ => ContentType::Unknown,
        }
    }
}

/// 一条剪切板历史记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: Uuid,
    pub content_type: ContentType,
    /// SHA-256 十六进制，用于去重。
    pub content_hash: String,
    pub text_content: Option<String>,
    pub image_data: Option<Vec<u8>>,
    pub file_paths: Option<Vec<String>>,
    /// 来源应用的 bundle id（如 `com.apple.Safari`）。
    pub source_app: Option<String>,
    pub byte_size: u64,
    pub is_favorite: bool,
    pub pinned: bool,
    pub last_used_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

impl ClipboardItem {
    /// 构造一条纯文本记录，自动计算哈希与时间戳。
    pub fn new_text(text: String, source_app: Option<String>) -> Self {
        let hash = Self::hash_bytes(text.as_bytes());
        let byte_size = text.len() as u64;
        let now = Utc::now();

        Self {
            id: Uuid::new_v4(),
            content_type: ContentType::Text,
            content_hash: hash,
            text_content: Some(text),
            image_data: None,
            file_paths: None,
            source_app,
            byte_size,
            is_favorite: false,
            pinned: false,
            last_used_at: now,
            created_at: now,
        }
    }

    /// 计算字节序列的 SHA-256 十六进制字符串。
    pub fn hash_bytes(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    /// 截断用于列表展示的单行预览文本。
    pub fn preview(&self, max_len: usize) -> &str {
        let source = match &self.text_content {
            Some(t) => t,
            None => return "",
        };
        let single_line = source.lines().next().unwrap_or("");
        // 按字符而非字节截断，避免在多字节字符中间断开。
        let end = single_line
            .char_indices()
            .nth(max_len)
            .map(|(i, _)| i)
            .unwrap_or(single_line.len());
        &single_line[..end]
    }

    /// 该条目是否为空（无文本、无图片、无文件）。
    pub fn is_empty(&self) -> bool {
        self.text_content
            .as_deref()
            .map(str::is_empty)
            .unwrap_or(true)
            && self
                .image_data
                .as_deref()
                .map(<[u8]>::is_empty)
                .unwrap_or(true)
            && self
                .file_paths
                .as_deref()
                .map(<[String]>::is_empty)
                .unwrap_or(true)
    }
}

/// 列表展示用的 DTO，不含大数据字段（image_data / 完整 text_content）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemSummary {
    pub id: Uuid,
    pub content_type: ContentType,
    pub preview: String,
    pub source_app: Option<String>,
    pub byte_size: u64,
    pub is_favorite: bool,
    pub pinned: bool,
    pub last_used_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

impl From<&ClipboardItem> for ItemSummary {
    fn from(item: &ClipboardItem) -> Self {
        Self {
            id: item.id,
            content_type: item.content_type,
            preview: item.preview(80).to_string(),
            source_app: item.source_app.clone(),
            byte_size: item.byte_size,
            is_favorite: item.is_favorite,
            pinned: item.pinned,
            last_used_at: item.last_used_at,
            created_at: item.created_at,
        }
    }
}

/// 历史记录统计信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryStats {
    pub total_items: usize,
    pub total_bytes: u64,
    pub favorite_items: usize,
    pub pinned_items: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_round_trip() {
        for ct in [
            ContentType::Text,
            ContentType::Image,
            ContentType::FileList,
            ContentType::Url,
            ContentType::Unknown,
        ] {
            assert_eq!(ContentType::from(ct.as_str()), ct);
        }
    }

    #[test]
    fn content_type_from_unknown_string() {
        assert_eq!(ContentType::from("nonsense"), ContentType::Unknown);
    }

    #[test]
    fn new_text_computes_hash_and_size() {
        let item = ClipboardItem::new_text("hello".into(), None);
        assert_eq!(item.byte_size, 5);
        assert_eq!(item.content_type, ContentType::Text);
        assert!(!item.content_hash.is_empty());
        // 相同内容应产生相同哈希（去重基础）。
        let same = ClipboardItem::new_text("hello".into(), None);
        assert_eq!(item.content_hash, same.content_hash);
        assert_ne!(item.id, same.id);
    }

    #[test]
    fn preview_truncates_by_char_not_byte() {
        // 中文是 3 字节字符，按字节截断会 panic/乱码，这里验证按字符安全截断。
        let item = ClipboardItem::new_text("剪切板管理器".into(), None);
        let p = item.preview(3);
        assert_eq!(p, "剪切板");
    }

    #[test]
    fn preview_first_line_only() {
        let item = ClipboardItem::new_text("第一行\n第二行".into(), None);
        assert_eq!(item.preview(50), "第一行");
    }

    #[test]
    fn empty_detection() {
        assert!(ClipboardItem::new_text(String::new(), None).is_empty());
        assert!(!ClipboardItem::new_text("x".into(), None).is_empty());
    }

    #[test]
    fn summary_from_item() {
        let item = ClipboardItem::new_text("some text".into(), Some("com.test.app".into()));
        let s = ItemSummary::from(&item);
        assert_eq!(s.id, item.id);
        assert_eq!(s.preview, "some text");
        assert_eq!(s.source_app.as_deref(), Some("com.test.app"));
    }
}
