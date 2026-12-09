//! 集成测试：把评审意见中的每一条口径结论，写成可执行断言。
//!
//! | 用例 | 对应评审条目 |
//! |---|---|
//! | `比率口径_视图与应用层差异为零` | H1 / 5.5 约束第 5 条 |
//! | `已付口径_作废单不计入净额` | H2 / H5 / R-20 |
//! | `超付拦截_拒绝并给出差额` | BR-01 / E-02 |
//! | `容差固定为零_超基准即拦截` | BR-15 / R-33 |
//! | `审计价切换_已付不变基准回溯` | BR-14 / E-00 |
//! | `金额编辑留痕_已审定不改基准` | BR-22 |
//! | `草稿合同不可拨款` | 4.2.2 is_payable |
//! | `会计分类与合同类别分离` | H4 |
//! | `业务表审计列齐全` | M4 / DB-06 |

use ctp_app::service::{self, EditContract, NewContract, NewPayment};
use ctp_core::attachment::AttachmentKind;
use ctp_core::contract::ContractStatus;
use ctp_core::error::DomainError;
use ctp_core::money::Money;
use ctp_core::project::{Contractor, ContractorRole, Project};
use ctp_core::quota::BreachLevel;
use ctp_core::rate::Rate;
use ctp_store::{db, repo};
use rusqlite::Connection;

fn project_and_org(conn: &Connection) {
    let now = ctp_core::date::now_iso();
    repo::insert_project(
        conn,
        &Project {
            id: "PJ-1".into(),
            project_code: "XAJT".into(),
            project_name: "测试项目".into(),
            remark: None,
            is_deleted: false,
            version: 1,
            created_at: now.clone(),
            created_by: Some("t".into()),
            updated_at: now.clone(),
            updated_by: Some("t".into()),
        },
    )
    .unwrap();
    repo::insert_contractor(
        conn,
        &Contractor {
            id: "ORG-1".into(),
            contractor_name: "某施工单位".into(),
            role_type: ContractorRole::Construct,
            credit_code: None,
            bank_name: None,
            bank_account: None,
            remark: None,
            is_deleted: false,
            version: 1,
            created_at: now.clone(),
            created_by: Some("t".into()),
            updated_at: now,
            updated_by: Some("t".into()),
        },
    )
    .unwrap();
}

fn fixture(amount_yuan: i64) -> (Connection, String) {
    // 默认「非工程 + 已交工」：不受付清条件封顶，用于验证原始额度口径。
    fixture_with(
        amount_yuan,
        ctp_core::contract::ContractType::Service,
        Some("2020-01-01"),
    )
}

fn fixture_with(
    amount_yuan: i64,
    ctype: ctp_core::contract::ContractType,
    delivery: Option<&str>,
) -> (Connection, String) {
    let mut conn = db::open_in_memory().unwrap();
    let cid = seed_fixture(&mut conn, amount_yuan, ctype, delivery);
    (conn, cid)
}

/// 在调用方给的连接里建好「参考数据 → 项目 / 承包单位 → 一条已生效合同」，返回合同 id。
///
/// 单独抽出来是为了让文件库测试（附件体积回收必须看真实文件大小）复用同一套数据，
/// 内存库测不出「库文件有没有缩」。
fn seed_fixture(
    conn: &mut Connection,
    amount_yuan: i64,
    ctype: ctp_core::contract::ContractType,
    delivery: Option<&str>,
) -> String {
    db::init_schema(conn).unwrap();
    ctp_store::seed::seed_reference(conn, "t").unwrap();
    project_and_org(conn);
    let c = service::create_contract(
        conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "测试合同".into(),
            contract_type: ctype,
            contract_category_code: "GC".into(),
            category_id: Some("C02".into()),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-10".into(),
            original_amount: Money::from_cent(amount_yuan * 100),
            delivery_date: delivery.map(str::to_string),
            payment_terms: "按月计量支付".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();
    attach_contract(conn, &c.id);
    service::activate_contract(conn, &c.id, "t").unwrap();
    c.id
}

/// 补一份「合同正本」附件：生效校验要求它必须在位。
fn attach_contract(conn: &mut Connection, contract_id: &str) {
    service::save_attachment(
        conn,
        contract_id,
        ctp_core::attachment::AttachmentKind::Contract,
        "合同正本.pdf",
        Some("application/pdf"),
        b"%PDF-1.4 test",
        "t",
    )
    .unwrap();
}

fn pay(
    conn: &mut Connection,
    contract_id: &str,
    yuan: i64,
) -> ctp_store::Result<ctp_core::payment::Payment> {
    service::register_payment(
        conn,
        NewPayment::new(contract_id, Money::from_cent(yuan * 100), "2026-03-31"),
        "t",
    )
}

/// 多类别数据集：工程 / 服务 / 货物各一份，含一笔作废与一笔审计价。
/// 仅供本文件的「比率口径」与「会计分类」两项核对使用（R-58 起夹具不再对集成测试开放）。
fn seed_mixed(conn: &mut Connection) {
    ctp_store::seed::seed_reference(conn, "t").unwrap();
    project_and_org(conn);
    let items = [
        ("道路工程（一标段）施工总承包", "GC", "C02", 2_850_000i64),
        ("道路工程施工监理服务", "FW", "C04", 120_000),
        ("沥青混合料采购", "CL", "C03", 500_000),
    ];
    let mut ids = Vec::new();
    for (name, biz, acc, amount) in items {
        let c = service::create_contract(
            conn,
            NewContract {
                project_id: "PJ-1".into(),
                contract_name: name.into(),
                contract_category_code: biz.into(),
                category_id: Some(acc.into()),
                party_a: "某建设单位".into(),
                contractor_id: "ORG-1".into(),
                sign_date: "2026-01-10".into(),
                original_amount: Money::from_cent(amount * 100),
                payment_terms: "按月计量支付".into(),
                ..Default::default()
            },
            "t",
        )
        .unwrap();
        attach_contract(conn, &c.id);
        service::activate_contract(conn, &c.id, "t").unwrap();
        ids.push(c.id);
    }
    pay(conn, &ids[0], 1000).unwrap();
    pay(conn, &ids[0], 600).unwrap();
    service::register_audit_price(
        conn,
        &ids[1],
        Some(Money::from_cent(118_000 * 100)),
        Some("2026-10-20".into()),
        Some("某造价咨询公司".into()),
        Some("SJ-2026-0088".into()),
        "竣工结算审计完成",
        "t",
    )
    .unwrap();
    pay(conn, &ids[1], 30).unwrap();
    let wrong = pay(conn, &ids[2], 200).unwrap();
    service::void_payment(conn, &wrong.id, "金额录错，作废重登", "t").unwrap();
    pay(conn, &ids[2], 120).unwrap();
}

#[test]
fn 比率口径_视图与应用层差异为零() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    seed_mixed(&mut conn);

    assert!(
        service::reconcile(&conn).unwrap().is_empty(),
        "H1：视图与 Rate::ratio 必须逐位一致"
    );

    // 逐条复核：视图比率 = 已付 / 有效基准
    for s in repo::summaries(&conn).unwrap() {
        let expected = Rate::ratio(s.paid_amount, s.base_amount);
        assert_eq!(s.pay_rate.bp(), expected.bp(), "合同 {}", s.contract_no);
    }
}

#[test]
fn 已付口径_作废单不计入净额() {
    let (mut conn, cid) = fixture(1000);
    let p = pay(&mut conn, &cid, 300).unwrap();
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 30_000);

    service::void_payment(&mut conn, &p.id, "录错，作废重登", "t").unwrap();
    assert_eq!(
        repo::paid_net(&conn, &cid).unwrap().cent(),
        0,
        "H5：作废单不计入已付净额"
    );
    let s = repo::summary(&conn, &cid).unwrap().unwrap();
    assert_eq!(s.paid_amount.cent(), 0, "V1 与仓储必须同口径");
    assert_eq!(s.pay_rate.bp(), 0);

    // 重登后恢复
    pay(&mut conn, &cid, 200).unwrap();
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 20_000);
}

#[test]
fn 超付拦截_拒绝并给出差额() {
    let (mut conn, cid) = fixture(1000);
    pay(&mut conn, &cid, 600).unwrap();

    let err = pay(&mut conn, &cid, 500).unwrap_err();
    match err.domain() {
        Some(DomainError::QuotaExceeded {
            requested,
            available,
            over,
        }) => {
            assert_eq!(*requested, 50_000);
            assert_eq!(*available, 40_000);
            assert_eq!(*over, 10_000);
        }
        other => panic!("应为额度过错，实得 {other:?}"),
    }

    // 拦截不得写入任何流水
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 60_000);
    assert_eq!(repo::paid_payment_count(&conn, &cid).unwrap(), 1);

    // 边界：恰好用满可以通过
    pay(&mut conn, &cid, 400).unwrap();
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 100_000);
    let q = service::quota_of(&conn, &cid).unwrap();
    assert!(q.is_settled());
    assert_eq!(q.pay_rate.bp(), 10_000);
}

#[test]
fn 容差固定为零_超基准即拦截() {
    let (mut conn, cid) = fixture(1000);
    // 容差是编译期常量；即便 sys_meta 里被手工塞了非 0 值也不参与额度计算
    db::set_meta(&conn, "tol_bp", "100", "t").unwrap();

    let q = service::quota_of(&conn, &cid).unwrap();
    assert_eq!(q.tolerance.bp(), 0);
    assert_eq!(q.ceiling_amount.cent(), 100_000, "上限即有效计价基准");

    pay(&mut conn, &cid, 1000).unwrap(); // 正好付清
    let q = service::quota_of(&conn, &cid).unwrap();
    assert_eq!(q.available_amount.cent(), 0);
    assert!(!q.is_inverted, "已付等于基准不算倒挂");
    assert_eq!(q.breach_level(), BreachLevel::None);

    let err = pay(&mut conn, &cid, 1).unwrap_err();
    assert!(err.is_quota_exceeded(), "固定 0 下不允许再超基准");
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 100_000);
}

#[test]
fn 未交工合同封顶九七() {
    let (mut conn, cid) = fixture_with(1000, ctp_core::contract::ContractType::Engineering, None);

    pay(&mut conn, &cid, 700).unwrap();
    let err = pay(&mut conn, &cid, 271).unwrap_err();
    assert!(err.is_payment_blocked(), "应为付清条件拦截，实得 {err}");

    // 恰好推到有效计价基准的 97% 可以通过
    pay(&mut conn, &cid, 270).unwrap();
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 97_000);
    // 再付 1 分即被拦
    assert!(pay(&mut conn, &cid, 1).unwrap_err().is_payment_blocked());

    let q = service::quota_on(&conn, &cid, "2026-03-31").unwrap();
    assert_eq!(q.cap_bp, 9_700);
    assert_eq!(q.payable_amount.cent(), 0);
    assert!(q.limit_note.unwrap().contains("未登记交工日期"));
}

