//! 配置管理：读写 `config.json`，提供默认值。

mod manager;

pub use manager::ConfigManager;

use serde::{Deserialize, Serialize};

/// 应用配置根结构。
///
/// 每个子结构都标注 `#[serde(default)]`，使得缺失字段的旧配置文件
/// 能与默认值合并，而不是反序列化失败。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub hotkeys: HotkeysConfig,
    pub privacy: PrivacyConfig,
    pub ui: UiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// 历史记录数量上限（超出后清理最旧的未固定条目）。
    pub max_history_items: usize,
    /// 总存储字节上限。
    pub max_storage_bytes: u64,
    /// 剪切板轮询间隔（毫秒）。
    pub polling_interval_ms: u64,
    /// 是否开机自启。
    pub launch_at_login: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    /// 唤出搜索浮窗。
    pub quick_pick: String,
    /// 粘贴上一条。
    pub paste_last: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    /// 忽略的应用 bundle id 列表（支持 `*` 通配符）。
    pub ignored_apps: Vec<String>,
    pub mute_on_app_switch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// `system` / `light` / `dark`。
    pub theme: String,
    pub preview_lines: usize,
    /// `cursor` / `center`。
    pub window_position: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            max_history_items: 500,
            max_storage_bytes: 50 * 1024 * 1024,
            polling_interval_ms: 500,
            launch_at_login: true,
        }
    }
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            quick_pick: "Cmd+Shift+V".to_string(),
            paste_last: "Cmd+Shift+Option+V".to_string(),
        }
    }
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            ignored_apps: default_ignored_apps(),
            mute_on_app_switch: false,
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            preview_lines: 3,
            window_position: "cursor".to_string(),
        }
    }
}

/// 默认忽略的敏感应用（密码管理器等）。
pub fn default_ignored_apps() -> Vec<String> {
    vec![
        "com.apple.keychainaccess".to_string(),
        "com.1password.1password".to_string(),
        "com.agilebits.onepassword7".to_string(),
        "com.agilebits.onepassword8".to_string(),
        "com.lastpass.lastpass".to_string(),
    ]
}
