//! R-86：写 API 的「返回实体 == 库内终态」契约测试，以及导入查重 / 项目取号的护栏。
//!
//! | 用例 | 对应条目 |
//! |---|---|
//! | `组合建档返回生效合同的最新快照` | D1（create_contract_bundle 丢弃 activate 返回值） |
//! | `七条写路径返回实体与库内一致` | D1（版本只在 SQL 侧推进，内存快照未跟上） |
//! | `导入查重与写入同事务` | D2（查重靠内存快照 → 跨进程重复建档） |
//! | `作废合同不占导入查重位` | D3（查重源复用台账视图，作废合同仍占位） |
//! | `手工新建不拦同名同单位` | D2 口径：唯一性只约束导入链路 |
//! | `项目编码撞号自动跳过` | D4（取号无撞号重试） |

use ctp_app::service::{self, AttachmentInput, EditContract, NewContract};
use ctp_core::attachment::AttachmentKind;
use ctp_core::contract::{Contract, ContractStatus, ContractType};
use ctp_core::money::Money;
use ctp_store::{db, repo};
use rusqlite::Connection;

fn setup() -> Connection {
    let mut conn = db::open_in_memory().unwrap();
    db::init_schema(&mut conn).unwrap();
    conn
}

/// 建一份草稿合同（同一项目名 + 同一承包单位名会复用同一份档案）。
fn new_contract(name: &str) -> NewContract {
    NewContract {
        project_id: String::new(),
        project_text: Some("某市政道路工程".into()),
        contractor_id: String::new(),
        contractor_text: Some("某施工单位".into()),
        contract_name: name.into(),
        contract_type: ContractType::Engineering,
        contract_category_code: "GC".into(),
        party_a: "某建设单位".into(),
        sign_date: "2026-01-10".into(),
        original_amount: Money::from_cent(10_000_000),
        payment_terms: "按月计量支付".into(),
        ..Default::default()
    }
}

fn attach(conn: &mut Connection, contract_id: &str) {
    service::save_attachment(
        conn,
        contract_id,
        AttachmentKind::Contract,
        "合同正本.pdf",
        Some("application/pdf"),
        b"%PDF-1.4 test",
        "t",
    )
    .unwrap();
}

/// 断言返回实体与库内快照逐字段一致（只看版本与状态，这两项是 R-86 的靶点）。
#[track_caller]
fn assert_same_as_db(conn: &Connection, c: &Contract) {
    let dbc = repo::get_contract(conn, &c.id).unwrap();
    assert_eq!(
        c.version, dbc.version,
        "{} 返回实体的版本 {} 与库内 {} 不一致",
        c.contract_no, c.version, dbc.version
    );
    assert_eq!(
        c.status, dbc.status,
        "{} 返回实体的状态与库内不一致",
        c.contract_no
    );
}

#[test]
fn 组合建档返回生效合同的最新快照() {
    let mut conn = setup();
    let a = [AttachmentInput {
        kind: AttachmentKind::Contract,
        file_name: "合同正本.pdf".into(),
        mime_type: Some("application/pdf".into()),
        content: b"%PDF-1.4 test".to_vec(),
    }];
    let c =
        service::create_contract_bundle(&mut conn, new_contract("甲合同"), &a, true, "t").unwrap();

    assert_eq!(c.status, ContractStatus::Active, "返回对象应是已生效状态");
    assert_same_as_db(&conn, &c);

    // 基于返回实体再保存一次：版本已同步，不该报「已被并发修改」
    let mut again = c.clone();
    again.remark = Some("二次保存".into());
    repo::update_contract(&conn, &mut again).expect("返回实体的版本应与库内一致");
    assert_same_as_db(&conn, &again);
}