#[test]
fn 工程合同付清需审定且交工满两年() {
    // 交工 2024-06-01：距开单日 2026-03-31 不满 2 年
    let (mut conn, cid) = fixture_with(
        1000,
        ctp_core::contract::ContractType::Engineering,
        Some("2024-06-01"),
    );

    // 未审定 → 97% 封顶（上限 970 元）
    assert!(pay(&mut conn, &cid, 971).unwrap_err().is_payment_blocked());
    pay(&mut conn, &cid, 900).unwrap();

    // 补登记审计价，仍不满 2 年 → 累计上限仍是 970 元，不得付清
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(100_000)),
        None,
        None,
        None,
        "结算审定",
        "t",
    )
    .unwrap();
    let err = pay(&mut conn, &cid, 71).unwrap_err();
    assert!(
        err.is_payment_blocked(),
        "交工未满 2 年不得付清，实得 {err}"
    );
    pay(&mut conn, &cid, 70).unwrap(); // 900 + 70 = 970，恰好用满封顶

    // 交工日期提前到 2023-01-01（+2 年 = 2025-01-01 < 开单日）→ 可付清
    service::set_delivery_date(&mut conn, &cid, "2023-01-01", "t").unwrap();
    pay(&mut conn, &cid, 30).unwrap();
    let q = service::quota_on(&conn, &cid, "2026-03-31").unwrap();
    assert!(q.is_settled());
    assert_eq!(q.cap_bp, 10_000);
    assert!(q.limit_note.is_none());
}

#[test]
fn 满两年当日仍不可付清() {
    // 交工 2024-03-31，开单 2026-03-31：同日不算「大于 2 年」
    let (mut conn, cid) = fixture_with(
        1000,
        ctp_core::contract::ContractType::Engineering,
        Some("2024-03-31"),
    );
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(100_000)),
        None,
        None,
        None,
        "结算审定",
        "t",
    )
    .unwrap();
    pay(&mut conn, &cid, 970).unwrap();
    assert!(pay(&mut conn, &cid, 30).unwrap_err().is_payment_blocked());

    let q = service::quota_on(&conn, &cid, "2026-04-01").unwrap();
    assert_eq!(q.cap_bp, 10_000, "开单日推到满 2 年之后即可付清");
}

#[test]
fn 审计价切换_已付不变基准回溯() {
    let (mut conn, cid) = fixture(1000);
    pay(&mut conn, &cid, 800).unwrap();

    let c = service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000)),
        Some("2026-10-20".into()),
        Some("某造价咨询".into()),
        Some("SJ-001".into()),
        "竣工结算审定",
        "t",
    )
    .unwrap();
    assert_eq!(c.total_amount().cent(), 100_000, "合同金额只作档案");
    assert_eq!(c.effective_base().cent(), 90_000);
    assert_eq!(c.audit_reduction().cent(), 10_000);

    // 已付不变，比率与额度按新基准重算
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 80_000);
    let s = repo::summary(&conn, &cid).unwrap().unwrap();
    assert_eq!(s.base_amount.cent(), 90_000);
    assert_eq!(s.paid_amount.cent(), 80_000);
    assert_eq!(s.pay_rate.bp(), 8_889); // 800/900 = 88.888…% → 8889 bp（四舍五入）
    assert_eq!(s.available_amount.cent(), 10_000);
    assert!(!s.is_inverted);

    // 清空审计价 → 基准回退合同金额
    let c = service::register_audit_price(&mut conn, &cid, None, None, None, None, "审定撤回", "t")
        .unwrap();
    assert!(!c.is_audited());
    assert_eq!(c.effective_base().cent(), 100_000);
    assert_eq!(repo::paid_net(&conn, &cid).unwrap().cent(), 80_000);
}

#[test]
fn 金额编辑留痕_已审定不改基准() {
    let (mut conn, cid) = fixture(1000);
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000)),
        None,
        None,
        None,
        "登记审计价",
        "t",
    )
    .unwrap();

    // 必填原因
    let err = service::edit_contract_amount(&mut conn, &cid, Money::from_cent(110_000), "  ", "t")
        .unwrap_err();
    assert!(matches!(
        err.domain(),
        Some(DomainError::MissingField("金额编辑原因"))
    ));

    let c = service::edit_contract_amount(
        &mut conn,
        &cid,
        Money::from_cent(110_000),
        "设计变更增加工程量",
        "t",
    )
    .unwrap();
    assert_eq!(c.total_amount().cent(), 110_000);
    assert_eq!(c.effective_base().cent(), 90_000, "BR-14：已审定不改变基准");
    assert_eq!(c.audit_reduction().cent(), 20_000);

    // R-68（C8）：金额变更历史进独立历史表（带合同归属），不再读全局 JSON 键
    let hist: (i64, i64, i64, String) = conn
        .query_row(
            "SELECT COUNT(*), MAX(old_cent), MAX(new_cent), MAX(reason) \
             FROM ct_contract_change_history \
             WHERE contract_id = ?1 AND change_type = 'AMOUNT'",
            [&cid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(hist.0, 1);
    assert_eq!(hist.1, 100_000);
    assert_eq!(hist.2, 110_000);
    assert_eq!(hist.3, "设计变更增加工程量");
}

#[test]
fn 草稿合同不可拨款() {
    let (mut conn, cid) = fixture(1000);
    // 退回草稿：直接改状态（本期无「撤回」动作）
    let mut c = repo::get_contract(&conn, &cid).unwrap();
    c.status = ContractStatus::Draft;
    repo::update_contract(&conn, &mut c).unwrap();

    let err = pay(&mut conn, &cid, 100).unwrap_err();
    assert!(matches!(
        err.domain(),
        Some(DomainError::ContractNotPayable(_))
    ));
}

#[test]
fn 新建合同先草稿再生效后才能拨款() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);
    let c = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "新增合同".into(),
            contract_category_code: "GC".into(),
            category_id: Some("C02".into()),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-02-10".into(),
            original_amount: Money::from_cent(500_000),
            payment_terms: "按月计量支付".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();

    // 1) 新建即草稿，草稿拒付
    assert_eq!(c.status, ContractStatus::Draft);
    let err = pay(&mut conn, &c.id, 100).unwrap_err();
    assert!(matches!(
        err.domain(),
        Some(DomainError::ContractNotPayable(_))
    ));

    // 2) 没有合同附件时不允许生效（合同正本为必传项）
    let err = service::activate_contract(&mut conn, &c.id, "t").unwrap_err();
    assert!(matches!(
        err.domain(),
        Some(DomainError::AttachmentRequired(_))
    ));

    // 3) 补齐合同附件后可生效
    attach_contract(&mut conn, &c.id);
    let a = service::activate_contract(&mut conn, &c.id, "t").unwrap();
    assert_eq!(a.status, ContractStatus::Active);
    assert!(a.is_payable());

    // 4) 首笔拨款把「生效」推进到「履行中」
    pay(&mut conn, &c.id, 100).unwrap();
    let after = repo::get_contract(&conn, &c.id).unwrap();
    assert_eq!(after.status, ContractStatus::Performing);

    // 5) 已是履行中，重复生效被状态机拒绝
    assert!(service::activate_contract(&mut conn, &c.id, "t").is_err());
}

#[test]
fn 会计分类与合同类别分离() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    seed_mixed(&mut conn);

    let rows = repo::category_summary(&conn).unwrap();
    assert!(!rows.is_empty());
    for r in &rows {
        assert!(
            ctp_core::dict::is_valid_accounting_category(&r.category_code),
            "汇总必须按会计分类，实得 {} {}",
            r.category_code,
            r.category_name
        );
    }
    // 合同类别不得出现在会计分类表里
    let names: Vec<&str> = rows.iter().map(|r| r.category_name.as_str()).collect();
    for biz in ctp_core::dict::CONTRACT_CATEGORIES {
        assert!(
            !names.contains(&biz.1),
            "合同类别 {} 混入了会计分类汇总",
            biz.1
        );
    }
    // 分类合计 = 各合同有效基准之和
    let total_cat: i64 = rows.iter().map(|r| r.base_amount.cent()).sum();
    let total_contract: i64 = repo::summaries(&conn)
        .unwrap()
        .iter()
        .map(|s| s.base_amount.cent())
        .sum();
    assert_eq!(total_cat, total_contract, "分类合计必须闭合");
}

#[test]
fn 业务表审计列齐全() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    let bad = repo::audit_column_violations(&conn).unwrap();
    assert!(bad.is_empty(), "M4：{bad:?}");
}

/// 每轮导出用独立临时文件，避免并行测试互相覆盖。
fn tmp_xlsx(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ctp_{}_{}_{}.xlsx",
        tag,
        std::process::id(),
        ctp_core::date::now_iso().replace([':', '-', 'T', 'Z'], "")
    ))
}

#[test]
fn 报表导出与屏幕共用结果且写审计日志() {
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();

    // 屏幕与导出读同一份 ReportResult 构造逻辑，金额口径取自 V3 / V4 视图
    let cat = service::report_of(&conn, ctp_app::report::ReportKind::CategorySummary).unwrap();
    assert!(!cat.is_empty());
    let row = cat
        .rows
        .iter()
        .find(|r| r[0].display() == "C02")
        .expect("C02 分类应在 V3 里");
    assert_eq!(row[3].yuan(), Some(1_000_000.0));

    let path = tmp_xlsx("period");
    let (rows, cols) = service::export_report(
        &conn,
        ctp_app::report::ReportKind::PeriodSummary,
        &path,
        "t",
    )
    .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(cols, 4);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..2], b"PK", "xlsx 必须是 zip 容器");
    let _ = std::fs::remove_file(&path);

    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sys_audit_log WHERE action = 'EXPORT' \
             AND target_id = 'PERIOD_SUMMARY_V4'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "FR-SYS-07：每次导出应留一条 EXPORT 日志");
}

