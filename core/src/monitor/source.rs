//! 剪切板读取与来源应用解析的抽象与实现。

use crate::error::CoreResult;

/// 抽象「从系统剪切板读取纯文本」。
///
/// 生产实现使用 arboard；测试可以注入返回预设序列的 mock。
pub trait ClipboardSource: Send {
    /// 返回当前剪切板文本；无文本内容时返回 `Ok(None)`。
    fn read_text(&mut self) -> CoreResult<Option<String>>;
}

/// 基于 arboard 的读取实现（跨平台，macOS 下走 AppKit）。
pub struct ArboardSource {
    clipboard: arboard::Clipboard,
}

impl ArboardSource {
    pub fn new() -> CoreResult<Self> {
        Ok(Self {
            clipboard: arboard::Clipboard::new()?,
        })
    }
}

impl ClipboardSource for ArboardSource {
    fn read_text(&mut self) -> CoreResult<Option<String>> {
        match self.clipboard.get_text() {
            Ok(text) => Ok(Some(text)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// 抽象「解析当前前台应用的 bundle id」。
pub trait SourceAppResolver: Send {
    fn frontmost_bundle_id(&self) -> Option<String>;
}

/// 空实现：始终返回 `None`。用于非 macOS 平台或作为默认回退。
pub struct NoopResolver;

impl SourceAppResolver for NoopResolver {
    fn frontmost_bundle_id(&self) -> Option<String> {
        None
    }
}

/// macOS 实现：通过 NSWorkspace 获取前台应用 bundle id。
///
/// 仅在 macOS 上编译；任何 FFI 失败都优雅降级为 `None`，不中断监控。
#[cfg(target_os = "macos")]
pub struct MacResolver;

#[cfg(target_os = "macos")]
impl SourceAppResolver for MacResolver {
    fn frontmost_bundle_id(&self) -> Option<String> {
        macos::frontmost_bundle_id()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    //! NSWorkspace 前台应用检测。unsafe 边界集中于此模块。
    use objc2_app_kit::NSWorkspace;

    pub fn frontmost_bundle_id() -> Option<String> {
        // SAFETY: `sharedWorkspace` / `frontmostApplication` / `bundleIdentifier`
        // 均为 AppKit 提供的只读查询。此处仅读取不可变信息，无别名或可变性风险。
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.frontmostApplication()?;
        let bundle_id = app.bundleIdentifier()?;
        Some(bundle_id.to_string())
    }
}

/// 按平台选择最合适的解析器。
pub fn default_resolver() -> Box<dyn SourceAppResolver> {
    #[cfg(target_os = "macos")]
    {
        Box::new(MacResolver)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(NoopResolver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSource {
        sequence: Vec<Option<String>>,
        index: usize,
    }

    impl ClipboardSource for MockSource {
        fn read_text(&mut self) -> CoreResult<Option<String>> {
            let value = self.sequence.get(self.index).cloned().unwrap_or(None);
            self.index += 1;
            Ok(value)
        }
    }

    #[test]
    fn mock_source_yields_sequence() {
        let mut src = MockSource {
            sequence: vec![Some("a".into()), None, Some("b".into())],
            index: 0,
        };
        assert_eq!(src.read_text().unwrap().as_deref(), Some("a"));
        assert_eq!(src.read_text().unwrap(), None);
        assert_eq!(src.read_text().unwrap().as_deref(), Some("b"));
        // 超出序列后返回 None。
        assert_eq!(src.read_text().unwrap(), None);
    }

    #[test]
    fn noop_resolver_returns_none() {
        assert!(NoopResolver.frontmost_bundle_id().is_none());
    }
}
