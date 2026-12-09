//! 汇总、报表与打印取数。
//!
//! 从 `service` 门面拆出，外部仍以 `ctp_app::service::X` 引用。

use super::*;

// ---------------------------------------------------------------- 查询与对账

/// 当前可付额度（展示用，不在事务内加锁）。按「今天」判定付清条件。
pub fn quota_of(conn: &Connection, contract_id: &str) -> Result<PaymentQuota> {
    quota_on(conn, contract_id, &today_local_iso())
}

/// 指定开单日期的可付额度：界面按表单里填的开单日期实时展示，
/// 与 `register_payment` 的校验口径完全一致（交工满 2 年按开单日判定）。
pub fn quota_on(conn: &Connection, contract_id: &str, pay_date: &str) -> Result<PaymentQuota> {
    let c = repo::get_contract(conn, contract_id)?;
    let paid = repo::paid_net(conn, contract_id)?;
    let tolerance = Rate::ZERO;
    let today = today_local_iso();
    let date = if ctp_core::date::is_iso_date(pay_date) {
        pay_date
    } else {
        today.as_str()
    };
    Ok(PaymentQuota::compute(
        &c,
        paid,
        Money::ZERO,
        tolerance,
        date,
    )?)
}

/// 口径对账（H1 / 5.5 约束第 5 条）：视图 `pay_rate_bp` 必须等于 `Rate::ratio`。
/// 返回空集合即「差异为 0」。
pub fn reconcile(conn: &Connection) -> Result<Vec<RateMismatch>> {
    let mut out = Vec::new();
    for (contract_no, view_bp, app_bp) in repo::summary_with_expected_rate(conn)? {
        if view_bp != app_bp {
            out.push(RateMismatch {
                contract_no,
                view_bp,
                app_bp,
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- 报表导出

/// 汇总统计：按维度 + 筛选条件取数（R-32）。
pub fn summary_of(
    conn: &Connection,
    dim: ctp_core::ledger::SummaryDim,
    filter: &ctp_core::ledger::SummaryFilter,
) -> Result<crate::report::ReportResult> {
    let rows = repo::payment_summary(conn, dim, filter)?;
    Ok(crate::report::ReportResult::summary(
        &rows,
        dim,
        &filter.from,
        &filter.to,
        &filter_note(filter),
    ))
}

/// 把筛选条件写成一句人话（报表副标题与界面提示共用）。
/// 时间区间不进这句话——副标题里已有「统计区间」。
pub fn filter_note(f: &ctp_core::ledger::SummaryFilter) -> String {
    use ctp_core::contract::ContractType;
    let mut parts: Vec<String> = Vec::new();
    match f.archived {
        Some(true) => parts.push("归档关闭".into()),
        Some(false) => parts.push("履行中".into()),
        None => {}
    }
    if let Some(code) = f.contract_type.as_deref().filter(|s| !s.is_empty()) {
        if let Some(t) = ContractType::from_code(code) {
            parts.push(t.label().into());
        }
    }
    let kw = f.keyword.trim();
    if !kw.is_empty() {
        parts.push(format!("「{kw}」"));
    }
    parts.join(" · ")
}

/// 从视图行构造报表结果（屏幕表格与导出共用这一份）。
pub fn report_of(
    conn: &Connection,
    kind: crate::report::ReportKind,
) -> Result<crate::report::ReportResult> {
    use crate::report::{ReportKind, ReportResult};
    use ctp_core::ledger::SummaryDim;
    match kind {
        ReportKind::CategorySummary => Ok(ReportResult::category(&repo::category_summary(conn)?)),
        ReportKind::PeriodSummary => Ok(ReportResult::period(&repo::period_summary(conn)?)),
        // 汇总维度需要日期区间：CLI 走这里时用「本年年初 ~ 今天」+ 全量筛选，
        // 界面自己带上用户选的区间与筛选，走 `summary_of`
        ReportKind::SummaryProject => summary_of(
            conn,
            SummaryDim::Project,
            &range_filter(default_summary_range()),
        ),
        ReportKind::SummaryContractor => summary_of(
            conn,
            SummaryDim::Contractor,
            &range_filter(default_summary_range()),
        ),
        ReportKind::SummaryContract => summary_of(
            conn,
            SummaryDim::Contract,
            &range_filter(default_summary_range()),
        ),
        ReportKind::SummaryContractType => summary_of(
            conn,
            SummaryDim::ContractType,
            &range_filter(default_summary_range()),
        ),
        // 台账：CLI 与默认导出口径取全量；界面按筛选 / 选列自己构造结果
        ReportKind::ContractLedger => Ok(crate::report::ReportResult::contract_ledger(
            &repo::summaries(conn)?,
            crate::report::LedgerColumns::FULL,
        )),
        // 拨款一览：导出要带「合同名称 / 承包单位」，按 contract_id 关联 V1 汇总行；
        // 查不到的记录留空，不影响导出。
        ReportKind::PaymentLedger => {
            let payments = repo::list_payments(conn, None)?;
            let lookup = crate::report::payment_contract_lookup(&repo::summaries(conn)?);
            Ok(crate::report::ReportResult::payment_ledger_export(
                &payments,
                "全部合同",
                &lookup,
            ))
        }
    }
}

/// 把 `(from, to)` 变成「只限区间、其余不限」的筛选条件。
pub fn range_filter((from, to): (String, String)) -> ctp_core::ledger::SummaryFilter {
    ctp_core::ledger::SummaryFilter {
        from,
        to,
        ..Default::default()
    }
}

/// 汇总统计的默认区间：本年 1 月 1 日 ~ 今天（东八区，R-68 / C6）。
pub fn default_summary_range() -> (String, String) {
    let today = today_local_iso();
    let year = today.get(0..4).unwrap_or("2026");
    (format!("{year}-01-01"), today)
}

/// 导出一张报表到 .xlsx，并写一条 `EXPORT` 审计日志（FR-SYS-07）。
///
/// 只用 `&Connection`：导出不改业务数据，审计日志是普通 INSERT，不需要 `BEGIN IMMEDIATE`。
/// R-70：本模块是 GUI「只读查看 + 系统留痕」门面唯一允许调用的服务，
/// 只允许写 `sys_audit_log`，不得在此写入任何业务表。
pub fn export_report(
    conn: &Connection,
    kind: crate::report::ReportKind,
    path: &std::path::Path,
    operator: &str,
) -> Result<(usize, usize)> {
    let result = report_of(conn, kind)?;
    write_and_log(conn, &result, path, operator, None)
}

/// 导出**已经算好**的报表结果。
///
/// 汇总统计的区间由界面决定，不能走 `report_of` 的默认区间，所以单独开这个入口；
/// 写出的文件内容与屏幕表格同源（同一个 `ReportResult`）。
pub fn export_result(
    conn: &Connection,
    result: &crate::report::ReportResult,
    path: &std::path::Path,
    operator: &str,
) -> Result<(usize, usize)> {
    write_and_log(conn, result, path, operator, Some(&result.subtitle))
}

/// 两个导出入口共用的「写 .xlsx + 落审计日志」。
///
/// `subtitle` 只影响审计 detail 里是否多记一句口径说明，保持两个入口原有的日志内容不变；
/// 写文件、行列数、日志字段、操作者都只有这一处实现。
pub fn write_and_log(
    conn: &Connection,
    result: &crate::report::ReportResult,
    path: &std::path::Path,
    operator: &str,
    subtitle: Option<&str>,
) -> Result<(usize, usize)> {
    let (rows, cols) = crate::xlsx::write_report(result, path, operator)?;
    let mut detail = serde_json::json!({
        "report": result.kind.code(),
        "file": path.to_string_lossy(),
        "rows": rows,
        "columns": cols,
    });
    if let Some(s) = subtitle {
        detail["subtitle"] = serde_json::Value::String(s.to_string());
    }
    db::insert_audit_log(
        conn,
        "report",
        result.kind.code(),
        Some(result.kind.title()),
        "EXPORT",
        Some(&detail.to_string()),
        operator,
    )?;
    Ok((rows, cols))
}

// ---------------------------------------------------------------- 付款打印

/// 选中一张拨款单 → 解析 9 个域的取值（界面预览用）。
pub fn payment_print_data(
    conn: &Connection,
    payment_id: &str,
) -> std::result::Result<crate::print::PaymentPrintData, crate::print::PrintError> {
    crate::print::resolve(conn, payment_id)
}

/// 解析一批拨款单的版面数据：单张传一个 id，批量按顺序传多个 id。
///
/// 作废一律拒绝、顺序按传入顺序，口径见 `print::vouchers`。
/// 打印与预览都从这里取数，不存在第二套口径。
pub fn print_vouchers(
    conn: &Connection,
    payment_ids: &[String],
) -> std::result::Result<Vec<crate::paper::Voucher>, crate::print::PrintError> {
    crate::print::vouchers(conn, payment_ids)
}
