//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

/// C8：写一条合同变更历史（金额 `AMOUNT` / 审计价 `AUDIT_PRICE`）。
///
/// 与业务更新在**同一个事务**内调用，取代 `sys_meta` 里的全局 JSON 数组——
/// 那两个键跨合同共享 50 条上限且不带合同 id，合同一多审计链就被挤断。
/// `old_cent` / `new_cent` 为 `None` 表示「未审定 → 有值」或「清空回未审定」。
///
/// 用具名结构体而不是一串位置参数：这两个都是 `Option<i64>`，按位置传极易
/// 前后颠倒，而历史表写反了不会报错、只在几个月后对账时才暴露。
pub struct ChangeHistoryEntry<'a> {
    pub contract_id: &'a str,
    pub change_type: &'a str,
    pub old_cent: Option<i64>,
    pub new_cent: Option<i64>,
    pub reason: &'a str,
    pub operator_id: &'a str,
    pub created_at: &'a str,
}

pub fn insert_change_history(conn: &Connection, e: &ChangeHistoryEntry<'_>) -> Result<()> {
    conn.execute(
        "INSERT INTO ct_contract_change_history \
            (id, contract_id, change_type, old_cent, new_cent, reason, operator_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            ctp_core::ids::new_id("CHH"),
            e.contract_id,
            e.change_type,
            e.old_cent,
            e.new_cent,
            e.reason,
            e.operator_id,
            e.created_at
        ],
    )?;
    Ok(())
}

/// 某合同最近一条指定类型变更的原因（弹窗回填用；`change_type` 传
/// `AMOUNT` / `AUDIT_PRICE`）。没有历史时返回 `None`。
pub fn last_change_reason(
    conn: &Connection,
    contract_id: &str,
    change_type: &str,
) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    let v: Option<String> = conn
        .query_row(
            "SELECT reason FROM ct_contract_change_history \
             WHERE contract_id = ?1 AND change_type = ?2 AND reason IS NOT NULL \
             ORDER BY created_at DESC, id DESC LIMIT 1",
            rusqlite::params![contract_id, change_type],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.filter(|s| !s.trim().is_empty()))
}
