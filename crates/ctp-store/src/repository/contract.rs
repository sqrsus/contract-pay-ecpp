//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

const CONTRACT_COLS: &str = "id, project_id, contract_no, contract_name, contract_type, \
contract_category_code, category_id, party_a, contractor_id, building_id, sort_no, sign_date, \
original_amount_cent, audit_price_cent, audit_date, audit_org, audit_report_no, duration_days, \
planned_start, planned_end, actual_start, actual_end, pricing_method, retention_rate_bp, \
advance_rate_bp, status, payment_terms, remark, is_deleted, version, created_at, created_by, \
updated_at, updated_by, bid_method, open_bid_date, project_leader, contact_info, bid_agent_id, \
delivery_date";

fn map_contract(row: &Row) -> rusqlite::Result<Contract> {
    Ok(Contract {
        id: row.get(0)?,
        project_id: row.get(1)?,
        contract_no: row.get(2)?,
        contract_name: row.get(3)?,
        contract_type: conv(
            ContractType::from_code(&row.get::<_, String>(4)?),
            "contract_type",
        )?,
        contract_category_code: row.get(5)?,
        category_id: row.get(6)?,
        party_a: row.get(7)?,
        contractor_id: row.get(8)?,
        building_id: row.get(9)?,
        sort_no: row.get(10)?,
        sign_date: row.get(11)?,
        original_amount_cent: money(row.get(12)?),
        audit_price_cent: row.get::<_, Option<i64>>(13)?.map(money),
        audit_date: row.get(14)?,
        audit_org: row.get(15)?,
        audit_report_no: row.get(16)?,
        duration_days: row.get(17)?,
        planned_start: row.get(18)?,
        planned_end: row.get(19)?,
        actual_start: row.get(20)?,
        actual_end: row.get(21)?,
        pricing_method: match row.get::<_, Option<String>>(22)? {
            Some(s) => Some(conv(PricingMethod::from_code(&s), "pricing_method")?),
            None => None,
        },
        retention_rate_bp: row.get(23)?,
        advance_rate_bp: row.get(24)?,
        status: conv(
            ContractStatus::from_code(&row.get::<_, String>(25)?),
            "status",
        )?,
        payment_terms: row.get(26)?,
        remark: row.get(27)?,
        is_deleted: row.get::<_, i32>(28)? != 0,
        version: row.get(29)?,
        created_at: row.get(30)?,
        created_by: row.get(31)?,
        updated_at: row.get(32)?,
        updated_by: row.get(33)?,
        // R-68（C3）：未知编码包成 BidMethod::Unknown 原样带回，不再静默变 None
        bid_method: row
            .get::<_, Option<String>>(34)?
            .map(|s| BidMethod::from_code_keep(&s)),
        open_bid_date: row.get(35)?,
        project_leader: row.get(36)?,
        contact_info: row.get(37)?,
        bid_agent_id: row.get(38)?,
        delivery_date: row.get(39)?,
    })
}

/// 写库口径（R-70）：无法识别的招标方式原码不写回业务列。
///
/// DDL 的 CHECK 只收 OPEN / GOV_PROC / DIRECT；Unknown 归一为 NULL，
/// 由服务层把原码记进审计日志。避免「读到未知码 → 整表保存必失败」的读写不对称。
fn legal_bid_code(b: &ctp_core::contract::BidMethod) -> Option<&str> {
    match b {
        ctp_core::contract::BidMethod::Unknown(_) => None,
        _ => Some(b.code()),
    }
}