#[test]
fn 付款打印九域解析与中文大写() {
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();
    let pm = pay(&mut conn, &cid, 250_000).unwrap();

    let data = service::payment_print_data(&conn, &pm.id).unwrap();
    assert_eq!(data.fields.len(), 9);
    assert_eq!(
        data.get("项目名称"),
        Some("测试合同"),
        "取合同名称，非项目名称"
    );
    assert_eq!(
        data.get("中标单位"),
        Some("某施工单位"),
        "取承包单位，非发包人"
    );
    assert_eq!(data.get("合同改成元"), Some("1000000.00"));
    assert_eq!(data.get("审计价改成元"), Some("0.00"), "未审定填 0");
    assert_eq!(
        data.get("已付款改成元"),
        Some("100000.00"),
        "本次之前的累计已付"
    );
    assert_eq!(data.get("本次付款小写"), Some("250000.00"));
    assert_eq!(data.get("本次付款数大写"), Some("贰拾伍万圆整"));
    assert_eq!(data.get("本次付款后累计"), Some("350000.00"));
    assert_eq!(
        data.get("合同约定_付款条件（保持与书面合同一致）"),
        Some("按月计量支付")
    );
}

#[test]
fn 打印走版面数据且不依赖外部软件() {
    use ctp_app::print::{page_count, TemplateKind, PAYMENT_TEMPLATE};

    // 描述符仍固化 Word 模板来源（版式基准），但输出已改由 paper + GDI 直接排版
    assert_eq!(PAYMENT_TEMPLATE.kind, TemplateKind::Word);
    assert_eq!(PAYMENT_TEMPLATE.alt_kind, Some(TemplateKind::Excel));

    let (mut conn, cid) = fixture(1000);
    let pm = pay(&mut conn, &cid, 250).unwrap();

    // 9 域解析仍是唯一取数入口
    let data = service::payment_print_data(&conn, &pm.id).unwrap();
    assert_eq!(data.get("本次付款小写"), Some("250.00"));

    // 打印入口直接吐版面数据，一张两页
    let vs = service::print_vouchers(&conn, std::slice::from_ref(&pm.id)).unwrap();
    assert_eq!(vs.len(), 1);
    assert_eq!(vs[0].this_amount, "250.00");
    assert_eq!(page_count(vs.len()), 2);
    assert_eq!(vs[0].payment_no, pm.payment_no);
}

#[test]
fn 合同编号按年度递增且唯一() {
    let (mut conn, _cid) = fixture(1000);
    assert!(repo::find_contract_by_no(&conn, "HT-2026-001")
        .unwrap()
        .is_some());
    let c2 = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "第二份合同".into(),
            contract_category_code: "GC".into(),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-02-01".into(),
            original_amount: Money::from_cent(100_000),
            payment_terms: "月结".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();
    assert_eq!(c2.contract_no, "HT-2026-002");
}

#[test]
fn 合同必填项与字典校验生效() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);

    // 缺付款条款
    let err = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "无付款条款".into(),
            contract_category_code: "GC".into(),
            party_a: "甲方".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-10".into(),
            original_amount: Money::from_cent(1000),
            payment_terms: "".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap_err();
    assert!(matches!(
        err.domain(),
        Some(DomainError::MissingField("付款条款"))
    ));

    // 合同类别填成会计分类（H4 的典型误用）
    let err = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "类别串号".into(),
            contract_category_code: "C01".into(),
            party_a: "甲方".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-10".into(),
            original_amount: Money::from_cent(1000),
            payment_terms: "月结".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap_err();
    assert!(matches!(err.domain(), Some(DomainError::InvalidDict(_))));
}

// ---------------------------------------------------------------- 附件与自动建档

#[test]
fn 名称输入自动建档_同名复用不重复() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    // 刻意不插任何项目与单位：完全靠输入框文本建档

    let mk = |name: &str, date: &str| NewContract {
        project_text: Some("新建市政道路工程".into()),
        contractor_text: Some("某某建工集团有限公司".into()),
        party_a: "某某市城建局".into(),
        contract_name: name.into(),
        contract_category_code: "GC".into(),
        sign_date: date.into(),
        original_amount: Money::from_cent(100_000),
        payment_terms: "月结".into(),
        ..Default::default()
    };

    let c = service::create_contract(&mut conn, mk("自动建档一", "2026-03-01"), "t").unwrap();
    assert!(!c.project_id.is_empty());

    let projects = repo::list_projects(&conn).unwrap();
    assert_eq!(projects.len(), 1);
    assert!(projects[0].project_code.starts_with("PRJ-"));
    assert_eq!(projects[0].project_name, "新建市政道路工程");

    let orgs = repo::list_contractors(&conn).unwrap();
    assert_eq!(orgs.len(), 2, "承包单位 + 甲方各一条");
    let owner = orgs
        .iter()
        .find(|x| x.contractor_name == "某某市城建局")
        .unwrap();
    assert_eq!(owner.role_type, ContractorRole::Owner);
    let builder = orgs
        .iter()
        .find(|x| x.contractor_name == "某某建工集团有限公司")
        .unwrap();
    assert_eq!(builder.role_type, ContractorRole::Construct);

    // 第二份合同用同样三个名称：全部复用，不新增档案
    service::create_contract(&mut conn, mk("自动建档二", "2026-04-01"), "t").unwrap();
    assert_eq!(repo::list_projects(&conn).unwrap().len(), 1);
    assert_eq!(repo::list_contractors(&conn).unwrap().len(), 2);
}

#[test]
fn 附件每类一份_替换即覆盖且可删除() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);
    let c = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "附件测试".into(),
            contract_category_code: "GC".into(),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-10".into(),
            original_amount: Money::from_cent(100_000),
            payment_terms: "月结".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();

    // 没附件不能生效
    assert!(service::activate_contract(&mut conn, &c.id, "t").is_err());

    service::save_attachment(
        &mut conn,
        &c.id,
        AttachmentKind::Contract,
        "合同正本.pdf",
        Some("application/pdf"),
        b"PDF-1",
        "t",
    )
    .unwrap();
    service::save_attachment(
        &mut conn,
        &c.id,
        AttachmentKind::BidNotice,
        "中标通知书.pdf",
        None,
        b"BID",
        "t",
    )
    .unwrap();
    assert_eq!(service::list_attachments(&conn, &c.id).unwrap().len(), 2);

    // 同类再传：覆盖而不是新增
    service::save_attachment(
        &mut conn,
        &c.id,
        AttachmentKind::Contract,
        "合同正本-v2.pdf",
        None,
        b"PDF-2-longer",
        "t",
    )
    .unwrap();
    let list = service::list_attachments(&conn, &c.id).unwrap();
    assert_eq!(list.len(), 2, "同类仍是两条中的一条");
    let con = list.iter().find(|a| a.kind_code == "CONTRACT").unwrap();
    assert_eq!(con.file_name, "合同正本-v2.pdf");
    assert_eq!(con.size_bytes, 12);
    assert_eq!(
        service::attachment_bytes(&conn, &con.id).unwrap(),
        b"PDF-2-longer"
    );

    // 合同正本在位后可生效
    service::activate_contract(&mut conn, &c.id, "t").unwrap();

    // 删除后计数下降
    service::delete_attachment(&mut conn, &con.id, "t").unwrap();
    assert_eq!(service::list_attachments(&conn, &c.id).unwrap().len(), 1);
}

#[test]
fn 附件空文件与超限被拒() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);
    let c = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "附件边界".into(),
            contract_category_code: "GC".into(),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-10".into(),
            original_amount: Money::from_cent(100_000),
            payment_terms: "月结".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();

    let empty = service::save_attachment(
        &mut conn,
        &c.id,
        AttachmentKind::Contract,
        "空.pdf",
        None,
        b"",
        "t",
    )
    .unwrap_err();
    assert!(empty.to_string().contains("为空"));

    let over = vec![0u8; (ctp_core::attachment::MAX_ATTACHMENT_BYTES + 1) as usize];
    let err = service::save_attachment(
        &mut conn,
        &c.id,
        AttachmentKind::Contract,
        "超大.pdf",
        None,
        &over,
        "t",
    )
    .unwrap_err();
    assert!(err.to_string().contains("上限"));
}

/// R-32：四个汇总维度共用同一段过滤，切换维度后合计不变；
/// 项目状态 / 合同类型 / 关键词 / 日期区间四个筛选按口径生效。
#[test]
fn 汇总统计_四维度合计一致_筛选生效() {
    use ctp_core::ledger::{SummaryDim, SummaryFilter};

    // 合同一：服务类 100 万，付 40 万 → 履行中
    let (mut conn, c1) = fixture(1_000_000);
    pay(&mut conn, &c1, 400_000).unwrap();

    // 合同二：服务类 20 万，付清 → 归档关闭
    let c2 = service::create_contract(
        &mut conn,
        NewContract {
            project_id: "PJ-1".into(),
            contract_name: "测试合同二".into(),
            contract_type: ctp_core::contract::ContractType::Service,
            contract_category_code: "GC".into(),
            party_a: "某建设单位".into(),
            contractor_id: "ORG-1".into(),
            sign_date: "2026-01-15".into(),
            original_amount: Money::from_cent(200_000 * 100),
            delivery_date: Some("2020-01-01".into()),
            payment_terms: "按月计量支付".into(),
            ..Default::default()
        },
        "t",
    )
    .unwrap();
    attach_contract(&mut conn, &c2.id);
    service::activate_contract(&mut conn, &c2.id, "t").unwrap();
    pay(&mut conn, &c2.id, 200_000).unwrap();

    let all = SummaryFilter::default();
    for dim in SummaryDim::all() {
        let rows = repo::payment_summary(&conn, dim, &all).unwrap();
        let amt: i64 = rows.iter().map(|r| r.amount.cent()).sum();
        assert_eq!(amt, 600_000 * 100, "{dim:?} 全量合计应为 60 万");
        let n: i64 = rows.iter().map(|r| r.payment_count).sum();
        assert_eq!(n, 2, "{dim:?} 全量笔数应为 2");
    }

    // 按合同维度带承包单位列；报表层为 5 列
    let rows = repo::payment_summary(&conn, SummaryDim::Contract, &all).unwrap();
    assert!(
        rows.iter().all(|r| r.sub.as_deref() == Some("某施工单位")),
        "按合同维度应带出承包单位"
    );
    let r5 = service::summary_of(&conn, SummaryDim::Contract, &all).unwrap();
    assert_eq!(r5.columns.len(), 5);

    // 按合同类型的行名翻成中文（SERVICE → 服务）
    let rt = service::summary_of(&conn, SummaryDim::ContractType, &all).unwrap();
    assert!(rt.rows.iter().all(|c| matches!(
        &c[0],
        ctp_app::report::Cell::Text(t) if t == "服务"
    )));

    let sum_cent = |f: &SummaryFilter| -> i64 {
        let rows = repo::payment_summary(&conn, SummaryDim::Contract, f).unwrap();
        rows.iter().map(|r| r.amount.cent()).sum()
    };

    // 状态筛选：归档口径 = 支付率 ≥ 100%（全周期，不受区间影响）
    assert_eq!(
        sum_cent(&SummaryFilter {
            archived: Some(true),
            ..Default::default()
        }),
        200_000 * 100
    );
    assert_eq!(
        sum_cent(&SummaryFilter {
            archived: Some(false),
            ..Default::default()
        }),
        400_000 * 100
    );

    // 类型筛选：两份都是服务类；查「工程」应一无所获
    assert_eq!(
        sum_cent(&SummaryFilter {
            contract_type: Some("SERVICE".into()),
            ..Default::default()
        }),
        600_000 * 100
    );
    assert_eq!(
        sum_cent(&SummaryFilter {
            contract_type: Some("CONSTRUCT".into()),
            ..Default::default()
        }),
        0
    );

    // 关键词：项目名 / 合同名都能命中；完全不相关的词为空
    assert_eq!(
        sum_cent(&SummaryFilter {
            keyword: "测试".into(),
            ..Default::default()
        }),
        600_000 * 100
    );
    assert_eq!(
        sum_cent(&SummaryFilter {
            keyword: "毫不相干".into(),
            ..Default::default()
        }),
        0
    );

    // 日期闭区间：拨款都记在 2026-03-31
    assert_eq!(
        sum_cent(&SummaryFilter {
            from: "2026-04-01".into(),
            to: "2026-12-31".into(),
            ..Default::default()
        }),
        0
    );
    assert_eq!(
        sum_cent(&SummaryFilter {
            from: "2026-01-01".into(),
            to: "2026-03-31".into(),
            ..Default::default()
        }),
        600_000 * 100
    );
}

