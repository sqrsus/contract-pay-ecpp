//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

fn map_summary(row: &Row) -> rusqlite::Result<ContractSummary> {
    Ok(ContractSummary {
        contract_id: row.get(0)?,
        project_id: row.get(1)?,
        contract_no: row.get(2)?,
        contract_name: row.get(3)?,
        status: row.get(4)?,
        contractor_name: row.get(5)?,
        contract_type: row.get(6)?,
        contract_category_code: row.get(7)?,
        category_code: row.get(8)?,
        category_name: row.get(9)?,
        total_amount: money(row.get(10)?),
        audit_price: row.get::<_, Option<i64>>(11)?.map(money),
        is_audited: row.get::<_, i64>(12)? != 0,
        base_amount: money(row.get(13)?),
        audit_reduction: money(row.get(14)?),
        paid_amount: money(row.get(15)?),
        inflight_amount: money(row.get(16)?),
        occupied_amount: money(row.get(17)?),
        available_amount: money(row.get(18)?),
        pay_rate: Rate::from_bp(row.get(19)?),
        is_inverted: row.get::<_, i64>(20)? != 0,
        planned_end: row.get(21)?,
        duration_days: row.get(22)?,
        delivery_date: row.get(23)?,
    })
}

const SUMMARY_COLS: &str = "contract_id, project_id, contract_no, contract_name, status, \
contractor_name, contract_type, contract_category_code, category_code, category_name, \
total_amount_cent, audit_price_cent, is_audited, base_amount_cent, audit_reduction_cent, paid_cent, \
inflight_cent, occupied_cent, available_cent, pay_rate_bp, is_inverted, planned_end, duration_days, \
delivery_date";

pub fn summaries(conn: &Connection) -> Result<Vec<ContractSummary>> {
    let sql = format!("SELECT {SUMMARY_COLS} FROM v_contract_summary ORDER BY contract_no");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_summary)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn summary(conn: &Connection, contract_id: &str) -> Result<Option<ContractSummary>> {
    use rusqlite::OptionalExtension;
    let sql = format!("SELECT {SUMMARY_COLS} FROM v_contract_summary WHERE contract_id = ?1");
    Ok(conn
        .query_row(&sql, [contract_id], map_summary)
        .optional()?)
}

pub fn ledger(conn: &Connection, project_id: Option<&str>) -> Result<Vec<LedgerRow>> {
    let mut out = Vec::new();
    let sql = "SELECT pay_date, payment_no, payment_status, project_name, contract_no, \
        contract_name, contractor_name, category_name, reason, amount_cent, cum_amount_cent, \
        total_amount_cent, audit_price_cent, base_amount_cent, is_audited, pay_rate_bp \
        FROM v_payment_ledger";
    let map = |row: &Row| -> rusqlite::Result<LedgerRow> {
        Ok(LedgerRow {
            pay_date: row.get(0)?,
            payment_no: row.get(1)?,
            payment_status: row.get(2)?,
            project_name: row.get(3)?,
            contract_no: row.get(4)?,
            contract_name: row.get(5)?,
            contractor_name: row.get(6)?,
            category_name: row.get(7)?,
            reason: row.get(8)?,
            amount: money(row.get(9)?),
            cum_amount: money(row.get(10)?),
            total_amount: money(row.get(11)?),
            audit_price: row.get::<_, Option<i64>>(12)?.map(money),
            base_amount: money(row.get(13)?),
            is_audited: row.get::<_, i64>(14)? != 0,
            pay_rate: Rate::from_bp(row.get(15)?),
        })
    };
    match project_id {
        Some(pid) => {
            let mut stmt = conn.prepare(&format!(
                "{sql} WHERE project_id = ?1 ORDER BY pay_date, payment_no"
            ))?;
            let rows = stmt.query_map([pid], map)?;
            for r in rows {
                out.push(r?);
            }
        }
        None => {
            let mut stmt = conn.prepare(&format!("{sql} ORDER BY pay_date, payment_no"))?;
            let rows = stmt.query_map([], map)?;
            for r in rows {
                out.push(r?);
            }
        }
    }
    Ok(out)
}