#[test]
fn 七条写路径返回实体与库内一致() {
    let mut conn = setup();

    // 1) 生效
    let draft = service::create_contract(&mut conn, new_contract("甲合同"), "t").unwrap();
    attach(&mut conn, &draft.id);
    let activated = service::activate_contract(&mut conn, &draft.id, "t").unwrap();
    assert_same_as_db(&conn, &activated);

    // 2) 编辑主档
    let edit = service::update_contract_master(
        &mut conn,
        &draft.id,
        EditContract {
            contract_name: "甲合同（修）".into(),
            project_text: "某市政道路工程".into(),
            contractor_text: "某施工单位".into(),
            party_a: "某建设单位".into(),
            contract_type: ContractType::Engineering,
            contract_category_code: "GC".into(),
            sign_date: "2026-01-10".into(),
            duration_days: 0,
            planned_start: None,
            planned_end: None,
            pricing_method: None,
            retention_rate_bp: 300,
            payment_terms: "按月计量支付".into(),
            remark: None,
            bid_method: None,
            open_bid_date: None,
            project_leader: None,
            contact_info: None,
            bid_agent_text: None,
            confirm_type_change: false,
        },
        "更正名称",
        "t",
    )
    .unwrap();
    assert_same_as_db(&conn, &edit.contract);

    // 3) 编辑金额
    let amount = service::edit_contract_amount(
        &mut conn,
        &draft.id,
        Money::from_cent(12_000_000),
        "调增",
        "t",
    )
    .unwrap();
    assert_same_as_db(&conn, &amount);

    // 4) 登记审计价
    let audit = service::register_audit_price(
        &mut conn,
        &draft.id,
        Some(Money::from_cent(11_500_000)),
        Some("2026-02-01".into()),
        Some("某造价咨询公司".into()),
        Some("SJ-001".into()),
        "结算审计",
        "t",
    )
    .unwrap();
    assert_same_as_db(&conn, &audit);

    // 5) 登记交工日期
    let delivery = service::set_delivery_date(&mut conn, &draft.id, "2026-06-30", "t").unwrap();
    assert_same_as_db(&conn, &delivery);

    // 6) 首笔拨款会推进合同到「履行中」，拨款单本身也要带回新版本
    let p = service::register_payment(
        &mut conn,
        service::NewPayment::new(&draft.id, Money::from_cent(1_000_000), "2026-07-01"),
        "t",
    )
    .unwrap();
    let dbp = repo::get_payment(&conn, &p.id).unwrap();
    assert_eq!(p.version, dbp.version, "拨款单返回版本应与库内一致");
    assert_eq!(dbp.status, p.status);

    // 7) 作废最后一笔 → 合同回退，拨款单版本同样要跟上
    let voided = service::void_payment(&mut conn, &p.id, "重复登记", "t").unwrap();
    let dbp = repo::get_payment(&conn, &p.id).unwrap();
    assert_eq!(voided.version, dbp.version, "作废后返回版本应与库内一致");
    let c = repo::get_contract(&conn, &draft.id).unwrap();
    assert_eq!(c.status, ContractStatus::Active, "已付清零应回退「生效」");

    // 8) 作废合同
    let voided_c = service::void_contract(&mut conn, &draft.id, "t").unwrap();
    assert_same_as_db(&conn, &voided_c);
    assert_eq!(voided_c.status, ContractStatus::Void);
}

#[test]
fn 导入查重与写入同事务() {
    let mut conn = setup();
    service::create_contract_checked(&mut conn, new_contract("甲合同"), "t").unwrap();

    let err = service::create_contract_checked(&mut conn, new_contract("甲合同"), "t")
        .expect_err("同名同单位应被判为重复");
    let msg = err.to_string();
    assert!(msg.contains("疑似重复导入"), "实际提示：{msg}");
    assert!(msg.contains("HT-"), "提示应指出已存在的合同编号：{msg}");

    // 换名字就不算重复
    service::create_contract_checked(&mut conn, new_contract("乙合同"), "t").unwrap();
}

#[test]
fn 作废合同不占导入查重位() {
    let mut conn = setup();
    let c = service::create_contract_checked(&mut conn, new_contract("甲合同"), "t").unwrap();
    attach(&mut conn, &c.id);
    service::activate_contract(&mut conn, &c.id, "t").unwrap();
    service::void_contract(&mut conn, &c.id, "t").unwrap();

    // 作废后重签同一份：允许，且两条记录共存、靠状态区分
    let again = service::create_contract_checked(&mut conn, new_contract("甲合同"), "t")
        .expect("作废合同不应继续占用查重位");
    assert_ne!(again.id, c.id);
    assert_eq!(again.status, ContractStatus::Draft);
}

#[test]
fn 手工新建不拦同名同单位() {
    let mut conn = setup();
    service::create_contract(&mut conn, new_contract("甲合同"), "t").unwrap();
    // 补充协议 / 同单位分期合同是合法场景，手工录入不判重
    service::create_contract(&mut conn, new_contract("甲合同"), "t")
        .expect("手工新建不应被导入侧的查重规则拦住");
}

#[test]
fn 项目编码撞号自动跳过() {
    let mut conn = setup();
    let year = ctp_core::date::now_iso()[..4].to_string();

    // 造出「序号落后于库内实际编码」的典型情形：库里已有 001，但序号表还没有记录
    let now = ctp_core::date::now_iso();
    repo::insert_project(
        &conn,
        &ctp_core::project::Project {
            id: "PRJ-EXIST".into(),
            project_code: format!("PRJ-{year}-001"),
            project_name: "既有项目".into(),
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

    // 自动建档会先取到 001（撞号）→ 跳过重取 002
    service::create_contract(&mut conn, new_contract("甲合同"), "t").unwrap();

    let codes: Vec<String> = repo::list_projects(&conn)
        .unwrap()
        .into_iter()
        .map(|p| p.project_code)
        .collect();
    assert!(
        codes.contains(&format!("PRJ-{year}-002")),
        "撞号后应跳到 002，实际：{codes:?}"
    );
    assert!(
        !codes.contains(&format!("PRJ-{year}-003")),
        "只应跳过一个号，实际：{codes:?}"
    );
}