// ---------------------------------------------------------------- R-46 导出回归

/// 读回 xlsx 单元格文字，用来核对真正写进文件的表头 / 值。
fn xlsx_text(d: Option<&calamine::Data>) -> String {
    match d {
        Some(calamine::Data::String(s)) => s.clone(),
        Some(calamine::Data::Float(f)) => f.to_string(),
        Some(calamine::Data::Int(i)) => i.to_string(),
        Some(calamine::Data::Empty) | None => String::new(),
        Some(other) => format!("{other:?}"),
    }
}

/// R-46：合同台账导出选列后，Excel 只含所选字段，列名与顺序与选择一致；
/// 数据行仍取自同一份 `ReportResult`（筛选 / 排序后的结果）。
#[test]
fn 合同台账导出选列只写所选字段且顺序一致() {
    use calamine::Reader;
    use ctp_app::report::ReportKind;
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();

    let result = service::report_of(&conn, ReportKind::ContractLedger).unwrap();
    assert_eq!(result.columns.len(), 9, "完整台账仍是 9 列");
    let picked = result
        .select_columns(&["project_status", "contract_name", "paid_amount"])
        .unwrap();
    assert_eq!(picked.rows.len(), result.rows.len());

    let path = tmp_xlsx("contract_select");
    let (rows, cols) = service::export_result(&conn, &picked, &path, "t").unwrap();
    assert_eq!(rows, 1);
    assert_eq!(cols, 3);

    let mut wb: calamine::Xlsx<_> = calamine::open_workbook(&path).unwrap();
    let range = wb.worksheet_range("合同台账").unwrap();
    assert_eq!(xlsx_text(range.get_value((2, 0))), "项目状态");
    assert_eq!(xlsx_text(range.get_value((2, 1))), "合同名称");
    assert_eq!(xlsx_text(range.get_value((2, 2))), "累计已付（元）");
    assert_eq!(xlsx_text(range.get_value((2, 3))), "", "不应有第 4 列");
    assert_eq!(xlsx_text(range.get_value((3, 1))), "测试合同");
    let _ = std::fs::remove_file(&path);
}

/// R-46：拨款一览导出按 `contract_id` 补齐合同名称 / 承包单位，
/// 且与原有导出链路（保存结果、审计日志、列数）兼容。
#[test]
fn 拨款一览导出补齐合同名称与承包单位() {
    use calamine::Reader;
    use ctp_app::report::ReportKind;
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();

    let result = service::report_of(&conn, ReportKind::PaymentLedger).unwrap();
    assert_eq!(result.columns.len(), 7);
    assert_eq!(result.columns[5].title, "合同名称");
    assert_eq!(result.columns[6].title, "承包单位");
    assert_eq!(result.rows[0][5].display(), "测试合同");
    assert_eq!(result.rows[0][6].display(), "某施工单位");

    let path = tmp_xlsx("payment_fields");
    let (rows, cols) =
        service::export_report(&conn, ReportKind::PaymentLedger, &path, "t").unwrap();
    assert_eq!((rows, cols), (1, 7));
    let mut wb: calamine::Xlsx<_> = calamine::open_workbook(&path).unwrap();
    let range = wb.worksheet_range("拨款一览").unwrap();
    assert_eq!(xlsx_text(range.get_value((2, 5))), "合同名称");
    assert_eq!(xlsx_text(range.get_value((2, 6))), "承包单位");
    assert_eq!(xlsx_text(range.get_value((3, 5))), "测试合同");
    assert_eq!(xlsx_text(range.get_value((3, 6))), "某施工单位");
    let _ = std::fs::remove_file(&path);

    // 两个导出入口共用写文件 + 日志实现，EXPORT 留痕次数不变
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sys_audit_log WHERE action = 'EXPORT' \
             AND target_id = 'PAYMENT_LEDGER_V1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

/// R-46：查不到合同信息时，两列留空且导出照常完成。
#[test]
fn 拨款一览导出合同字段缺失留空不影响导出() {
    use ctp_app::report::{PaymentContractLookup, ReportResult};
    let (conn, _cid) = fixture(1_000_000);
    let row = ctp_core::payment::Payment {
        id: "PM-X".into(),
        payment_no: "BK-X".into(),
        contract_id: "CT-NOT-IN-LOOKUP".into(),
        amount_cent: Money::from_cent(123_456),
        ..Default::default()
    };
    let empty: PaymentContractLookup = PaymentContractLookup::new();
    let result = ReportResult::payment_ledger_export(&[row], "全部合同", &empty);
    assert_eq!(result.rows[0][5].display(), "");
    assert_eq!(result.rows[0][6].display(), "");
    let path = tmp_xlsx("payment_missing");
    let (rows, cols) = service::export_result(&conn, &result, &path, "t").unwrap();
    assert_eq!((rows, cols), (1, 7));
    let _ = std::fs::remove_file(&path);
}

/// R-50：信息修改只落主档字段，编号 / 金额 / 状态保持不动，版本自增并写审计。
#[test]
fn 信息修改只动主档并写审计留痕() {
    let (mut conn, cid) = fixture(1_000_000);
    let before = repo::get_contract(&conn, &cid).unwrap();

    let edited = service::update_contract_master(
        &mut conn,
        &cid,
        EditContract {
            contract_name: "测试合同（更名）".into(),
            project_text: "XJ 测试项目".into(),
            contractor_text: "某施工单位".into(),
            party_a: "某建设单位".into(),
            contract_type: before.contract_type,
            contract_category_code: "GC".into(),
            sign_date: "2026-01-10".into(),
            duration_days: 120,
            planned_start: Some("2026-03-01".into()),
            planned_end: Some("2026-06-28".into()),
            pricing_method: before.pricing_method,
            retention_rate_bp: 500,
            payment_terms: "按月计量支付".into(),
            remark: Some("补充备注".into()),
            bid_method: None,
            open_bid_date: None,
            project_leader: Some("张三".into()),
            contact_info: None,
            bid_agent_text: None,
            confirm_type_change: false,
        },
        "合同名称笔误更正",
        "t",
    )
    .unwrap();

    let changes = edited.changes.clone();
    let after = edited.contract;
    assert_eq!(after.contract_name, "测试合同（更名）");
    assert_eq!(after.duration_days, 120);
    assert_eq!(after.planned_end.as_deref(), Some("2026-06-28"));
    assert_eq!(after.retention_rate_bp, 500);
    assert_eq!(after.project_id, "PJ-1", "按文本回解析到同一档案");
    assert_eq!(after.contractor_id, "ORG-1");
    // 不在修改范围的字段一律原样
    assert_eq!(after.contract_no, before.contract_no, "编号不可变");
    assert_eq!(
        after.original_amount_cent, before.original_amount_cent,
        "金额不在此改"
    );
    assert_eq!(after.status, before.status, "状态不在此改");
    assert_eq!(after.version, before.version + 1, "乐观锁版本应自增");

    // R-51：返回的变更清单是成功弹窗与审计日志的共同来源
    assert!(
        changes.iter().any(|c| c.field == "合同名称"),
        "变更清单必须含合同名称：{changes:?}"
    );
    assert!(
        !changes.iter().any(|c| c.field == "所属项目"),
        "指向同一档案时不该记成项目变更：{changes:?}"
    );
    let long = changes
        .iter()
        .find(|c| c.field == "备注")
        .expect("备注有变，应在清单里");
    assert!(long.long_text, "备注属于长文本，审计只记「已修改」");
    assert_eq!(long.audit_text(), "备注：已修改");

    let detail: String = conn
        .query_row(
            "SELECT detail FROM sys_audit_log WHERE action='EDIT_CONTRACT' ORDER BY created_at DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(detail.contains("合同名称笔误更正"), "必须带原因：{detail}");
    assert!(detail.contains("合同名称"), "必须记字段级变化：{detail}");
    assert!(detail.contains("工期"), "必须记字段级变化：{detail}");
}

/// R-50：空原因、原样提交都要被拒绝，且不留审计噪声。
#[test]
fn 信息修改拒绝空原因与无改动() {
    let (mut conn, cid) = fixture(1_000_000);
    let c = repo::get_contract(&conn, &cid).unwrap();
    let same = || EditContract {
        contract_name: c.contract_name.clone(),
        project_text: "XAJT".into(),
        contractor_text: "某施工单位".into(),
        party_a: c.party_a.clone(),
        contract_type: c.contract_type,
        contract_category_code: c.contract_category_code.clone(),
        sign_date: c.sign_date.clone(),
        duration_days: c.duration_days,
        planned_start: c.planned_start.clone(),
        planned_end: c.planned_end.clone(),
        pricing_method: c.pricing_method,
        retention_rate_bp: c.retention_rate_bp,
        payment_terms: c.payment_terms.clone(),
        remark: c.remark.clone(),
        bid_method: c.bid_method.clone(),
        open_bid_date: c.open_bid_date.clone(),
        project_leader: c.project_leader.clone(),
        contact_info: c.contact_info.clone(),
        bid_agent_text: None,
        confirm_type_change: false,
    };

    let err = service::update_contract_master(&mut conn, &cid, same(), "   ", "t").unwrap_err();
    assert!(
        format!("{err}").contains("修改原因"),
        "空原因必须拒绝：{err}"
    );

    let err = service::update_contract_master(&mut conn, &cid, same(), "检查", "t").unwrap_err();
    assert!(
        format!("{err}").contains("没有修改任何内容"),
        "无改动不应产生流水：{err}"
    );
    assert!(
        !format!("{err}").contains("口径违例"),
        "「没改动」不是口径问题，不该顶违例的帽子：{err}"
    );

    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='EDIT_CONTRACT'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "被拒绝的提交不能留审计");
}

/// 造一份「除了指定字段外全都沿用库里的值」的修改入参。
fn edit_like(c: &ctp_core::contract::Contract, project_text: &str) -> EditContract {
    EditContract {
        contract_name: c.contract_name.clone(),
        project_text: project_text.into(),
        contractor_text: "某施工单位".into(),
        party_a: c.party_a.clone(),
        contract_type: c.contract_type,
        contract_category_code: c.contract_category_code.clone(),
        sign_date: c.sign_date.clone(),
        duration_days: c.duration_days,
        planned_start: c.planned_start.clone(),
        planned_end: c.planned_end.clone(),
        pricing_method: c.pricing_method,
        retention_rate_bp: c.retention_rate_bp,
        payment_terms: c.payment_terms.clone(),
        remark: c.remark.clone(),
        bid_method: c.bid_method.clone(),
        open_bid_date: c.open_bid_date.clone(),
        project_leader: c.project_leader.clone(),
        contact_info: c.contact_info.clone(),
        bid_agent_text: None,
        confirm_type_change: false,
    }
}

/// 再加一个项目档案：合同改项目时用。
fn add_project(conn: &Connection, id: &str, code: &str, name: &str) {
    let now = ctp_core::date::now_iso();
    repo::insert_project(
        conn,
        &Project {
            id: id.into(),
            project_code: code.into(),
            project_name: name.into(),
            remark: None,
            is_deleted: false,
            version: 1,
            created_at: now.clone(),
            created_by: Some("t".into()),
            updated_at: now,
            updated_by: Some("t".into()),
        },
    )
    .unwrap();
}

/// R-51：修改所属项目时名称优先。
///
/// 用户把「XAJT 测试项目」改成「XAJT 另一个项目」（旧编码留在框里），
/// 必须解析到名称段指向的项目，而不是退回旧编码对应的项目后报「没有修改任何内容」。
#[test]
fn 修改所属项目_名称优先不被旧编码劫持() {
    let (mut conn, cid) = fixture(1_000_000);
    add_project(&conn, "PJ-2", "PRJ-2026-002", "另一个项目");
    let before = repo::get_contract(&conn, &cid).unwrap();

    let edited = service::update_contract_master(
        &mut conn,
        &cid,
        edit_like(&before, "XAJT 另一个项目"),
        "项目归属更正",
        "t",
    )
    .unwrap();

    assert_eq!(edited.contract.project_id, "PJ-2", "应按名称段解析到新项目");
    let row = edited
        .changes
        .iter()
        .find(|c| c.field == "所属项目")
        .expect("项目变了必须进变更清单");
    assert_eq!(row.old, "测试项目", "弹窗里的原值用项目名称，不带编码");
    assert_eq!(row.new, "另一个项目");

    // 只写名称、只写编码也都应命中同一条档案
    for text in ["另一个项目", "PRJ-2026-002", "PRJ-2026-002 另一个项目"] {
        let before = repo::get_contract(&conn, &cid).unwrap();
        let edited =
            service::update_contract_master(&mut conn, &cid, edit_like(&before, text), "核对", "t");
        match edited {
            Ok(e) => assert_eq!(e.contract.project_id, "PJ-2", "「{text}」应指向 PJ-2"),
            // 已经指向 PJ-2 时再提交同值会走「没有修改任何内容」，同样说明解析正确
            Err(e) => assert!(
                format!("{e}").contains("没有修改任何内容"),
                "「{text}」不应报其他错误：{e}"
            ),
        }
    }
}

/// R-51：编码命中但名称被改成新名字时，按名称段新建档案，不静默回退旧项目。
#[test]
fn 修改所属项目_名称改成新名字按新名称建档() {
    let (mut conn, cid) = fixture(1_000_000);
    let before = repo::get_contract(&conn, &cid).unwrap();

    let edited = service::update_contract_master(
        &mut conn,
        &cid,
        edit_like(&before, "XAJT 二期工程"),
        "项目拆分",
        "t",
    )
    .unwrap();

    assert_ne!(
        edited.contract.project_id, "PJ-1",
        "不能退回旧编码对应的项目"
    );
    let projects = repo::list_projects(&conn).unwrap();
    let p = projects
        .iter()
        .find(|p| p.id == edited.contract.project_id)
        .expect("应已建档");
    assert_eq!(p.project_name, "二期工程", "编码前缀不该进项目名称");
    assert!(p.project_code.starts_with("PRJ-"), "新档案自动编码");
    assert_eq!(
        edited
            .changes
            .iter()
            .find(|c| c.field == "所属项目")
            .map(|c| c.new.as_str()),
        Some("二期工程")
    );
}

// ---------------------------------------------------------------- R-52

fn action_count(conn: &Connection, action: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM sys_audit_log WHERE action = ?1",
        [action],
        |r| r.get(0),
    )
    .unwrap()
}