pub fn insert_contract(conn: &Connection, c: &Contract) -> Result<()> {
    c.validate()?;
    conn.execute(
        "INSERT INTO ct_contract(id, project_id, contract_no, contract_name, contract_type, \
            contract_category_code, category_id, party_a, contractor_id, building_id, sort_no, \
            sign_date, original_amount_cent, audit_price_cent, audit_date, audit_org, \
            audit_report_no, duration_days, planned_start, planned_end, actual_start, actual_end, \
            pricing_method, retention_rate_bp, advance_rate_bp, status, payment_terms, remark, \
            is_deleted, created_at, created_by, updated_at, updated_by, version, \
            bid_method, open_bid_date, project_leader, contact_info, bid_agent_id, delivery_date) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40)",
        rusqlite::params![
            c.id,
            c.project_id,
            c.contract_no,
            c.contract_name,
            c.contract_type.code(),
            c.contract_category_code,
            c.category_id,
            c.party_a,
            c.contractor_id,
            c.building_id,
            c.sort_no,
            c.sign_date,
            c.original_amount_cent.cent(),
            c.audit_price_cent.map(|m| m.cent()),
            c.audit_date,
            c.audit_org,
            c.audit_report_no,
            c.duration_days,
            c.planned_start,
            c.planned_end,
            c.actual_start,
            c.actual_end,
            c.pricing_method.map(|p| p.code()),
            c.retention_rate_bp,
            c.advance_rate_bp,
            c.status.code(),
            c.payment_terms,
            c.remark,
            c.is_deleted as i32,
            c.created_at,
            c.created_by,
            c.updated_at,
            c.updated_by,
            c.version,
            c.bid_method.as_ref().and_then(legal_bid_code),
            c.open_bid_date,
            c.project_leader,
            c.contact_info,
            c.bid_agent_id,
            c.delivery_date
        ],
    )?;
    Ok(())
}

/// 全量更新（乐观锁：`version` 不匹配即报冲突）。
///
/// R-86：`UPDATE ... RETURNING version` 把新版本号带回并写回 `c.version`。
/// 此前版本推进只发生在 SQL 侧（`version = version + 1`），内存对象要靠调用方
/// 手工 `+= 1` 同步——全仓 7 条写路径只有 `edit_contract` 补了，其余 6 条返回的
/// 实体带着旧版本号，调用方基于它再保存一次必然误报「已被并发修改」。
/// 现在「库内版本」与「返回实体版本」由同一处保证，调用方不必再关心这件事。
pub fn update_contract(conn: &Connection, c: &mut Contract) -> Result<()> {
    c.validate()?;
    let new_version: i64 = conn
        .query_row(
            "UPDATE ct_contract SET \
            project_id=?3, contract_no=?4, contract_name=?5, contract_type=?6, \
            contract_category_code=?7, category_id=?8, party_a=?9, contractor_id=?10, \
            building_id=?11, sort_no=?12, sign_date=?13, original_amount_cent=?14, \
            audit_price_cent=?15, audit_date=?16, audit_org=?17, audit_report_no=?18, \
            duration_days=?19, planned_start=?20, planned_end=?21, actual_start=?22, actual_end=?23, \
            pricing_method=?24, retention_rate_bp=?25, advance_rate_bp=?26, status=?27, \
            payment_terms=?28, remark=?29, is_deleted=?30, updated_at=?31, updated_by=?32, \
            bid_method=?33, open_bid_date=?34, project_leader=?35, contact_info=?36, bid_agent_id=?37, \
            delivery_date=?38, \
            version = version + 1 \
         WHERE id=?1 AND version=?2 RETURNING version",
        rusqlite::params![
            c.id,
            c.version,
            c.project_id,
            c.contract_no,
            c.contract_name,
            c.contract_type.code(),
            c.contract_category_code,
            c.category_id,
            c.party_a,
            c.contractor_id,
            c.building_id,
            c.sort_no,
            c.sign_date,
            c.original_amount_cent.cent(),
            c.audit_price_cent.map(|m| m.cent()),
            c.audit_date,
            c.audit_org,
            c.audit_report_no,
            c.duration_days,
            c.planned_start,
            c.planned_end,
            c.actual_start,
            c.actual_end,
            c.pricing_method.map(|p| p.code()),
            c.retention_rate_bp,
            c.advance_rate_bp,
            c.status.code(),
            c.payment_terms,
            c.remark,
            c.is_deleted as i32,
            c.updated_at,
            c.updated_by,
            c.bid_method.as_ref().and_then(legal_bid_code),
            c.open_bid_date,
            c.project_leader,
            c.contact_info,
            c.bid_agent_id,
            c.delivery_date
        ],
            |r| r.get(0),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::Inconsistent(format!(
                "合同 {} 更新失败：记录不存在或已被并发修改（期望版本 {}）",
                c.id, c.version
            )),
            other => StoreError::Sql(other),
        })?;
    // 唯一让内存快照追上库内版本的地方
    c.version = new_version;
    Ok(())
}

