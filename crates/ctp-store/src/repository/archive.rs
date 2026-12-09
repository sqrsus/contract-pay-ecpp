//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

pub fn insert_project(conn: &Connection, p: &Project) -> Result<()> {
    p.validate()?;
    conn.execute(
        "INSERT INTO prj_project(id, project_code, project_name, remark, is_deleted, \
            created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?6,?7,?8)",
        rusqlite::params![
            p.id,
            p.project_code,
            p.project_name,
            p.remark,
            p.is_deleted as i32,
            p.created_at,
            p.created_by,
            p.version
        ],
    )?;
    Ok(())
}

pub fn insert_contractor(conn: &Connection, c: &Contractor) -> Result<()> {
    c.validate()?;
    conn.execute(
        "INSERT INTO org_contractor(id, contractor_name, role_type, credit_code, bank_name, \
            bank_account, remark, is_deleted, created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?9,?10,?11)",
        rusqlite::params![
            c.id,
            c.contractor_name,
            c.role_type.code(),
            c.credit_code,
            c.bank_name,
            c.bank_account,
            c.remark,
            c.is_deleted as i32,
            c.created_at,
            c.created_by,
            c.version
        ],
    )?;
    Ok(())
}

pub fn insert_contact(conn: &Connection, c: &Contact) -> Result<()> {
    c.validate()?;
    conn.execute(
        "INSERT INTO org_contact(id, contractor_id, contact_name, phone, is_primary, \
            created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?6,?7,?8)",
        rusqlite::params![
            c.id,
            c.contractor_id,
            c.contact_name,
            c.phone,
            c.is_primary as i32,
            c.created_at,
            c.created_by,
            c.version
        ],
    )?;
    Ok(())
}

pub fn insert_category(
    conn: &Connection,
    id: &str,
    code: &str,
    name: &str,
    sort_no: i64,
    operator: &str,
) -> Result<()> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO ct_category(id, category_code, category_name, sort_no, is_enabled, \
            created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,1,?5,?6,?5,?6,1) \
         ON CONFLICT(category_code) DO NOTHING",
        rusqlite::params![id, code, name, sort_no, now, operator],
    )?;
    Ok(())
}

pub fn insert_dict_item(
    conn: &Connection,
    dict_type: &str,
    code: &str,
    name: &str,
    sort_no: i64,
    operator: &str,
) -> Result<()> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO sys_dict_item(dict_type, item_code, item_name, sort_no, is_enabled, \
            created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,1,?5,?6,?5,?6,1) \
         ON CONFLICT(dict_type, item_code) DO NOTHING",
        rusqlite::params![dict_type, code, name, sort_no, now, operator],
    )?;
    Ok(())
}

pub fn category_exists(conn: &Connection, id: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM ct_category WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

// ---------------------------------------------------------------- 合同

/// 项目清单（供界面下拉选择）。
pub fn list_projects(conn: &Connection) -> Result<Vec<Project>> {
    let sql = "SELECT id, project_code, project_name, remark, is_deleted, version, \
        created_at, created_by, updated_at, updated_by \
        FROM prj_project WHERE is_deleted = 0 ORDER BY project_code";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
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
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 参建单位清单（供界面下拉选择）。
pub fn list_contractors(conn: &Connection) -> Result<Vec<Contractor>> {
    let sql =
        "SELECT id, contractor_name, role_type, credit_code, bank_name, bank_account, remark, \
        is_deleted, version, created_at, created_by, updated_at, updated_by \
        FROM org_contractor WHERE is_deleted = 0 ORDER BY contractor_name";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        let role: String = row.get(2)?;
        Ok(Contractor {
            id: row.get(0)?,
            contractor_name: row.get(1)?,
            role_type: ctp_core::project::ContractorRole::from_code(&role)
                .unwrap_or(ctp_core::project::ContractorRole::Other),
            credit_code: row.get(3)?,
            bank_name: row.get(4)?,
            bank_account: row.get(5)?,
            remark: row.get(6)?,
            is_deleted: row.get::<_, i64>(7)? != 0,
            version: row.get(8)?,
            created_at: row.get(9)?,
            created_by: row.get(10)?,
            updated_at: row.get(11)?,
            updated_by: row.get(12)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

// ---------------------------------------------------------------- 拨款单

/// 按「项目编码 或 项目名称」精确查找（未删除的）。
pub fn find_project_by_text(conn: &Connection, text: &str) -> Result<Option<Project>> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let sql = "SELECT id, project_code, project_name, remark, is_deleted, version, \
        created_at, created_by, updated_at, updated_by \
        FROM prj_project WHERE is_deleted = 0 AND (project_code = ?1 OR project_name = ?1) \
        ORDER BY project_code LIMIT 1";
    let p = conn
        .query_row(sql, [t], |row| {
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

/// 按单位名称精确查找（未删除的）。甲方与承包单位共用这张表，故不区分角色。
pub fn find_contractor_by_name(conn: &Connection, name: &str) -> Result<Option<Contractor>> {
    let t = name.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let sql =
        "SELECT id, contractor_name, role_type, credit_code, bank_name, bank_account, remark, \
        is_deleted, version, created_at, created_by, updated_at, updated_by \
        FROM org_contractor WHERE is_deleted = 0 AND contractor_name = ?1 LIMIT 1";
    let c = conn
        .query_row(sql, [t], |row| {
            let role: String = row.get(2)?;
            Ok(Contractor {
                id: row.get(0)?,
                contractor_name: row.get(1)?,
                role_type: ctp_core::project::ContractorRole::from_code(&role)
                    .unwrap_or(ctp_core::project::ContractorRole::Other),
                credit_code: row.get(3)?,
                bank_name: row.get(4)?,
                bank_account: row.get(5)?,
                remark: row.get(6)?,
                is_deleted: row.get::<_, i64>(7)? != 0,
                version: row.get(8)?,
                created_at: row.get(9)?,
                created_by: row.get(10)?,
                updated_at: row.get(11)?,
                updated_by: row.get(12)?,
            })
        })
        .optional()?;
    Ok(c)
}

/// 历史合同里出现过的发包人名称（去重）。
///
/// 甲方改为可联想输入后，老数据的 `party_a` 没有对应档案，
/// 用它兜住「以前录过的甲方这次还得能手打出来」的问题。
pub fn list_party_a_names(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT party_a FROM ct_contract \
         WHERE is_deleted = 0 AND length(trim(party_a)) > 0 ORDER BY party_a",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

// ---------------------------------------------------------------- 合同附件