/// R-52 / P2·P3·P4：金额、审计价、交工日期重复提交 —— 不写历史、不写日志，
/// 也不能顶「口径违例」的帽子（那不是违规，只是没变化）。
#[test]
fn 同值提交不写历史也不顶口径违例() {
    let (mut conn, cid) = fixture(1_000_000);

    // —— 合同金额：与库里完全一致
    let c = repo::get_contract(&conn, &cid).unwrap();
    let err = service::edit_contract_amount(&mut conn, &cid, c.original_amount_cent, "复核", "t")
        .unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("金额未变化"), "{msg}");
    assert!(!msg.contains("口径违例"), "「没变化」不是口径问题：{msg}");

    // —— 审计价：先登记，再原样提交（弹窗预填的就是现值）
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000_000)),
        Some("2026-03-01".into()),
        Some("某造价咨询".into()),
        Some("SH-001".into()),
        "结算审定",
        "t",
    )
    .unwrap();
    let logs_before = action_count(&conn, "SET_AUDIT_PRICE");
    let hist_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ct_contract_change_history \
             WHERE contract_id = ?1 AND change_type = 'AUDIT_PRICE'",
            [&cid],
            |r| r.get(0),
        )
        .unwrap();
    let err = service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000_000)),
        Some("2026-03-01".into()),
        Some("某造价咨询".into()),
        Some("SH-001".into()),
        "复核",
        "t",
    )
    .unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("审计价信息未变化"), "{msg}");
    assert!(!msg.contains("口径违例"), "「没变化」不是口径问题：{msg}");
    assert_eq!(
        action_count(&conn, "SET_AUDIT_PRICE"),
        logs_before,
        "同值不该多写一条日志"
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM ct_contract_change_history \
             WHERE contract_id = ?1 AND change_type = 'AUDIT_PRICE'",
            [&cid],
            |r| r.get::<_, i64>(0),
        )
        .unwrap(),
        hist_before,
        "同值不该多写一条审计价历史"
    );

    // —— 交工日期：fixture 已登记 2020-01-01
    let logs_before = action_count(&conn, "SET_DELIVERY_DATE");
    let err = service::set_delivery_date(&mut conn, &cid, "2020-01-01", "t").unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("交工日期未变化"), "{msg}");
    assert!(!msg.contains("口径违例"), "「没变化」不是口径问题：{msg}");
    assert_eq!(
        action_count(&conn, "SET_DELIVERY_DATE"),
        logs_before,
        "同值不该多写一条日志"
    );
}

/// R-52 / P6：单位文本带编码前缀时按名称段认领，不再建出「ORG-1 某施工单位」
/// 这样的重复档案（系统没有档案维护界面，重复项无法合并）。
#[test]
fn 承包单位写成编码加名称不重复建档() {
    let (mut conn, _cid) = fixture(1_000_000);
    let org_count = repo::list_contractors(&conn).unwrap().len();

    let mk = |name: &str, contractor_text: &str| NewContract {
        project_text: Some("测试项目".into()),
        contractor_text: Some(contractor_text.to_string()),
        contract_name: name.into(),
        contract_type: ctp_core::contract::ContractType::Service,
        contract_category_code: "GC".into(),
        party_a: "某建设单位".into(),
        sign_date: "2026-02-01".into(),
        original_amount: Money::from_cent(10_000_000),
        payment_terms: "按月计量支付".into(),
        ..Default::default()
    };

    // 已存在的单位：整串里带编码，仍应复用 ORG-1，不新增档案
    let c =
        service::create_contract(&mut conn, mk("编码前缀复用", "ORG-1 某施工单位"), "t").unwrap();
    assert_eq!(c.contractor_id, "ORG-1", "编码前缀不该绕开已有档案");
    assert_eq!(
        repo::list_contractors(&conn).unwrap().len(),
        org_count,
        "单位档案数量不应增加"
    );

    // 新单位：建档时只写名称段，前缀不进入单位名称
    let c2 = service::create_contract(&mut conn, mk("编码前缀新建", "ORG-9 新单位"), "t").unwrap();
    let orgs = repo::list_contractors(&conn).unwrap();
    let made = orgs
        .iter()
        .find(|o| o.id == c2.contractor_id)
        .expect("应已建档");
    assert_eq!(made.contractor_name, "新单位", "编码前缀不该进单位名称");
    assert_eq!(orgs.len(), org_count + 1, "只应新增一条");
}

// ---------------------------------------------------------------- R-56

/// R-56：变更明细里的合同类别用中文名，不把 GC / SB 编码直接递给用户。
///
/// 比较口径沿用现有实现（表单输入值 vs 库中旧值），本测试只校验展示层转换：
/// 旧值应为「工程款」、新值应为「设备款」，与界面下拉显示一致。
#[test]
fn 修改合同类别_变更明细显示中文名() {
    let (mut conn, cid) = fixture(1_000_000);
    let before = repo::get_contract(&conn, &cid).unwrap();
    assert_eq!(before.contract_category_code, "GC", "样例库应为工程款");

    let mut input = edit_like(&before, "测试项目");
    input.contract_category_code = "SB".into();

    let edited = service::update_contract_master(&mut conn, &cid, input, "类别更正", "t").unwrap();
    let row = edited
        .changes
        .iter()
        .find(|c| c.field == "合同类别")
        .expect("类别变了必须进变更清单");
    assert_eq!(row.old, "工程款", "修改前用中文名");
    assert_eq!(row.new, "设备款", "修改后用中文名");
}

