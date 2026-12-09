//! 弹窗表单数据结构与默认值。
//!
//! 纯状态，不含绘制逻辑；从 `dialogs` 门面拆出，外部路径保持不变。

use super::*;

/// 新建时暂存于内存的附件。点「保存合同」才随合同一起落库，
/// 避免合同保存失败时在库里留下孤儿附件。
pub struct PendingAttachment {
    pub kind: AttachmentKind,
    pub file_name: String,
    pub mime: Option<String>,
    pub bytes: Vec<u8>,
}

impl PendingAttachment {
    pub fn size_label(&self) -> String {
        let n = self.bytes.len();
        if n < 1024 {
            format!("{n} B")
        } else if n < 1024 * 1024 {
            format!("{:.0} KB", n as f64 / 1024.0)
        } else {
            format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
        }
    }
}

/// 新建合同表单（两步：基本信息 → 附件）。
pub struct ContractForm {
    /// 0 = 基本信息，1 = 附件
    pub step: usize,
    pub name: String,
    /// 所属项目：可输入项目编码或名称
    pub project_text: String,
    /// 承包单位：可输入任意名称
    pub contractor_text: String,
    /// 发包人（甲方）：可输入任意名称
    pub party_a: String,
    pub ctype_idx: usize,
    pub category_idx: usize,
    pub sign_date: String,
    pub amount: String,
    pub duration: String,
    pub planned_start: String,
    pub planned_end: String,
    /// R-50：上一次由「工期 + 计划开工」自动写入的值。
    /// 与当前 `planned_end` 一致 = 仍在自动状态；不一致 = 用户手改过，停止同步。
    pub planned_end_auto: Option<String>,
    /// R-50：用户是否在本次弹窗里动过「计划交工」。
    /// 只影响提示文案——打开弹窗时既有的旧值不该被标成「已手动修改」。
    pub planned_end_dirty: bool,
    /// 交工日期（YYYY-MM-DD），选填。
    pub delivery_date: String,
    pub pricing_idx: usize,
    pub retention: String,
    pub terms: String,
    pub remark: String,
    /// 招标方式下拉索引：0/1/2 对应公开招标/政府采购/直接发包（R-57 去掉「未选」，默认 0）。
    pub bid_method_idx: usize,
    /// 开标时间（YYYY-MM-DD），选填。
    pub open_bid_date: String,
    /// 项目负责人，选填。
    pub project_leader: String,
    /// 联系方式，选填。
    pub contact_info: String,
    /// 招标代理名称（保存时若为新名称，自动建档为 Agent 角色）。
    pub bid_agent_text: String,
    /// 保存后立即置为「生效」，否则存为草稿。
    pub activate: bool,
    /// 四类附件，每类至多一条
    pub attachments: Vec<PendingAttachment>,
}

