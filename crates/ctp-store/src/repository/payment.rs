//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

const PAYMENT_COLS: &str = "id, payment_no, title, sort_no, period_no, contract_id, project_id, \
pay_date, amount_cent, reason, pay_method, bank_serial_no, pay_account, receive_account, status, \
operator_id, remark, is_deleted, version, created_at, created_by, updated_at, updated_by";

fn map_payment(row: &Row) -> rusqlite::Result<Payment> {
    Ok(Payment {
        id: row.get(0)?,
        payment_no: row.get(1)?,
        title: row.get(2)?,
        sort_no: row.get(3)?,
        period_no: row.get(4)?,
        contract_id: row.get(5)?,
        project_id: row.get(6)?,
        pay_date: row.get(7)?,
        amount_cent: money(row.get(8)?),
        reason: row.get(9)?,
        pay_method: conv(
            PayMethod::from_code(&row.get::<_, String>(10)?),
            "pay_method",
        )?,
        bank_serial_no: row.get(11)?,
        pay_account: row.get(12)?,
        receive_account: row.get(13)?,
        status: conv(
            PaymentStatus::from_code(&row.get::<_, String>(14)?),
            "status",
        )?,
        operator_id: row.get(15)?,
        remark: row.get(16)?,
        is_deleted: row.get::<_, i32>(17)? != 0,
        version: row.get(18)?,
        created_at: row.get(19)?,
        created_by: row.get(20)?,
        updated_at: row.get(21)?,
        updated_by: row.get(22)?,
    })
}

pub fn insert_payment(conn: &Connection, p: &Payment) -> Result<()> {
    p.validate()?;
    conn.execute(
        "INSERT INTO pay_payment(id, payment_no, title, sort_no, period_no, contract_id, \
            project_id, pay_date, amount_cent, reason, pay_method, bank_serial_no, pay_account, \
            receive_account, status, operator_id, remark, is_deleted, \
            created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
        rusqlite::params![
            p.id,
            p.payment_no,
            p.title,
            p.sort_no,
            p.period_no,
            p.contract_id,
            p.project_id,
            p.pay_date,
            p.amount_cent.cent(),
            p.reason,
            p.pay_method.code(),
            p.bank_serial_no,
            p.pay_account,
            p.receive_account,
            p.status.code(),
            p.operator_id,
            p.remark,
            p.is_deleted as i32,
            p.created_at,
            p.created_by,
            p.updated_at,
            p.updated_by,
            p.version
        ],
    )?;
    Ok(())
}

/// 全量更新（乐观锁：`version` 不匹配即报冲突）。
///
/// R-86：与 `update_contract` 同口径，`RETURNING version` 回写 `p.version`。
pub fn update_payment(conn: &Connection, p: &mut Payment) -> Result<()> {
    // 与 insert_payment 同口径：作废 / 编辑等任何回写路径都先过实体校验，
    // 否则金额被改成 0、日期非法、项目 id 清空也能写进库。
    p.validate()?;
    let new_version: i64 = conn
        .query_row(
            "UPDATE pay_payment SET title=?3, sort_no=?4, period_no=?5, contract_id=?6, project_id=?7, \
            pay_date=?8, amount_cent=?9, reason=?10, pay_method=?11, bank_serial_no=?12, \
            pay_account=?13, receive_account=?14, status=?15, operator_id=?16, \
            remark=?17, is_deleted=?18, updated_at=?19, updated_by=?20, version = version + 1 \
         WHERE id=?1 AND version=?2 RETURNING version",
        rusqlite::params![
            p.id,
            p.version,
            p.title,
            p.sort_no,
            p.period_no,
            p.contract_id,
            p.project_id,
            p.pay_date,
            p.amount_cent.cent(),
            p.reason,
            p.pay_method.code(),
            p.bank_serial_no,
            p.pay_account,
            p.receive_account,
            p.status.code(),
            p.operator_id,
            p.remark,
            p.is_deleted as i32,
            p.updated_at,
            p.updated_by
        ],
            |r| r.get(0),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::Inconsistent(format!(
                "拨款单 {} 更新失败：记录不存在或已被并发修改",
                p.id
            )),
            other => StoreError::Sql(other),
        })?;
    p.version = new_version;
    Ok(())
}

pub fn get_payment(conn: &Connection, id: &str) -> Result<Payment> {
    let sql = format!("SELECT {PAYMENT_COLS} FROM pay_payment WHERE id = ?1");
    conn.query_row(&sql, [id], map_payment)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound(format!("拨款单 {id}")),
            other => StoreError::Sql(other),
        })
}

/// 已付净额——**唯一取数实现**（评审 H2）。
///
/// 直接复用 `schema::paid_net_subquery`（与视图 V1～V4 同一段 SQL、同一状态集合），
/// 不再经 `pay_payment_allocation`，也不再有任何「例外口径」。
pub fn paid_net(conn: &Connection, contract_id: &str) -> Result<Money> {
    let sql = format!(
        "SELECT COALESCE(SUM(paid_cent), 0) FROM ({}) WHERE contract_id = ?1",
        schema::paid_net_subquery("pm.contract_id")
    );
    let v: i64 = conn.query_row(&sql, [contract_id], |r| r.get(0))?;
    Ok(money(v))
}

/// 某张拨款单「本次之前」的累计已付（付款打印件 `已付款改成元` 的唯一取数实现）。
///
/// 排序口径与 V2 `v_payment_ledger` 的窗口函数一致：`(pay_date, payment_no)` 严格小于
/// 本单；只计已实付、未逻辑删除的单据，作废单不计入。
pub fn paid_before_payment(
    conn: &Connection,
    contract_id: &str,
    pay_date: &str,
    payment_no: &str,
) -> Result<Money> {
    let sql = format!(
        "SELECT COALESCE(SUM(amount_cent), 0) FROM pay_payment \
         WHERE contract_id = ?1 AND is_deleted = 0 AND status IN ({}) \
           AND (pay_date < ?2 OR (pay_date = ?2 AND payment_no < ?3))",
        schema::PAID_STATUS_SQL
    );
    let v: i64 = conn.query_row(
        &sql,
        rusqlite::params![contract_id, pay_date, payment_no],
        |r| r.get(0),
    )?;
    Ok(money(v))
}

pub fn paid_payment_count(conn: &Connection, contract_id: &str) -> Result<i64> {
    let sql = format!(
        "SELECT COUNT(*) FROM pay_payment WHERE contract_id = ?1 AND is_deleted = 0 AND status IN ({})",
        schema::PAID_STATUS_SQL
    );
    Ok(conn.query_row(&sql, [contract_id], |r| r.get(0))?)
}

pub fn list_payments(conn: &Connection, contract_id: Option<&str>) -> Result<Vec<Payment>> {
    let mut out = Vec::new();
    match contract_id {
        Some(cid) => {
            let sql = format!(
                "SELECT {PAYMENT_COLS} FROM pay_payment WHERE contract_id = ?1 AND is_deleted = 0 \
                 ORDER BY pay_date, payment_no"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([cid], map_payment)?;
            for r in rows {
                out.push(r?);
            }
        }
        None => {
            let sql = format!(
                "SELECT {PAYMENT_COLS} FROM pay_payment WHERE is_deleted = 0 ORDER BY pay_date, payment_no"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], map_payment)?;
            for r in rows {
                out.push(r?);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- 视图查询