/// R-67：审计价弹窗要回填「上次填的变更原因」，数据来源只能是该合同最近一条
/// `SET_AUDIT_PRICE` 日志 —— `audit_price_history` 是全局单键、不带合同 id，无法按合同取。
#[test]
fn 最近一次审计价原因按合同取且只取原因段() {
    let (mut conn, cid) = fixture(1000);
    assert_eq!(
        service::last_audit_reason(&conn, &cid),
        None,
        "从未登记过审计价时应退回默认原因"
    );

    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000)),
        Some("2026-10-20".into()),
        Some("某造价咨询".into()),
        Some("SJ-001".into()),
        "竣工结算审定",
        "t",
    )
    .unwrap();
    assert_eq!(
        service::last_audit_reason(&conn, &cid).as_deref(),
        Some("竣工结算审定"),
        "detail 形如「审计价 X（原 Y）：原因」，只能取冒号后的原因"
    );

    // 再登记一次：应取最新那条，而不是第一次的
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(88_000)),
        None,
        None,
        None,
        "复审核减",
        "t",
    )
    .unwrap();
    assert_eq!(
        service::last_audit_reason(&conn, &cid).as_deref(),
        Some("复审核减")
    );

    // 不存在的合同不能串到别人的原因上
    assert_eq!(service::last_audit_reason(&conn, "CT-NOT-EXIST"), None);
}

