//! 核心库统一错误类型。
//!
//! 与 MVP 阶段「到处用 anyhow」不同，核心库作为可复用组件，
//! 对外暴露结构化错误，便于 CLI / Tauri 各自决定如何呈现。

use thiserror::Error;

/// 核心库错误。
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("存储错误: {0}")]
    Storage(#[from] rusqlite::Error),

    #[error("剪切板访问错误: {0}")]
    Clipboard(String),

    #[error("配置错误: {0}")]
    Config(String),

    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("序列化错误: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("无效参数: {0}")]
    Invalid(String),

    #[error("{0}")]
    Other(String),
}

/// 核心库统一 Result 别名。
pub type CoreResult<T> = Result<T, CoreError>;

impl From<arboard::Error> for CoreError {
    fn from(e: arboard::Error) -> Self {
        CoreError::Clipboard(e.to_string())
    }
}
