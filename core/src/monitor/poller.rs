//! 变化轮询器与运行时可调参数。

use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::error::CoreResult;
use crate::model::ClipboardItem;
use crate::privacy::PrivacyFilter;

use super::source::{ClipboardSource, SourceAppResolver};

/// 运行时可调的监控参数。UI 线程写、监控线程每轮读。
#[derive(Debug, Clone)]
pub struct MonitorTuning {
    /// 轮询间隔（毫秒）。
    pub interval_ms: u64,
    /// 是否暂停监控。
    pub paused: bool,
    /// 隐私过滤器（`None` 表示不过滤）。
    pub privacy: Option<PrivacyFilter>,
}

impl MonitorTuning {
    pub fn new(interval_ms: u64, privacy: Option<PrivacyFilter>) -> Self {
        Self {
            interval_ms,
            paused: false,
            privacy,
        }
    }
}

/// 监控参数的共享句柄：监控线程持有读端，设置面板持有写端。
pub type SharedTuning = Arc<RwLock<MonitorTuning>>;

/// 构造共享监控参数。
pub fn shared_tuning(interval_ms: u64, privacy: Option<PrivacyFilter>) -> SharedTuning {
    Arc::new(RwLock::new(MonitorTuning::new(interval_ms, privacy)))
}

/// 剪切板 changeCount 抽象（macOS 的 `NSPasteboard.changeCount`）。
///
/// changeCount 未变 ⇒ 剪切板自上次以来没有任何写入，可以完全跳过
/// 内容读取（连全文都不用读），显著降低轮询开销。
pub trait ChangeCounter: Send {
    /// 当前 changeCount；无法获取时返回 `None`（退化为纯 hash 比对）。
    fn change_count(&self) -> Option<i64>;
}

/// macOS 实现：直接读 NSPasteboard 的 changeCount。
#[cfg(target_os = "macos")]
pub struct MacChangeCounter;

