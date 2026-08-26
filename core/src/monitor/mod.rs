//! 剪切板监控：内容读取、来源应用解析、变化轮询。
//!
//! 设计目标 —— 可测试、可替换：
//! - `ClipboardSource`：抽象「读剪切板文本」，生产用 arboard，测试用 mock；
//! - `SourceAppResolver`：抽象「前台应用 bundle id」，macOS 用 NSWorkspace，
//!   其它平台/未知时回退为 `None`；
//! - `ClipboardMonitor`：轮询器，把变化检测抽成单步 `poll_once` 便于单测。

mod poller;
mod source;

pub use poller::{
    ChangeCounter, ClipboardMonitor, MonitorTuning, SharedTuning, default_change_counter,
    shared_tuning,
};
pub use source::{
    ArboardSource, ClipboardSource, NoopResolver, SourceAppResolver, default_resolver,
};

use crate::error::CoreResult;
use crate::model::ClipboardItem;

/// 一次性读取当前剪切板文本（供 CLI `read` 等命令使用）。
pub fn read_clipboard_text() -> CoreResult<Option<ClipboardItem>> {
    let mut source = ArboardSource::new()?;
    match source.read_text()? {
        Some(text) if !text.is_empty() => Ok(Some(ClipboardItem::new_text(text, None))),
        _ => Ok(None),
    }
}

/// 将文本写回系统剪切板（用于「复制历史条目」功能）。
///
/// 写回后监控器会再次检测到该内容，但去重逻辑只会刷新其
/// `last_used_at`，不会产生重复记录。
pub fn write_clipboard_text(text: &str) -> CoreResult<()> {
    let mut clipboard = arboard::Clipboard::new()?;
    clipboard.set_text(text.to_string())?;
    Ok(())
}