pub fn get_contract(conn: &Connection, id: &str) -> Result<Contract> {
    let sql = format!("SELECT {CONTRACT_COLS} FROM ct_contract WHERE id = ?1");
    conn.query_row(&sql, [id], map_contract)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound(format!("合同 {id}")),
            other => StoreError::Sql(other),
        })
}

pub fn find_contract_by_no(conn: &Connection, no: &str) -> Result<Option<Contract>> {
    use rusqlite::OptionalExtension;
    let sql = format!(
        "SELECT {CONTRACT_COLS} FROM ct_contract WHERE contract_no = ?1 AND is_deleted = 0"
    );
    Ok(conn.query_row(&sql, [no], map_contract).optional()?)
}

/// 按「合同名称 + 承包单位」查找**仍然有效**（未删除、未作废）的合同。
///
/// R-86（D3）：查重口径必须与台账口径分开。台账视图 `v_contract_summary`
/// 只过滤 `is_deleted`、要显示作废合同；而作废合同不应继续占用查重位，
/// 否则作废后重签同一份会被判「重复导入」，用户只能靠改名绕过，
/// 反而制造出名称变体，比直接重复更难对账。
///
/// 返回 `(合同编号, 状态)`，供提示文案定位到具体那一份。
pub fn find_active_contract_by_name(
    conn: &Connection,
    contract_name: &str,
    contractor_id: &str,
) -> Result<Option<(String, ContractStatus)>> {
    use rusqlite::OptionalExtension;
    let name = contract_name.trim();
    if name.is_empty() || contractor_id.trim().is_empty() {
        return Ok(None);
    }
    let hit = conn
        .query_row(
            "SELECT contract_no, status FROM ct_contract \
             WHERE is_deleted = 0 AND status <> ?3 \
               AND contract_name = ?1 AND contractor_id = ?2 \
             ORDER BY contract_no LIMIT 1",
            rusqlite::params![name, contractor_id, ContractStatus::Void.code()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    ContractStatus::from_code(&r.get::<_, String>(1)?)
                        .unwrap_or(ContractStatus::Draft),
                ))
            },
        )
        .optional()?;
    Ok(hit)
}

/// 按项目编码精确查找（未删除的），用于项目取号的撞号跳过。
pub fn find_project_by_code(conn: &Connection, code: &str) -> Result<Option<Project>> {
    use rusqlite::OptionalExtension;
    let c = code.trim();
    if c.is_empty() {
        return Ok(None);
    }
    let sql = "SELECT id, project_code, project_name, remark, is_deleted, version, \
        created_at, created_by, updated_at, updated_by \
        FROM prj_project WHERE is_deleted = 0 AND project_code = ?1 LIMIT 1";
    let p = conn
        .query_row(sql, [c], |row| {
            Ok(Project {
                id: row.get(0)?,
                project_code: row.get(1)?,
                project_name: row.get(2)?,
                remark: row.get(3)?,
                is_deleted: row.get::<_, i64>(4)? != 0,
                version: row.get(5)?,
                created_at: row.get(6)?,
                created_by: row.get(7)?,
                updated_at: row.get(8)?,
                updated_by: row.get(9)?,
            })
        })
        .optional()?;
    Ok(p)
}

pub fn list_contracts(conn: &Connection) -> Result<Vec<Contract>> {
    let sql = format!(
        "SELECT {CONTRACT_COLS} FROM ct_contract WHERE is_deleted = 0 ORDER BY contract_no"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_contract)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn contract_count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM ct_contract WHERE is_deleted = 0",
        [],
        |r| r.get(0),
    )?)
}