/// R-67：附件替换后库文件必须真的回落，且同一类只留一条记录。
///
/// 缺陷现象是「替换后数据库占用只增不减」：SQLite 的 `ON CONFLICT DO UPDATE`
/// 只把旧 BLOB 占的页挂回 freelist，文件高水位不回落。这里用**文件库**验证
/// `save_attachment` 之后确实做了物理压缩，同时确认没有留下第二行旧记录。
#[test]
fn 替换附件后库文件回落且只留一条() {
    let dir = std::env::temp_dir().join(format!("ctp-att-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("t.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut conn = db::open(path.to_str().unwrap()).unwrap();
    // WAL 模式下新写入先落在 -wal 里，主库文件暂时不变 —— 量「占用」要把两边加起来
    let size_of = |p: &std::path::Path| -> u64 {
        ["", "-wal"]
            .iter()
            .filter_map(|s| std::fs::metadata(format!("{}{s}", p.display())).ok())
            .map(|m| m.len())
            .sum()
    };
    let cid = seed_fixture(
        &mut conn,
        1000,
        ctp_core::contract::ContractType::Service,
        Some("2020-01-01"),
    );

    let big = vec![b'A'; 3 * 1024 * 1024];
    service::save_attachment(
        &mut conn,
        &cid,
        AttachmentKind::AuditReport,
        "审计报告-大.pdf",
        Some("application/pdf"),
        &big,
        "t",
    )
    .unwrap();
    let before = size_of(&path);
    assert!(
        before > 2 * 1024 * 1024,
        "前置：写入 3 MB 附件后占用应该够大，实际 {before}"
    );

    let small = b"%PDF-1.4 small".to_vec();
    service::save_attachment(
        &mut conn,
        &cid,
        AttachmentKind::AuditReport,
        "审计报告-小.pdf",
        Some("application/pdf"),
        &small,
        "t",
    )
    .unwrap();
    let after = size_of(&path);
    assert!(
        after * 2 < before,
        "替换成小文件后库文件应回落，实际 {before} → {after}"
    );

    let list = service::list_attachments(&conn, &cid).unwrap();
    let same: Vec<_> = list
        .iter()
        .filter(|a| a.kind_code == AttachmentKind::AuditReport.code())
        .collect();
    assert_eq!(same.len(), 1, "同一类附件只能留一条记录，不能插新行");
    assert_eq!(same[0].file_name, "审计报告-小.pdf");
    assert_eq!(same[0].size_bytes, small.len() as i64);
    assert_eq!(
        service::attachment_bytes(&conn, &same[0].id).unwrap(),
        small,
        "读回来的必须是新内容，旧内容不能残留"
    );

    drop(conn);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

/// 重构门禁：删除附件后必须物理回收空间（R-67 `VACUUM`），且不留业务行。
///
/// 与上面的「替换压缩」互为对偶：删除路径单独走 `delete_attachment`，
/// 若漏掉 `db::compact`，文件高水位不回落，用户看到的是「删了也不省空间」。
#[test]
fn 删除附件后库文件回落且不留业务行() {
    let dir = std::env::temp_dir().join(format!("ctp-del-att-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("t.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut conn = db::open(path.to_str().unwrap()).unwrap();
    let size_of = |p: &std::path::Path| -> u64 {
        ["", "-wal"]
            .iter()
            .filter_map(|s| std::fs::metadata(format!("{}{s}", p.display())).ok())
            .map(|m| m.len())
            .sum()
    };
    let cid = seed_fixture(
        &mut conn,
        1000,
        ctp_core::contract::ContractType::Service,
        Some("2020-01-01"),
    );

    let big = vec![b'B'; 3 * 1024 * 1024];
    let a = service::save_attachment(
        &mut conn,
        &cid,
        AttachmentKind::AuditReport,
        "审计报告.pdf",
        Some("application/pdf"),
        &big,
        "t",
    )
    .unwrap();
    let before = size_of(&path);
    assert!(before > 2 * 1024 * 1024, "前置：写入 3 MB 附件后占用应够大");
    // seed_fixture 自带一份「合同正本」，因此这里只能断言被删的那一条消失，
    // 不能断言整个附件列表为空。
    let before_rows = service::list_attachments(&conn, &cid).unwrap().len();

    service::delete_attachment(&mut conn, &a.id, "t").unwrap();
    let after = size_of(&path);
    assert!(
        after * 2 < before,
        "删除后库文件应回落，实际 {before} → {after}"
    );
    let left = service::list_attachments(&conn, &cid).unwrap();
    assert_eq!(left.len(), before_rows - 1, "删除后应恰好少一条附件行");
    assert!(
        left.iter().all(|x| x.id != a.id),
        "删除后不应残留被删的业务行"
    );

    drop(conn);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

// ==================== R-68 数据安全回归 ====================
// 每条对应风险清单里的一个修复点：先构造「修复前会写坏数据」的场景，
// 再断言被挡下 / 落库正确。

/// C1：编辑金额不得低于累计已付，否则支付率倒挂、该合同此后再也付不出款。
#[test]
fn r68_金额编辑不得低于累计已付() {
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 800_000).unwrap();

    let err = service::edit_contract_amount(
        &mut conn,
        &cid,
        Money::from_cent(50_000_000),
        "工程量核减",
        "t",
    )
    .unwrap_err();
    assert!(
        matches!(
            err.domain(),
            Some(DomainError::AmountBelowFloor { floor, .. }) if *floor == 80_000_000
        ),
        "应报「金额低于下限」且下限=已付，实得 {err}"
    );
    assert_eq!(
        repo::get_contract(&conn, &cid)
            .unwrap()
            .original_amount_cent
            .cent(),
        100_000_000,
        "被拒的编辑不能改库"
    );

    // 恰好等于已付（正好付清）是允许的
    service::edit_contract_amount(
        &mut conn,
        &cid,
        Money::from_cent(80_000_000),
        "按实结算",
        "t",
    )
    .unwrap();
}

/// C1：审计价同样是下限，低于审定结论会与结算口径冲突。
#[test]
fn r68_金额编辑不得低于审计价() {
    let (mut conn, cid) = fixture(1_000_000);
    service::register_audit_price(
        &mut conn,
        &cid,
        Some(Money::from_cent(90_000_000)),
        Some("2026-06-01".into()),
        Some("审计局".into()),
        Some("RPT-1".into()),
        "结算审定",
        "t",
    )
    .unwrap();

    let err =
        service::edit_contract_amount(&mut conn, &cid, Money::from_cent(85_000_000), "下调", "t")
            .unwrap_err();
    assert!(
        matches!(
            err.domain(),
            Some(DomainError::AmountBelowFloor { floor, .. }) if *floor == 90_000_000
        ),
        "下限应取审计价，实得 {err}"
    );
}

/// C2：作废合同不得再改任何计价类字段（此前只有金额 / 交工日期有守卫）。
#[test]
fn r68_作废合同拒绝一切计价类变更() {
    let (mut conn, cid) = fixture(1_000_000);
    service::void_contract(&mut conn, &cid, "t").unwrap();

    let cases = [
        (
            "合同金额",
            service::edit_contract_amount(
                &mut conn,
                &cid,
                Money::from_cent(90_000_000),
                "复核",
                "t",
            )
            .unwrap_err(),
        ),
        (
            "审计价",
            service::register_audit_price(
                &mut conn,
                &cid,
                Some(Money::from_cent(90_000_000)),
                None,
                None,
                None,
                "复核",
                "t",
            )
            .unwrap_err(),
        ),
        (
            "交工日期",
            service::set_delivery_date(&mut conn, &cid, "2026-06-01", "t").unwrap_err(),
        ),
    ];
    for (tag, err) in cases {
        assert!(
            matches!(err.domain(), Some(DomainError::IllegalState(_))),
            "{tag} 应被作废守卫拦下，实得 {err}"
        );
    }
    let c = repo::get_contract(&conn, &cid).unwrap();
    assert_eq!(c.original_amount_cent.cent(), 100_000_000);
    assert!(c.audit_price().is_none(), "审计价不能被写进作废合同");
}

/// C9：合同类型决定封顶规则，变更必须二次确认且首次不得落库。
#[test]
fn r68_合同类型变更必须二次确认() {
    use ctp_core::contract::ContractType;
    let (mut conn, cid) = fixture(1_000_000);
    let c = repo::get_contract(&conn, &cid).unwrap();
    assert_eq!(c.contract_type, ContractType::Service);
    let mut input = edit_like(&c, "XAJT");
    input.contract_type = ContractType::Engineering;

    let err = service::update_contract_master(&mut conn, &cid, input.clone(), "类型纠正", "t")
        .unwrap_err();
    assert!(
        matches!(err.domain(), Some(DomainError::NeedConfirm(_))),
        "首次提交应要求确认，实得 {err}"
    );
    assert_eq!(
        repo::get_contract(&conn, &cid).unwrap().contract_type,
        ContractType::Service,
        "未确认不该落库"
    );

    input.confirm_type_change = true;
    let edited = service::update_contract_master(&mut conn, &cid, input, "类型纠正", "t").unwrap();
    assert_eq!(edited.contract.contract_type, ContractType::Engineering);
}

/// C11：合同改项目后，拨款归集跟着合同的当前项目走，不再停在签约快照。
#[test]
fn r68_拨款归集按合同当前项目() {
    let (mut conn, cid) = fixture(1_000_000);
    add_project(&conn, "PJ-2", "PRJ-2026-002", "另一个项目");
    pay(&mut conn, &cid, 100_000).unwrap();
    let c = repo::get_contract(&conn, &cid).unwrap();
    service::update_contract_master(
        &mut conn,
        &cid,
        edit_like(&c, "另一个项目"),
        "项目调整",
        "t",
    )
    .unwrap();

    for (view, label) in [
        ("v_payment_period", "期间统计"),
        ("v_payment_ledger", "拨款台账"),
    ] {
        let pid: String = conn
            .query_row(&format!("SELECT project_id FROM {view} LIMIT 1"), [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pid, "PJ-2", "{label} 不该停在签约时的旧项目 PJ-1");
    }
}

/// C12：作废合同仍在台账里看得见，但不进合计，且合计行 / 副标题写明口径。
#[test]
fn r68_台账合计排除作废合同并标注() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);

    let mut ids = Vec::new();
    for name in ["正常合同", "作废合同"] {
        let c = service::create_contract(
            &mut conn,
            NewContract {
                project_id: "PJ-1".into(),
                contract_name: name.into(),
                contract_type: ctp_core::contract::ContractType::Service,
                contract_category_code: "FW".into(),
                category_id: Some("C04".into()),
                party_a: "某建设单位".into(),
                contractor_id: "ORG-1".into(),
                sign_date: "2026-01-10".into(),
                original_amount: Money::from_cent(10_000_000),
                payment_terms: "按月计量".into(),
                ..Default::default()
            },
            "t",
        )
        .unwrap();
        ids.push(c.id);
    }
    service::void_contract(&mut conn, &ids[1], "t").unwrap();

    let rows = repo::summaries(&conn).unwrap();
    assert_eq!(rows.len(), 2, "作废合同仍要在台账里看得见");
    let r =
        ctp_app::report::ReportResult::contract_ledger(&rows, ctp_app::report::LedgerColumns::FULL);
    assert_eq!(r.totals[0].display(), "合计（不含作废 1 份）");
    assert!(
        r.subtitle.contains("合计不含作废 1 份"),
        "导出副标题要说明口径：{}",
        r.subtitle
    );
    // 金额合计只累加未作废的那一份（10_000_000 分 = 100,000 元）
    assert!(
        r.totals[3].display().contains("100,000"),
        "两份都算会变成 200,000：{}",
        r.totals[3].display()
    );
}

/// #5：附件替换走 upsert（主键不变），审计日志必须指向真实存在的那条记录。
#[test]
fn r68_附件替换日志不指向幽灵id() {
    let (mut conn, cid) = fixture(1_000_000);
    let saved = service::save_attachment(
        &mut conn,
        &cid,
        AttachmentKind::Contract,
        "合同正本-更名.pdf",
        Some("application/pdf"),
        b"%PDF-1.4 replaced",
        "t",
    )
    .unwrap();

    let logged_id: String = conn
        .query_row(
            "SELECT target_id FROM sys_audit_log \
             WHERE action='UPSERT' AND target_type='ct_contract_attachment' \
             ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(logged_id, saved.id, "日志 id 必须是 upsert 后的真实主键");
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ct_contract_attachment WHERE id=?1",
            [&saved.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "日志指向的附件必须真实存在");
}

/// C15：作废最后一笔已付后合同回退「生效」；通用「生效」入口不得被反向放行。
#[test]
fn r68_作废最后一笔后状态回退且不可重复生效() {
    let (mut conn, cid) = fixture(1_000_000);
    let p = pay(&mut conn, &cid, 100_000).unwrap();
    assert_eq!(
        repo::get_contract(&conn, &cid).unwrap().status,
        ContractStatus::Performing
    );
    assert!(
        service::activate_contract(&mut conn, &cid, "t").is_err(),
        "履行中合同不能被通用生效入口反向放行"
    );

    service::void_payment(&mut conn, &p.id, "登记有误", "t").unwrap();
    assert_eq!(
        repo::get_contract(&conn, &cid).unwrap().status,
        ContractStatus::Active,
        "已付清零应回退生效"
    );
    pay(&mut conn, &cid, 50_000).unwrap();
    assert_eq!(
        repo::get_contract(&conn, &cid).unwrap().status,
        ContractStatus::Performing,
        "重新付款应再次推进履行中"
    );
}

/// 变更历史按合同分表且带前后值；旧版 sys_meta 全局 JSON 数组已整体移除。
#[test]
fn r68_变更历史按合同分表且带前后值() {
    let (mut conn, cid) = fixture(1_000_000);
    for (cent, reason) in [(110_000_000, "变更一"), (120_000_000, "变更二")] {
        service::edit_contract_amount(&mut conn, &cid, Money::from_cent(cent), reason, "t")
            .unwrap();
    }
    let (n, old, new): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), MIN(old_cent), MAX(new_cent) FROM ct_contract_change_history \
             WHERE contract_id=?1 AND change_type='AMOUNT'",
            [&cid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(n, 2, "两条变更都要留在本合同名下");
    assert_eq!(old, 100_000_000);
    assert_eq!(new, 120_000_000);
    // 旧版 sys_meta 全局 JSON 数组已整体移除：库里不应再有那两个键
    let legacy_keys: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sys_meta WHERE meta_key IN \
             ('contract_amount_history','audit_price_history')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_keys, 0, "旧 JSON 历史键不应再被写入");
}

// ---------------------------------------------------------------- R-69 数据准确性回归

/// 合同换项目后，按项目汇总的分组键、项目名称、关键词必须都跟着当前项目走。
/// 旧实现分组用 c.project_id、名称却 JOIN p.project_id（签约快照），必然错位。
#[test]
fn r69_按项目汇总的名称与分组键同口径() {
    use ctp_core::ledger::{SummaryDim, SummaryFilter};
    let (mut conn, cid) = fixture(1_000_000);
    let now = ctp_core::date::now_iso();
    repo::insert_project(
        &conn,
        &Project {
            id: "PJ-2".into(),
            project_code: "YXM".into(),
            project_name: "乙项目".into(),
            remark: None,
            is_deleted: false,
            version: 1,
            created_at: now.clone(),
            created_by: Some("t".into()),
            updated_at: now,
            updated_by: Some("t".into()),
        },
    )
    .unwrap();
    pay(&mut conn, &cid, 100_000).unwrap();
    // 只改主档，拨款单上的 project_id 仍是 PJ-1 的签约快照
    conn.execute(
        "UPDATE ct_contract SET project_id = 'PJ-2' WHERE id = ?1",
        [&cid],
    )
    .unwrap();

    let rows =
        repo::payment_summary(&conn, SummaryDim::Project, &SummaryFilter::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "PJ-2", "分组键按合同当前项目");
    assert_eq!(rows[0].label, "乙项目", "显示名不能仍是旧项目");

    let f_new = SummaryFilter {
        keyword: "乙项目".into(),
        ..Default::default()
    };
    assert_eq!(
        repo::payment_summary(&conn, SummaryDim::Project, &f_new)
            .unwrap()
            .len(),
        1,
        "新项目名应能筛到"
    );
    let f_old = SummaryFilter {
        keyword: "测试项目".into(),
        ..Default::default()
    };
    assert!(
        repo::payment_summary(&conn, SummaryDim::Project, &f_old)
            .unwrap()
            .is_empty(),
        "旧项目名不该再匹配这份合同"
    );

    // 四个维度共用同一段 FROM / WHERE，切换维度合计不能变
    let totals: Vec<i64> = SummaryDim::all()
        .iter()
        .map(|d| {
            repo::payment_summary(&conn, *d, &SummaryFilter::default())
                .unwrap()
                .iter()
                .map(|r| r.amount.cent())
                .sum()
        })
        .collect();
    assert!(
        totals.iter().all(|x| *x == totals[0]),
        "四个维度合计应一致：{totals:?}"
    );
    assert_eq!(totals[0], 100_000 * 100);
}

/// 空库 → 建合同 → 拨款 → 作废：视图 / 应用层 / 期间汇总 / 报表合计逐位对齐。
#[test]
fn r69_端到端写入与报表口径一致() {
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();
    let p2 = pay(&mut conn, &cid, 200_000).unwrap();
    service::void_payment(&mut conn, &p2.id, "登记有误", "t").unwrap();

    // 1) 视图 paid_cent == 应用层 paid_net
    let s = repo::summary(&conn, &cid).unwrap().unwrap();
    assert_eq!(s.paid_amount.cent(), 100_000 * 100);
    assert_eq!(
        repo::paid_net(&conn, &cid).unwrap().cent(),
        s.paid_amount.cent()
    );

    // 2) 期间统计（v_payment_period）合计 == 已付净额
    let period_total: i64 = repo::period_summary(&conn)
        .unwrap()
        .iter()
        .map(|r| r.amount.cent())
        .sum();
    assert_eq!(period_total, s.paid_amount.cent());

    // 3) 拨款一览：明细保留作废行，合计只累加未作废
    let payments = repo::list_payments(&conn, Some(&cid)).unwrap();
    assert_eq!(payments.len(), 2);
    let ledger = ctp_app::report::ReportResult::payment_ledger(&payments, "测试合同");
    assert_eq!(ledger.rows.len(), 2, "作废行仍要看得见");
    let live: i64 = payments
        .iter()
        .filter(|p| p.status != ctp_core::payment::PaymentStatus::Void)
        .map(|p| p.amount_cent.cent())
        .sum();
    assert_eq!(
        ledger.totals[2].yuan(),
        Some(live as f64 / 100.0),
        "屏幕合计不能把作废单算回来"
    );

    // 4) 无迁移：库内不再写结构版本标记
    assert!(db::get_meta(&conn, "schema_version").unwrap().is_none());
    assert!(db::get_meta(&conn, "tol_bp").unwrap().is_none());
}

/// 拨款单的任何回写路径都要过实体校验，不能把金额改成 0 / 日期改非法。
#[test]
fn r69_拨款单回写也过实体校验() {
    let (mut conn, cid) = fixture(1_000_000);
    let p = pay(&mut conn, &cid, 100_000).unwrap();
    let mut bad = p.clone();
    bad.amount_cent = Money::ZERO;
    assert!(
        repo::update_payment(&conn, &mut bad).is_err(),
        "金额为 0 的拨款单不能回写"
    );
    let still = repo::get_payment(&conn, &p.id).unwrap();
    assert_eq!(still.amount_cent.cent(), 100_000 * 100, "库内值未被污染");
}

/// 附件名只留安全的 basename，避免「另存为」把库里的名字当路径拼接。
#[test]
fn r69_附件名净化掉路径与保留字符() {
    let (mut conn, cid) = fixture(1_000_000);
    let a = service::save_attachment(
        &mut conn,
        &cid,
        AttachmentKind::AuditReport,
        r"..\..\Windows\system.ini:evil?.pdf",
        None,
        b"audit-content",
        "t",
    )
    .unwrap();
    assert_eq!(a.file_name, "system.inievil.pdf");
    assert!(!a.file_name.contains('\\') && !a.file_name.contains('/'));
    assert!(
        service::save_attachment(
            &mut conn,
            &cid,
            AttachmentKind::AuditReport,
            "..",
            None,
            b"x",
            "t",
        )
        .is_err(),
        "纯路径名应被拒绝"
    );
}

// ---------------------------------------------------------------- R-70 写入路径回归

/// 组合写入的基线数据：空库 + 字典 + 一份项目 / 单位。
fn r70_base() -> Connection {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    ctp_store::seed::seed_reference(&conn, "t").unwrap();
    project_and_org(&conn);
    conn
}

fn r70_input(name: &str) -> NewContract {
    NewContract {
        project_id: "PJ-1".into(),
        contract_name: name.into(),
        contract_type: ctp_core::contract::ContractType::Service,
        contract_category_code: "FW".into(),
        category_id: Some("C04".into()),
        party_a: "某建设单位".into(),
        contractor_id: "ORG-1".into(),
        sign_date: "2026-01-10".into(),
        original_amount: Money::from_cent(10_000_000),
        payment_terms: "按月计量".into(),
        ..Default::default()
    }
}

fn r70_rows(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// 「新建合同 + 附件 + 生效」任一步失败必须整体回滚：
/// 合同、附件、自动建档、CREATE 日志都不留半截数据。
#[test]
fn r70_组合写入失败整体回滚() {
    let mut conn = r70_base();
    let atts = vec![
        service::AttachmentInput {
            kind: AttachmentKind::AuditReport,
            file_name: "审计报告.pdf".into(),
            mime_type: None,
            content: b"ok".to_vec(),
        },
        // 第二个附件内容为空，必须在同一个事务里被挡下
        service::AttachmentInput {
            kind: AttachmentKind::AuditReport,
            file_name: "空文件.pdf".into(),
            mime_type: None,
            content: Vec::new(),
        },
    ];
    let err =
        service::create_contract_bundle(&mut conn, r70_input("半截数据测试"), &atts, false, "t");
    assert!(err.is_err(), "空附件必须让整次写入失败");
    assert_eq!(
        r70_rows(&conn, "SELECT COUNT(*) FROM ct_contract"),
        0,
        "合同必须回滚"
    );
    assert_eq!(
        r70_rows(&conn, "SELECT COUNT(*) FROM ct_contract_attachment"),
        0,
        "第一个附件也必须回滚"
    );
    assert_eq!(
        r70_rows(&conn, "SELECT COUNT(*) FROM sys_audit_log"),
        0,
        "CREATE 日志必须回滚"
    );
    assert_eq!(
        r70_rows(&conn, "SELECT COUNT(*) FROM prj_project"),
        1,
        "不应多建项目档案"
    );

    // 勾选立即生效但缺合同正本：同样整体回滚，不再留下「已建但生效失败」的合同
    let only_audit = vec![service::AttachmentInput {
        kind: AttachmentKind::AuditReport,
        file_name: "审计报告.pdf".into(),
        mime_type: None,
        content: b"ok".to_vec(),
    }];
    assert!(service::create_contract_bundle(
        &mut conn,
        r70_input("缺正本测试"),
        &only_audit,
        true,
        "t",
    )
    .is_err());
    assert_eq!(r70_rows(&conn, "SELECT COUNT(*) FROM ct_contract"), 0);
    assert_eq!(
        r70_rows(&conn, "SELECT COUNT(*) FROM ct_contract_attachment"),
        0
    );
}

/// 成功路径与原先逐条提交等价：合同生效、两份附件在位、留痕齐全；
/// 组合路径同样执行附件名净化（R-69 口径不能在这里漏掉）。
#[test]
fn r70_组合写入成功与逐条提交等价() {
    let mut conn = r70_base();
    let atts = vec![
        service::AttachmentInput {
            kind: AttachmentKind::Contract,
            file_name: r"..\..\Windows\合同正本.pdf".into(),
            mime_type: Some("application/pdf".into()),
            content: b"%PDF-1.4 test".to_vec(),
        },
        service::AttachmentInput {
            kind: AttachmentKind::AuditReport,
            file_name: "审计报告.pdf".into(),
            mime_type: None,
            content: b"audit".to_vec(),
        },
    ];
    let c = service::create_contract_bundle(&mut conn, r70_input("组合写入"), &atts, true, "t")
        .unwrap();
    assert_eq!(
        repo::get_contract(&conn, &c.id).unwrap().status,
        ContractStatus::Active
    );
    let list = repo::list_attachments(&conn, &c.id).unwrap();
    assert_eq!(list.len(), 2);
    assert!(
        list.iter()
            .all(|a| !a.file_name.contains('/') && !a.file_name.contains('\\')),
        "组合写入也必须净化附件名"
    );
    // 甲方名称首次出现会自动建档，也写一条 CREATE；按对象类型区分才精确
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='CREATE' AND target_type='ct_contract'"
        ),
        1
    );
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='UPSERT'"
        ),
        2
    );
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='ACTIVATE'"
        ),
        1
    );
}

