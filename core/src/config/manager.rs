//! 配置文件读写。

use std::path::{Path, PathBuf};

use crate::error::{CoreError, CoreResult};

use super::Config;

/// 配置管理器，负责在磁盘上读写 `config.json`。
pub struct ConfigManager {
    path: PathBuf,
}

impl ConfigManager {
    /// 使用默认配置目录构造（macOS: `~/Library/Application Support/clipboard-manager/`）。
    pub fn default_location() -> CoreResult<Self> {
        let base = dirs::config_dir()
            .ok_or_else(|| CoreError::Config("无法定位用户配置目录".to_string()))?;
        Ok(Self::new(
            base.join("clipboard-manager").join("config.json"),
        ))
    }

    /// 指定具体配置文件路径（测试可用临时路径）。
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取配置；文件不存在时返回默认配置（不落盘）。
    pub fn load(&self) -> CoreResult<Config> {
        if !self.path.exists() {
            return Ok(Config::default());
        }
        let raw = std::fs::read_to_string(&self.path)?;
        let cfg: Config = serde_json::from_str(&raw)
            .map_err(|e| CoreError::Config(format!("配置文件解析失败: {}", e)))?;
        Ok(cfg)
    }

    /// 写入配置（必要时创建父目录，采用美化缩进便于人工查看）。
    pub fn save(&self, cfg: &Config) -> CoreResult<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(cfg)?;
        std::fs::write(&self.path, raw)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_missing_returns_default() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = ConfigManager::new(tmp.path().join("config.json"));
        let cfg = mgr.load().unwrap();
        assert_eq!(cfg.general.max_history_items, 500);
        assert_eq!(cfg.general.polling_interval_ms, 500);
        assert!(!cfg.privacy.ignored_apps.is_empty());
    }

    #[test]
    fn save_then_load_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = ConfigManager::new(tmp.path().join("config.json"));

        let mut cfg = Config::default();
        cfg.general.max_history_items = 42;
        cfg.privacy.ignored_apps.push("com.example.secret".into());
        mgr.save(&cfg).unwrap();

        let loaded = mgr.load().unwrap();
        assert_eq!(loaded.general.max_history_items, 42);
        assert!(
            loaded
                .privacy
                .ignored_apps
                .contains(&"com.example.secret".to_string())
        );
    }

    #[test]
    fn partial_config_merges_with_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.json");
        // 只写了一个字段，其余应回落默认值。
        std::fs::write(&path, r#"{ "general": { "max_history_items": 7 } }"#).unwrap();

        let mgr = ConfigManager::new(path);
        let cfg = mgr.load().unwrap();
        assert_eq!(cfg.general.max_history_items, 7);
        // 未提供的字段使用默认值。
        assert_eq!(cfg.general.polling_interval_ms, 500);
        assert_eq!(cfg.hotkeys.quick_pick, "Cmd+Shift+V");
    }

    #[test]
    fn corrupt_config_is_reported_not_panicked() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.json");
        std::fs::write(&path, "{ not valid json").unwrap();

        let mgr = ConfigManager::new(path);
        assert!(mgr.load().is_err());
    }
}