#[cfg(target_os = "macos")]
impl ChangeCounter for MacChangeCounter {
    fn change_count(&self) -> Option<i64> {
        macos::pasteboard_change_count()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    //! NSPasteboard changeCount 读取。unsafe 边界集中于此。
    use objc2_app_kit::NSPasteboard;

    pub fn pasteboard_change_count() -> Option<i64> {
        // SAFETY: `generalPasteboard` / `changeCount` 均为 AppKit 只读查询。
        let pb = NSPasteboard::generalPasteboard();
        Some(pb.changeCount() as i64)
    }
}

/// 当前平台的默认变化计数器：macOS 用 NSPasteboard，其它平台返回 `None`。
pub fn default_change_counter() -> Option<Box<dyn ChangeCounter>> {
    #[cfg(target_os = "macos")]
    {
        Some(Box::new(MacChangeCounter))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 剪切板变化监控器。
///
/// 变化检测两级：
/// 1. **changeCount 快路径**（macOS）：计数未变直接跳过，不读内容；
/// 2. **内容 hash 比对**（跨平台兜底）：读取文本做 SHA-256 比对去重。
///
/// 轮询间隔 / 暂停 / 隐私过滤通过 [`SharedTuning`] 运行时热更新。
pub struct ClipboardMonitor {
    source: Box<dyn ClipboardSource>,
    resolver: Box<dyn SourceAppResolver>,
    tuning: SharedTuning,
    change_counter: Option<Box<dyn ChangeCounter>>,
    last_hash: Option<String>,
    last_change_count: Option<i64>,
}

impl ClipboardMonitor {
    /// 使用平台默认的 change counter 构造监控器。
    pub fn new(
        source: Box<dyn ClipboardSource>,
        resolver: Box<dyn SourceAppResolver>,
        tuning: SharedTuning,
    ) -> Self {
        Self::with_change_counter(source, resolver, tuning, default_change_counter())
    }

    /// 显式注入 change counter（测试可传 mock 或 `None`）。
    pub fn with_change_counter(
        source: Box<dyn ClipboardSource>,
        resolver: Box<dyn SourceAppResolver>,
        tuning: SharedTuning,
        change_counter: Option<Box<dyn ChangeCounter>>,
    ) -> Self {
        Self {
            source,
            resolver,
            tuning,
            change_counter,
            last_hash: None,
            last_change_count: None,
        }
    }

    /// 单步检测：changeCount 快路径 → 读内容 → 比对 hash → 隐私过滤。
    ///
    /// 抽成独立方法便于单元测试；`run()` 只是定时调用它。
    pub fn poll_once(&mut self) -> CoreResult<Option<ClipboardItem>> {
        // 快路径：changeCount 未变 ⇒ 必然没有新内容，跳过内容读取。
        if let Some(counter) = &self.change_counter
            && let Some(cc) = counter.change_count()
        {
            if self.last_change_count == Some(cc) {
                return Ok(None);
            }
            self.last_change_count = Some(cc);
        }

        let text = match self.source.read_text()? {
            Some(t) if !t.is_empty() => t,
            _ => return Ok(None),
        };

        let hash = ClipboardItem::hash_bytes(text.as_bytes());
        if self.last_hash.as_deref() == Some(hash.as_str()) {
            return Ok(None);
        }
        self.last_hash = Some(hash);

        let source_app = self.resolver.frontmost_bundle_id();

        {
            let tuning = self.tuning.read().unwrap();
            if let Some(filter) = &tuning.privacy
                && filter.should_skip(source_app.as_deref())
            {
                // 隐私过滤：不记录，但 last_hash 已更新，避免反复处理。
                return Ok(None);
            }
        }

        Ok(Some(ClipboardItem::new_text(text, source_app)))
    }

    /// 启动阻塞轮询循环，直到进程退出。
    pub fn run(&mut self, mut on_change: impl FnMut(ClipboardItem) -> CoreResult<()>) {
        loop {
            let (interval_ms, paused) = {
                let t = self.tuning.read().unwrap();
                (t.interval_ms, t.paused)
            };
            // 间隔下限 50ms，防止误配置 0 造成忙循环。
            std::thread::sleep(Duration::from_millis(interval_ms.max(50)));
            if paused {
                continue;
            }
            match self.poll_once() {
                Ok(Some(item)) => {
                    if let Err(e) = on_change(item) {
                        log::error!("处理剪切板变化失败: {}", e);
                    }
                }
                Ok(None) => {}
                Err(e) => log::error!("剪切板读取错误: {}", e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::privacy::wildcard_match;

    struct ScriptedSource {
        frames: Vec<Option<String>>,
        index: usize,
    }

    impl ClipboardSource for ScriptedSource {
        fn read_text(&mut self) -> CoreResult<Option<String>> {
            let v = self.frames.get(self.index).cloned().unwrap_or(None);
            self.index += 1;
            Ok(v)
        }
    }

    struct FixedResolver(Option<String>);
    impl SourceAppResolver for FixedResolver {
        fn frontmost_bundle_id(&self) -> Option<String> {
            self.0.clone()
        }
    }

    /// 按脚本返回 changeCount；耗尽后保持最后一个值（模拟真实语义）。
    struct ScriptedChangeCounter {
        counts: Vec<i64>,
        index: Cell<usize>,
    }

    impl ChangeCounter for ScriptedChangeCounter {
        fn change_count(&self) -> Option<i64> {
            let i = self.index.get();
            self.index.set(i + 1);
            self.counts
                .get(i)
                .copied()
                .or_else(|| self.counts.last().copied())
        }
    }

    fn monitor_with(
        frames: Vec<Option<String>>,
        privacy: Option<PrivacyFilter>,
    ) -> ClipboardMonitor {
        ClipboardMonitor::with_change_counter(
            Box::new(ScriptedSource { frames, index: 0 }),
            Box::new(FixedResolver(Some("com.apple.Safari".into()))),
            shared_tuning(10, privacy),
            None, // 纯 hash 路径测试，不启用 change counter
        )
    }

    #[test]
    fn detects_change_then_suppresses_repeat() {
        let mut m = monitor_with(
            vec![
                Some("hello".into()),
                Some("hello".into()),
                Some("world".into()),
            ],
            None,
        );
        assert!(m.poll_once().unwrap().is_some(), "首次出现应上报");
        assert!(m.poll_once().unwrap().is_none(), "相同内容不应重复上报");
        assert!(m.poll_once().unwrap().is_some(), "新内容应上报");
    }

    #[test]
    fn ignores_empty_clipboard() {
        let mut m = monitor_with(vec![None, Some(String::new())], None);
        assert!(m.poll_once().unwrap().is_none());
        assert!(m.poll_once().unwrap().is_none());
    }

    #[test]
    fn privacy_filter_skips_ignored_app() {
        let filter = PrivacyFilter::new(vec!["com.apple.Safari".into()]);
        let mut m = monitor_with(vec![Some("secret".into())], Some(filter));
        assert!(m.poll_once().unwrap().is_none(), "被忽略应用的内容不应上报");
    }

    #[test]
    fn privacy_filter_allows_other_apps() {
        let filter = PrivacyFilter::new(vec!["com.1password.*".into()]);
        let mut m = monitor_with(vec![Some("visible".into())], Some(filter));
        let item = m.poll_once().unwrap().expect("应上报");
        assert_eq!(item.source_app.as_deref(), Some("com.apple.Safari"));
    }

    #[test]
    fn resolver_none_still_records() {
        let mut m = ClipboardMonitor::with_change_counter(
            Box::new(ScriptedSource {
                frames: vec![Some("x".into())],
                index: 0,
            }),
            Box::new(FixedResolver(None)),
            shared_tuning(10, None),
            None,
        );
        let item = m.poll_once().unwrap().expect("未知来源仍应记录");
        assert!(item.source_app.is_none());
    }

    #[test]
    fn change_counter_skips_content_read_when_unchanged() {
        let mut m = ClipboardMonitor::with_change_counter(
            Box::new(ScriptedSource {
                frames: vec![Some("a".into()), Some("b".into()), Some("c".into())],
                index: 0,
            }),
            Box::new(FixedResolver(None)),
            shared_tuning(10, None),
            Some(Box::new(ScriptedChangeCounter {
                counts: vec![1, 1, 2],
                index: Cell::new(0),
            })),
        );

        let first = m.poll_once().unwrap().expect("首次应上报");
        assert_eq!(first.text_content.as_deref(), Some("a"));

        assert!(
            m.poll_once().unwrap().is_none(),
            "changeCount 未变时应跳过，不上报"
        );

        let third = m.poll_once().unwrap().expect("changeCount 变化后应上报");
        // 第二轮没读内容，所以这里读到的是第二帧 "b" 而不是 "c"。
        assert_eq!(third.text_content.as_deref(), Some("b"));
    }

    #[test]
    fn tuning_privacy_hot_update() {
        let mut m = monitor_with(vec![Some("before".into()), Some("after".into())], None);
        assert!(m.poll_once().unwrap().is_some(), "初始无过滤应上报");

        // 热更新：加入忽略 Safari 的隐私过滤。
        {
            let mut t = m.tuning.write().unwrap();
            t.privacy = Some(PrivacyFilter::new(vec!["com.apple.Safari".into()]));
        }
        assert!(
            m.poll_once().unwrap().is_none(),
            "热更新后的隐私过滤应立即生效"
        );
    }

    #[test]
    fn wildcard_helper_is_exposed() {
        assert!(wildcard_match("com.*", "com.apple.Safari"));
    }
}
