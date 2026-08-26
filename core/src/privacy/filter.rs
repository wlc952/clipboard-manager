//! 隐私过滤器实现。

use crate::config::PrivacyConfig;

/// 根据忽略列表判断某个来源应用的内容是否应被跳过。
#[derive(Debug, Clone)]
pub struct PrivacyFilter {
    ignored_apps: Vec<String>,
}

impl PrivacyFilter {
    pub fn new(ignored_apps: Vec<String>) -> Self {
        Self { ignored_apps }
    }

    pub fn from_config(cfg: &PrivacyConfig) -> Self {
        Self::new(cfg.ignored_apps.clone())
    }

    /// 给定的 bundle id 是否命中忽略列表。
    pub fn is_ignored(&self, bundle_id: &str) -> bool {
        self.ignored_apps
            .iter()
            .any(|pattern| wildcard_match(pattern, bundle_id))
    }

    /// 监控入口判断：是否应跳过记录。
    ///
    /// 当无法识别来源应用（`None`）时选择「仍然记录」——
    /// 宁可多记，也不静默丢弃用户内容。
    pub fn should_skip(&self, source_app: Option<&str>) -> bool {
        match source_app {
            Some(id) => self.is_ignored(id),
            None => false,
        }
    }

    pub fn ignored_apps(&self) -> &[String] {
        &self.ignored_apps
    }
}

/// 支持 `*`（任意字符序列）与 `?`（单个字符）的通配符匹配，大小写不敏感。
///
/// 采用经典的迭代回溯算法，时间复杂度 O(p*t) 最坏，常见场景接近线性。
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();

    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match_case_insensitive() {
        assert!(wildcard_match("com.apple.Safari", "com.apple.safari"));
        assert!(!wildcard_match("com.apple.Safari", "com.apple.chrome"));
    }

    #[test]
    fn trailing_star_prefix_match() {
        assert!(wildcard_match(
            "com.agilebits.*",
            "com.agilebits.onepassword7"
        ));
        assert!(!wildcard_match("com.agilebits.*", "com.other.app"));
    }

    #[test]
    fn leading_star_suffix_match() {
        assert!(wildcard_match("*password", "com.example.password"));
        assert!(!wildcard_match("*password", "com.example.browser"));
    }

    #[test]
    fn middle_star_and_question_mark() {
        assert!(wildcard_match("com.*.app", "com.example.app"));
        assert!(wildcard_match("com.?pple.Safari", "com.apple.Safari"));
        assert!(!wildcard_match("com.?pple.Safari", "com.aapple.Safari"));
    }

    #[test]
    fn filter_skips_ignored_app() {
        let filter = PrivacyFilter::new(vec!["com.1password.1password".into()]);
        assert!(filter.should_skip(Some("com.1password.1password")));
        assert!(!filter.should_skip(Some("com.apple.Safari")));
        // 未知来源不跳过。
        assert!(!filter.should_skip(None));
    }

    #[test]
    fn filter_wildcard_ignore() {
        let filter = PrivacyFilter::new(vec!["com.agilebits.*".into()]);
        assert!(filter.should_skip(Some("com.agilebits.onepassword8")));
    }
}