pub fn category_summary(conn: &Connection) -> Result<Vec<CategoryRow>> {
    let sql = "SELECT project_id, category_id, category_code, category_name, contract_count, \
        base_amount_cent, audit_amount_cent, paid_amount_cent, unpaid_amount_cent, pay_rate_bp \
        FROM v_category_summary ORDER BY category_code";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        Ok(CategoryRow {
            project_id: row.get(0)?,
            category_id: row.get(1)?,
            category_code: row.get(2)?,
            category_name: row.get(3)?,
            contract_count: row.get(4)?,
            base_amount: money(row.get(5)?),
            audit_amount: money(row.get(6)?),
            paid_amount: money(row.get(7)?),
            unpaid_amount: money(row.get(8)?),
            pay_rate: Rate::from_bp(row.get(9)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn period_summary(conn: &Connection) -> Result<Vec<PeriodRow>> {
    let sql = "SELECT project_id, period_month, payment_count, amount_cent \
        FROM v_payment_period ORDER BY period_month";
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        Ok(PeriodRow {
            project_id: row.get(0)?,
            period_month: row.get(1)?,
            payment_count: row.get(2)?,
            amount: money(row.get(3)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 汇总统计：按维度 + 筛选条件归集已实付单据（作废单不计，R-32）。
///
/// 四个维度共用同一段 FROM / WHERE（`status='PAID' AND is_deleted=0`、日期闭区间、
/// 状态 / 类型 / 关键词筛选），只换分组键，保证切换维度后合计不会变。
pub fn payment_summary(
    conn: &Connection,
    dim: SummaryDim,
    f: &SummaryFilter,
) -> Result<Vec<SummaryRow>> {
    use SummaryDim as D;
    // 分组键 / 显示名；「按合同」额外带一列承包单位。
    // 档案缺失时显示「—」而不是回退成主键或空串（P7）：报表里的 `PRJ-2026-001`
    // 看着像项目编码，容易被当成名称；空串则与「未选」混在一起。
    let (key_expr, label_expr, sub_expr) = match dim {
        D::Project => (
            // R-68（C11）：项目维度按合同的当前项目归集，与 v_payment_period 同口径；
            // p.project_id 是签约快照，合同改项目后两处会给出不同答案
            "c.project_id",
            "COALESCE(pj.project_name, '—')".to_string(),
            "NULL",
        ),
        D::Contractor => (
            "c.contractor_id",
            "COALESCE(o.contractor_name, '—')".to_string(),
            "NULL",
        ),
        D::Contract => (
            "p.contract_id",
            "c.contract_no || ' · ' || c.contract_name".to_string(),
            "COALESCE(o.contractor_name, '—')",
        ),
        D::ContractType => ("c.contract_type", "c.contract_type".to_string(), "NULL"),
    };
    // 归档口径 = 合同全周期支付率 ≥ 100%，与 ContractSummary::is_archived 同源
    // （cs 是全周期视图，不受本查询的日期筛选影响）
    let archived = match f.archived {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    };
    // 项目名称与分组键必须同口径：分组按 c.project_id（合同当前项目），名称也要
    // JOIN 到 c.project_id。用单据上的签约快照 p.project_id 会在合同换项目后
    // 「归到新项目、显示旧项目名」；四个维度共用这段 WHERE，关键词同理受影响。
    // 与 v_payment_ledger / v_payment_period 的 C11 口径保持一致。
    let sql = format!(
        "SELECT {key_expr} AS k, {label_expr} AS label, {sub_expr} AS sub, \
                COUNT(*) AS n, COALESCE(SUM(p.amount_cent), 0) AS amt \
         FROM pay_payment p \
         JOIN ct_contract c ON c.id = p.contract_id \
         LEFT JOIN prj_project pj ON pj.id = c.project_id \
         LEFT JOIN org_contractor o ON o.id = c.contractor_id \
         LEFT JOIN v_contract_summary cs ON cs.contract_id = p.contract_id \
         WHERE p.status = 'PAID' AND p.is_deleted = 0 \
           AND (?1 = '' OR p.pay_date >= ?1) \
           AND (?2 = '' OR p.pay_date <= ?2) \
           AND (?3 = -1 OR (CASE WHEN COALESCE(cs.pay_rate_bp, 0) >= 10000 THEN 1 ELSE 0 END) = ?3) \
           AND (?4 = '' OR c.contract_type = ?4) \
           AND (?5 = '' OR pj.project_name LIKE '%' || ?5 || '%' ESCAPE '\\' \
                         OR o.contractor_name LIKE '%' || ?5 || '%' ESCAPE '\\' \
                         OR c.contract_no LIKE '%' || ?5 || '%' ESCAPE '\\' \
                         OR c.contract_name LIKE '%' || ?5 || '%' ESCAPE '\\') \
         GROUP BY {key_expr} \
         ORDER BY amt DESC, label"
    );
    // 与日志筛选同口径：关键词按字面子串匹配，% / _ 不是模式
    let kw = crate::db::like_escape(f.keyword.trim());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params![
            f.from.trim(),
            f.to.trim(),
            archived,
            f.contract_type.clone().unwrap_or_default(),
            kw
        ],
        |row| {
            Ok(SummaryRow {
                key: row.get(0)?,
                label: row.get(1)?,
                sub: row.get::<_, Option<String>>(2)?,
                payment_count: row.get(3)?,
                amount: money(row.get(4)?),
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 列出所有合同及其视图比率，供 `selfcheck` 断言「视图 = 应用层」。
pub fn summary_with_expected_rate(conn: &Connection) -> Result<Vec<(String, i32, i32)>> {
    let rows = summaries(conn)?;
    Ok(rows
        .into_iter()
        .map(|s| {
            let expected = Rate::ratio(s.paid_amount, s.base_amount).bp();
            (s.contract_no, s.pay_rate.bp(), expected)
        })
        .collect())
}

/// 表结构自检：返回不满足 DB-06 的表清单（评审 M4）。
pub fn audit_column_violations(conn: &Connection) -> Result<Vec<String>> {
    let required = [
        "created_at",
        "created_by",
        "updated_at",
        "updated_by",
        "version",
    ];
    let mut tables: Vec<String> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )?;
        let it = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for t in it {
            tables.push(t?);
        }
    }
    let mut bad = Vec::new();
    for t in tables {
        if schema::AUDIT_COLUMN_EXEMPT.contains(&t.as_str()) {
            continue;
        }
        let mut cols: Vec<String> = Vec::new();
        {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({t})"))?;
            let it = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for c in it {
                cols.push(c?);
            }
        }
        let missing: Vec<&str> = required
            .iter()
            .copied()
            .filter(|c| !cols.iter().any(|x| x == c))
            .collect();
        if !missing.is_empty() {
            bad.push(format!("{t} 缺列 {missing:?}"));
        }
    }
    Ok(bad)
}

// ---------------------------------------------------------------- 档案查找
//
// 新建合同的三个输入框允许「输入任意字符 + 联想」，落库前要把文本解析成
// 具体档案：先按精确匹配找，找不到再由 service 层自动建档。
