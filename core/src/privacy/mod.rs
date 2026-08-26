//! 隐私过滤：根据来源应用决定是否记录剪切板内容。

mod filter;

pub use filter::{PrivacyFilter, wildcard_match};
