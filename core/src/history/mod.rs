//! 历史记录服务：在存储层之上编排去重、限额与查询。

mod service;

pub use service::{HistoryService, RecordOutcome};