impl Default for ContractForm {
    fn default() -> Self {
        Self {
            step: 0,
            name: String::new(),
            project_text: String::new(),
            contractor_text: String::new(),
            party_a: String::new(),
            ctype_idx: 0,
            category_idx: 0,
            // R-68（C6）：业务默认日期按东八区，0–8 点不再少一天
            sign_date: today_local_iso(),
            amount: String::new(),
            duration: String::new(),
            planned_start: String::new(),
            planned_end: String::new(),
            planned_end_auto: None,
            planned_end_dirty: false,
            delivery_date: String::new(),
            pricing_idx: 1,
            retention: "3".into(),
            terms: "按月计量支付，进度款支付至已完工程量的 80%，竣工验收后支付至 97%，质保金 3% 满一年退还。".into(),
            remark: String::new(),
            bid_method_idx: 0,
            open_bid_date: String::new(),
            project_leader: String::new(),
            contact_info: String::new(),
            bid_agent_text: String::new(),
            activate: true,
            attachments: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------- 合同信息修改（R-50）

/// 合同主档修改表单。
///
/// 字段范围与 `service::EditContract` 一致：**金额、编号、审计价、状态、交工日期
/// 都不在这里**，它们各有专门的留痕入口，从这里改会绕过历史表。
pub struct EditContractForm {
    pub contract_id: String,
    /// 只读展示，不可修改
    pub contract_no: String,
    pub name: String,
    /// 项目名称（不含编码），与新建时手输的内容一致；编码只在联想候选里作为检索线索
    pub project_text: String,
    pub contractor_text: String,
    pub party_a: String,
    pub ctype_idx: usize,
    /// 原合同类型（R-68 / C9）：类型决定付清条件与封顶规则，变更需两击确认。
    pub orig_type: ContractType,
    /// 已确认过的目标类型：只有再次点击时选的仍是它才放行提交；
    /// 用户确认后又改选别的类型，回到「重新确认」。
    pub confirmed_type: Option<ContractType>,
    pub category_idx: usize,
    pub sign_date: String,
    pub duration: String,
    pub planned_start: String,
    pub planned_end: String,
    pub planned_end_auto: Option<String>,
    pub planned_end_dirty: bool,
    pub pricing_idx: usize,
    pub retention: String,
    pub terms: String,
    pub remark: String,
    /// 招标方式当前值（R-68 / C3）：直接持有 `BidMethod`，库里若是未知编码
    /// （`Unknown("XX")`）则原样保着，不改下拉就原样写回，不会丢成 NULL。
    pub bid_method: BidMethod,
    pub open_bid_date: String,
    pub project_leader: String,
    pub contact_info: String,
    pub bid_agent_text: String,
    /// 必填：任何主档变更都要能回答「为什么改」
    pub reason: String,
    pub error: Option<String>,
}

impl EditContractForm {
    /// 用当前合同预填表单。
    ///
    /// 项目 / 承包单位 / 招标代理要转成展示名，否则用户打开看到的是内部 id。
    /// 项目只填**名称**、不带编码：新建时用户录的就是名称，两处显示保持一致，
    /// 也避免编码前缀留在框里被误当成「已选定的项目」（R-51）。
    /// `planned_end_auto` 留空：进入修改页时既有交工日期一律视为「已有值」，
    /// 只要用户不改工期与开工日，就不会被自动计算覆盖。
    pub fn from_contract(
        c: &Contract,
        projects: &[ctp_core::project::Project],
        contractors: &[ctp_core::project::Contractor],
    ) -> Self {
        let project_text = project_name_by_id(projects, &c.project_id).unwrap_or_default();
        let contractor_text = contractors
            .iter()
            .find(|x| x.id == c.contractor_id)
            .map(|x| x.contractor_name.clone())
            .unwrap_or_default();
        let bid_agent_text = c
            .bid_agent_id
            .as_ref()
            .and_then(|id| contractors.iter().find(|x| &x.id == id))
            .map(|x| x.contractor_name.clone())
            .unwrap_or_default();

        let ctype_idx = CONTRACT_TYPES
            .iter()
            .position(|t| *t == c.contract_type)
            .unwrap_or(0);
        let category_idx = dict::CONTRACT_CATEGORIES
            .iter()
            .position(|(code, _)| *code == c.contract_category_code)
            .unwrap_or(0);
        let pricing_idx = match c.pricing_method {
            None => 0,
            Some(PricingMethod::LumpSum) => 1,
            Some(PricingMethod::UnitPrice) => 2,
            Some(PricingMethod::CostPlus) => 3,
        };
        // R-57：历史空值在修改窗里预选「公开招标」，但只有用户点保存才会写库，
        // 详情页仍按实际值显示「—」。R-68（C3）：未知编码（Unknown）原样保留，
        // 下拉显示「未知(XXX)」，不改就不会被写成 NULL。
        let bid_method = c.bid_method.clone().unwrap_or(BidMethod::Open);

        Self {
            contract_id: c.id.clone(),
            contract_no: c.contract_no.clone(),
            name: c.contract_name.clone(),
            project_text,
            contractor_text,
            party_a: c.party_a.clone(),
            ctype_idx,
            orig_type: c.contract_type,
            confirmed_type: None,
            category_idx,
            sign_date: c.sign_date.clone(),
            duration: if c.duration_days > 0 {
                c.duration_days.to_string()
            } else {
                String::new()
            },
            planned_start: c.planned_start.clone().unwrap_or_default(),
            planned_end: c.planned_end.clone().unwrap_or_default(),
            planned_end_auto: None,
            planned_end_dirty: false,
            pricing_idx,
            retention: bp_text(c.retention_rate_bp),
            terms: c.payment_terms.clone(),
            remark: c.remark.clone().unwrap_or_default(),
            bid_method,
            open_bid_date: c.open_bid_date.clone().unwrap_or_default(),
            project_leader: c.project_leader.clone().unwrap_or_default(),
            contact_info: c.contact_info.clone().unwrap_or_default(),
            bid_agent_text,
            reason: String::new(),
            error: None,
        }
    }
}

/// 万分比 → 百分比文本（300 → "3"，350 → "3.5"）。
pub fn bp_text(bp: i32) -> String {
    let v = f64::from(bp) / 100.0;
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() {
        "0".to_string()
    } else {
        s.to_string()
    }
}

impl ContractForm {
    pub fn attachment(&self, kind: AttachmentKind) -> Option<&PendingAttachment> {
        self.attachments.iter().find(|a| a.kind == kind)
    }

    pub fn has_contract_copy(&self) -> bool {
        self.attachment(AttachmentKind::Contract).is_some()
    }
}

/// 拨款登记表单。
pub struct PayForm {
    pub amount: String,
    pub date: String,
    pub reason: String,
    pub method_idx: usize,
}

impl Default for PayForm {
    fn default() -> Self {
        Self {
            amount: String::new(),
            // R-68（C6）：开单日默认值按东八区
            date: today_local_iso(),
            reason: String::new(),
            method_idx: 0,
        }
    }
}

/// 审计价表单。
pub struct AuditForm {
    pub amount: String,
    pub date: String,
    pub org: String,
    pub report_no: String,
    pub reason: String,
}

impl Default for AuditForm {
    fn default() -> Self {
        Self {
            amount: String::new(),
            // R-68（C6）：审定日期默认值按东八区
            date: today_local_iso(),
            org: String::new(),
            report_no: String::new(),
            reason: "结算审定".into(),
        }
    }
}

impl AuditForm {
    /// R-67：按库里的合同档案整表回填。**五个字段一个都不能漏** ——
    /// 之前只回填金额，再次打开时日期退回今天、单位与报告号为空，
    /// 而提交是无条件覆盖写，点一次「确认登记」就把原有的审定单位 / 报告号清空了。
    ///
    /// * 未审定：金额留空，日期取今天（首次登记的正常默认值）；
    /// * 已审定：金额、审定日期、审定单位、审定报告号都取库里现值；
    /// * 变更原因：取该合同上一次登记时填的原因（读不到就退回「结算审定」）。
    pub fn from_contract(c: &Contract, last_reason: Option<String>) -> Self {
        Self {
            amount: c.audit_price().map(|m| m.format_yuan()).unwrap_or_default(),
            date: c.audit_date.clone().unwrap_or_else(today_local_iso),
            org: c.audit_org.clone().unwrap_or_default(),
            report_no: c.audit_report_no.clone().unwrap_or_default(),
            reason: last_reason.unwrap_or_else(|| "结算审定".into()),
        }
    }
}

/// 合同金额编辑表单。
#[derive(Default)]
pub struct AmountForm {
    pub amount: String,
    pub reason: String,
}

pub const PAY_METHODS: [PayMethod; 3] = [PayMethod::Transfer, PayMethod::Cash, PayMethod::Other];

pub const CONTRACT_TYPES: [ContractType; 3] = ContractType::ALL;

/// 招标方式下拉顺序（R-57 起没有「未选」，默认公开招标）。
pub const BID_METHODS: [BidMethod; 3] = [BidMethod::Open, BidMethod::Government, BidMethod::Direct];

/// 下拉索引 → 招标方式；越界一律按公开招标。
pub fn bid_method_of(idx: usize) -> BidMethod {
    BID_METHODS.get(idx).cloned().unwrap_or(BidMethod::Open)
}

pub const PRICING: [&str; 4] = ["未填写", "总价", "单价", "成本加酬金"];
