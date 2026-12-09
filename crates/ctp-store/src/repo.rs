//! SQLite 仓储入口。实现按聚合拆到 `repository/`，本文件仅作重导出门面，
//! 保证 `repo::xxx` 的所有既有调用点零改动。
pub use crate::repository::*;