/// 导出是「只读查看 + 系统留痕」：只允许写 sys_audit_log，业务表一行都不能改。
#[test]
fn r70_导出只写审计日志不改业务表() {
    let (mut conn, cid) = fixture(1_000_000);
    pay(&mut conn, &cid, 100_000).unwrap();
    let before = {
        let n = |t: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        };
        (
            n("ct_contract"),
            n("pay_payment"),
            n("ct_contract_attachment"),
        )
    };
    let path = tmp_xlsx("r70_export_only_log");
    service::export_report(
        &conn,
        ctp_app::report::ReportKind::PeriodSummary,
        &path,
        "t",
    )
    .unwrap();
    let _ = std::fs::remove_file(&path);
    let after = {
        let n = |t: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        };
        (
            n("ct_contract"),
            n("pay_payment"),
            n("ct_contract_attachment"),
        )
    };
    assert_eq!(before, after, "导出不得改动任何业务表");
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='EXPORT'"
        ),
        1,
        "导出仍须留痕"
    );
}

/// 首笔拨款的状态迁移与作废回退各有独立动作码，不再把「回退」显示成「生效」。
#[test]
fn r70_首笔拨款与作废回退各有独立动作码() {
    let (mut conn, cid) = fixture(1_000_000);
    let p = pay(&mut conn, &cid, 100_000).unwrap();
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='PERFORMING'"
        ),
        1,
        "首笔拨款应留一条状态迁移日志"
    );
    service::void_payment(&mut conn, &p.id, "填错", "t").unwrap();
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='REVERT_ACTIVE'"
        ),
        1,
        "回退应留一条独立日志"
    );
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='ACTIVATE'"
        ),
        1,
        "回退不应复用 ACTIVATE（fixture 里只有初次生效那一条）"
    );
}

/// 库里出现无法识别的招标方式码时：仍可编辑、非法码不写回 CHECK 列、原码留在留痕里。
#[test]
fn r70_未知招标方式码可编辑且归一为null() {
    let (mut conn, cid) = fixture(1_000_000);
    conn.execute_batch("PRAGMA ignore_check_constraints = ON")
        .unwrap();
    conn.execute(
        "UPDATE ct_contract SET bid_method = 'LEGACY_X' WHERE id = ?1",
        [&cid],
    )
    .unwrap();
    conn.execute_batch("PRAGMA ignore_check_constraints = OFF")
        .unwrap();

    let c = repo::get_contract(&conn, &cid).unwrap();
    assert!(matches!(
        c.bid_method,
        Some(ctp_core::contract::BidMethod::Unknown(_))
    ));
    assert!(c.validate().is_ok(), "实体层不再阻断编辑");

    let mut input = edit_like(&c, "测试项目");
    input.remark = Some("R-70 回归".into());
    let out = service::update_contract_master(&mut conn, &cid, input, "回归", "t");
    assert!(out.is_ok(), "含未知码的合同应能保存：{:?}", out.err());

    let raw: Option<String> = conn
        .query_row(
            "SELECT bid_method FROM ct_contract WHERE id = ?1",
            [&cid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(raw.is_none(), "未知码不得写回 CHECK 约束列");
    let detail: String = conn
        .query_row(
            "SELECT COALESCE(detail,'') FROM sys_audit_log WHERE action='EDIT_CONTRACT' \
             ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        detail.contains("LEGACY_X"),
        "原码应留在审计留痕里：{detail}"
    );
}

/// 空串归一为 NULL；关联档案 id 不存在时给可读业务错误而不是外键约束异常。
#[test]
fn r70_空串归一为null且不存在关联档案被拒() {
    let mut conn = r70_base();
    let bad = NewContract {
        project_id: "PJ-NOT-EXIST".into(),
        ..r70_input("不存在的项目")
    };
    let err = service::create_contract(&mut conn, bad, "t").unwrap_err();
    assert!(
        err.to_string().contains("所属项目"),
        "应给出业务错误：{err}"
    );

    let c = service::create_contract(
        &mut conn,
        NewContract {
            remark: Some("   ".into()),
            planned_start: Some("".into()),
            project_leader: Some("  ".into()),
            ..r70_input("空串归一")
        },
        "t",
    )
    .unwrap();
    let got = repo::get_contract(&conn, &c.id).unwrap();
    assert!(got.remark.is_none(), "空白备注应写 NULL");
    assert!(got.planned_start.is_none(), "空串日期应写 NULL");
    assert!(got.project_leader.is_none(), "空白负责人应写 NULL");
}

/// 操作日志只保留一次性清空入口：保底 200 条 + 一条 CLEAR 留痕。
#[test]
fn r70_清空日志保底留痕() {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    for _ in 0..205 {
        db::insert_audit_log(
            &conn,
            "ct_contract",
            "CT-1",
            Some("合同"),
            "CREATE",
            Some("明细"),
            "t",
        )
        .unwrap();
    }
    let n = ctp_app::logs::clear(&mut conn, "t").unwrap();
    assert_eq!(n, 5, "205 条只删最旧 5 条");
    assert_eq!(
        ctp_app::logs::total(&conn).unwrap(),
        201,
        "200 条 + 1 条留痕"
    );
    assert_eq!(
        r70_rows(
            &conn,
            "SELECT COUNT(*) FROM sys_audit_log WHERE action='CLEAR'"
        ),
        1
    );
}
