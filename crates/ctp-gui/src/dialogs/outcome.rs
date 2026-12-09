//! 弹窗结果视图与打印提示的纯状态逻辑。
//!
//! 从 `dialogs` 门面拆出，外部仍以 `crate::dialogs::X` 引用。

use super::*;

/// 导入结果弹窗的数据：只保留统计摘要与失败条目，不逐行列明细（R-33 确认口径）。
///
/// `kind` 决定标题与统计口径（拨款论「笔」、合同论「条」），两条链路的
/// 校验标记、上限、逐行事务与失败行提示完全共用，只有文案不同。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportResultView {
    pub kind: crate::BatchImport,
    pub imported: usize,
    pub skipped: usize,
    /// 因导入幂等键命中而跳过的重复行数
    pub duplicates: usize,
    /// （Excel 可见行号，失败原因）
    pub failures: Vec<(usize, String)>,
    /// 整份拒绝的原因（文件打不开 / 缺校验表 / 标记不符 / 无权限等）
    pub rejected: Option<String>,
    /// 本次导入的批次号；批次日志失败时据此补记
    pub batch_no: String,
    /// 批次审计日志写入失败等可见警告
    pub warning: Option<String>,
}

/// 关闭导入结果弹窗：把弹窗状态与结果数据一起清空。
///
/// 抽成不依赖渲染上下文的纯状态变更，「关闭」按钮与登出两条路径共用，
/// 也便于单测锁定「两处都清空」——避免只把 `dialog` 置回 `None`，
/// 却把上一次的统计摘要留在 `import_result` 里造成下次打开显示脏数据。
pub fn dismiss_import_result(dialog: &mut Dialog, result: &mut Option<ImportResultView>) {
    *dialog = Dialog::None;
    *result = None;
}

// ---------------------------------------------------------------- 导出列选择（R-46）

/// 一个可选字段。`label` 是 Excel 里实际的表头文字（金额列含「（元）」），
/// 让「选择结果」与「生成的列名」逐字一致；`key` 用于投影 `ReportResult`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportColumnChoice {
    pub key: &'static str,
    pub label: String,
    pub selected: bool,
}

/// 合同台账导出列选择弹窗的状态。
///
/// `result` 是点「导出 Excel」那一刻按当前筛选 / 排序构造的完整 9 列结果快照：
/// 弹窗期间用户改不了后台列表，因此导出的数据范围与列表当时所见严格一致。
#[derive(Clone, Debug, PartialEq)]
pub struct ExportColumnsView {
    pub result: ReportResult,
    pub choices: Vec<ExportColumnChoice>,
    pub error: Option<String>,
}

impl ExportColumnsView {
    pub fn new(result: ReportResult) -> Self {
        let choices = result
            .columns
            .iter()
            .map(|c| ExportColumnChoice {
                key: c.key,
                label: c.excel_title(),
                selected: true,
            })
            .collect();
        ExportColumnsView {
            result,
            choices,
            error: None,
        }
    }

    /// 勾选的列 key，按列表当前顺序（即 Excel 列顺序）。
    pub fn selected_keys(&self) -> Vec<&'static str> {
        self.choices
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.key)
            .collect()
    }

    pub fn set_all(&mut self, on: bool) {
        for c in &mut self.choices {
            c.selected = on;
        }
        self.error = None;
    }

    /// 恢复默认：全选 + 原始列序。
    pub fn reset(&mut self) {
        let keys: Vec<&'static str> = self.result.columns.iter().map(|c| c.key).collect();
        self.choices
            .sort_by_key(|c| keys.iter().position(|k| *k == c.key).unwrap_or(usize::MAX));
        self.set_all(true);
    }

    pub fn move_up(&mut self, i: usize) {
        if i > 0 && i < self.choices.len() {
            self.choices.swap(i - 1, i);
        }
    }

    pub fn move_down(&mut self, i: usize) {
        if i + 1 < self.choices.len() {
            self.choices.swap(i, i + 1);
        }
    }

    /// 确认导出：按勾选顺序投影出一份只含所选列的 `ReportResult`。
    pub fn confirm(&self) -> Result<ReportResult, ReportColumnError> {
        self.result.select_columns(&self.selected_keys())
    }
}

/// 关闭导出列选择：与登出共用，避免只清弹窗不清数据导致下次带出旧选择。
pub fn dismiss_export_columns(dialog: &mut Dialog, view: &mut Option<ExportColumnsView>) {
    *dialog = Dialog::None;
    *view = None;
}

// ---------------------------------------------------------------- 打印失败提示（R-42）

/// 打印失败的三个来源：准备打印数据、真正出纸、生成预览画面。
///
/// 底层抛的都是同一个 `PrintError`，但同一个错误在不同来源下给用户的解释与建议
/// 并不相同，所以分类时必须带上来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintStage {
    Prepare,
    Print,
    Preview,
}

/// 打印失败弹窗的全部内容。
///
/// `reason` / `solution` 是给用户看的人话，`technical` 是原始错误串，
/// 只作为底部小字「技术信息」附在弹窗里，便于管理员排查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintFailureView {
    /// 固定标题，所有失败一致。
    pub title: &'static str,
    /// 短标签，显示在标题右侧的徽标里。
    pub kind: &'static str,
    pub reason: String,
    pub solution: String,
    pub technical: String,
}

const PRINT_FAILURE_TITLE: &str = "打印失败";

fn failure_view(
    kind: &'static str,
    reason: impl Into<String>,
    solution: impl Into<String>,
    technical: String,
) -> PrintFailureView {
    PrintFailureView {
        title: PRINT_FAILURE_TITLE,
        kind,
        reason: reason.into(),
        solution: solution.into(),
        technical,
    }
}

/// 未知原因 / 拿不到原因时的统一兜底：所有未归类错误返回完全相同的一份内容，
/// 避免同一个故障在不同入口出现不同说法。
fn unknown_failure(technical: String) -> PrintFailureView {
    failure_view(
        "原因未获取",
        "未获取到本次打印失败的具体原因。",
        "请检查打印机是否就绪以及 Windows 打印队列，然后重试；若持续失败，请联系管理员。",
        technical,
    )
}

/// 把底层 `PrintError` 翻译成用户能看懂、能照做的提示。
///
/// 只在 GUI 层做映射，不改动 `ctp-app` 的公共 API：出纸 / 取数 / 预览三条链路
/// 继续抛原来的错误，其他模块零影响。
pub fn classify_print_failure(
    stage: PrintStage,
    e: &ctp_app::print::PrintError,
) -> PrintFailureView {
    let technical = e.to_string();
    match stage {
        PrintStage::Prepare => prepare_failure(e, technical),
        PrintStage::Preview => failure_view(
            "预览渲染失败",
            "预览画面未能生成；本次打印数据已经准备完成，出纸链路不受影响。",
            "请点击「关闭」返回预览窗后直接点「打印」出纸；若反复出现，请重启程序后再试。",
            technical,
        ),
        PrintStage::Print => print_reason(e, technical),
    }
}

fn prepare_failure(e: &ctp_app::print::PrintError, technical: String) -> PrintFailureView {
    use ctp_app::print::PrintError as E;
    let detail = match e {
        E::Voided(no) => format!("所选拨款单 {no} 已作废，按口径不允许打印。"),
        E::MissingField(f) => format!("打印所需的「{f}」字段缺失，无法生成完整版面。"),
        E::NothingSelected => "没有选中任何拨款单，无法生成打印数据。".into(),
        E::Store(err) => format!("读取打印数据失败：{err}"),
        E::Print(msg) => format!("打印数据准备未完成：{msg}"),
        E::Cancelled => "打印数据准备被取消。".into(),
    };
    failure_view(
        "打印数据准备失败",
        format!("打印数据准备失败，未向打印机发送任何内容。{detail}"),
        "请刷新页面后重新选择拨款单再打印；若仍失败，请联系管理员检查单据数据。",
        technical,
    )
}

/// 出纸阶段的 7 类固定消息 → 用户文案。顺序即优先级：
/// 先判纸张方向 / 对话框 / 作业启动，再判带页码的中途失败，最后判作业结束。
fn print_reason(e: &ctp_app::print::PrintError, technical: String) -> PrintFailureView {
    use ctp_app::print::PrintError as E;
    let E::Print(msg) = e else {
        // 出纸阶段理论上只会拿到 Print(..)；万一拿到别的变体也不能把原因吞掉。
        return failure_view(
            "打印数据准备失败",
            format!("打印未完成，未向打印机发送任何内容：{technical}"),
            "请刷新页面后重新选择单据再打印；若仍失败，请联系管理员。",
            technical,
        );
    };
    if msg.contains("纵向") || msg.contains("纸型") {
        return failure_view(
            "纸张方向不符",
            "打印机当前设置为纵向，A4 横向的单据会被裁掉右半边，程序已拦下本次打印。",
            "在系统打印对话框的「首选项」里把纸张方向改为「横向」（A4），然后重新点击「打印」。",
            technical,
        );
    }
    if msg.contains("打印对话框") || msg.contains("没有返回打印机句柄") {
        return failure_view(
            "打印对话框异常",
            "系统打印对话框未能正常打开，或没有返回可用的打印机句柄。",
            "请确认已安装打印机并设为默认打印机；关闭后重新打开程序再试。",
            technical,
        );
    }
    if msg.contains("无法开始打印作业") {
        return failure_view(
            "打印机未就绪",
            "打印作业没能启动，通常是打印机未开机、断线、缺纸或队列卡住。",
            "请检查打印机开机与连线、补足纸张、清空打印队列后重新打印。",
            technical,
        );
    }
    if msg.starts_with("第 ") && (msg.contains("页开始失败") || msg.contains("页输出失败"))
    {
        let page: String = msg.chars().filter(|c| c.is_ascii_digit()).collect();
        return failure_view(
            "出纸中断",
            format!("第 {page} 页输出中断，多为缺纸或卡纸导致；本次作业已中止。"),
            "请处理卡纸 / 补足纸张后重新打印；已经输出的纸张请勿重复使用，避免重复报销。",
            technical,
        );
    }
    if msg.contains("打印作业结束失败") || msg.contains("释放打印机句柄失败") {
        return failure_view(
            "作业未正常结束",
            "打印作业未能正常提交，纸张可能未完整输出。",
            "请到 Windows 打印队列确认是否有卡住的任务，清理后重试；重打前先确认是否已经出纸，避免重复出纸。",
            technical,
        );
    }
    unknown_failure(technical)
}

/// 只有 `Err` 才生成失败弹窗；`Ok(0)`（用户取消）与 `Ok(n)`（成功）一律返回 None。
///
/// 用泛型接住 `Result<usize, _>`（出纸）与 `Result<Vec<Voucher>, _>`（取数），
/// 让「成功 / 取消不弹窗」这条边界由类型而不是调用方自觉来保证。
pub fn failure_for_outcome<T>(
    stage: PrintStage,
    outcome: &std::result::Result<T, ctp_app::print::PrintError>,
) -> Option<PrintFailureView> {
    outcome
        .as_ref()
        .err()
        .map(|e| classify_print_failure(stage, e))
}

/// 同一时间只允许一个打印失败弹窗：已有未关闭的弹窗时忽略后续失败，
/// 保留首次原因，不重复弹出、不互相覆盖。返回是否真正展示了新弹窗。
pub fn offer_print_failure(slot: &mut Option<PrintFailureView>, v: PrintFailureView) -> bool {
    if slot.is_some() {
        return false;
    }
    *slot = Some(v);
    true
}

/// 关闭打印失败弹窗：只清失败提示，预览单据 / 页码 / 位图一律保留，
/// 让用户关掉提示就能直接再点「打印」。
pub fn dismiss_print_failure(view: &mut Option<PrintFailureView>) {
    *view = None;
}

// ---------------------------------------------------------------- 打印成功提示（R-44）

/// 打印成功提示的自动关闭时长（秒）。
pub const PRINT_SUCCESS_SECS: u64 = 5;
const PRINT_SUCCESS_TITLE: &str = "打印已提交";

/// 打印成功弹窗的全部内容（确认口径 2a）。
///
/// `Ok(pages > 0)` 只代表打印作业已成功提交到 Windows 打印队列（`EndDoc` 成功），
/// 不代表纸张已物理出完；标题与文案因此一律用「已提交 / 已发送」，不写「已完成」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintSuccessView {
    pub title: &'static str,
    /// 打印件名称，来自 `ctp_app::print::doc_name`。
    pub doc_name: String,
    pub sheets: usize,
    pub pages: usize,
    /// 本地时间 `YYYY-MM-DD HH:MM:SS`，仅用于展示。
    pub submitted_at: String,
    /// 弹窗创建时刻，用于 5 秒自动关闭与倒计时。
    pub at: Instant,
}

impl PrintSuccessView {
    pub fn new(doc_name: String, sheets: usize, pages: usize) -> Self {
        Self {
            title: PRINT_SUCCESS_TITLE,
            doc_name,
            sheets,
            pages,
            submitted_at: ctp_core::date::now_local_text(),
            at: Instant::now(),
        }
    }
}

/// 是否已到 5 秒自动关闭时点。
pub fn print_success_expired(v: &PrintSuccessView) -> bool {
    v.at.elapsed() >= Duration::from_secs(PRINT_SUCCESS_SECS)
}

/// 剩余秒数（向上取整、展示时恒 >= 1），用于弹窗里的倒计时文案。
pub fn print_success_remaining_secs(v: &PrintSuccessView) -> u64 {
    let left = Duration::from_secs(PRINT_SUCCESS_SECS).saturating_sub(v.at.elapsed());
    let secs = left.as_millis().div_ceil(1000);
    u64::try_from(secs).unwrap_or(1).max(1)
}

/// 同一时间只允许一个成功提示；已有未关闭的提示时忽略后续成功，避免覆盖 / 重复弹出。
pub fn offer_print_success(slot: &mut Option<PrintSuccessView>, v: PrintSuccessView) -> bool {
    if slot.is_some() {
        return false;
    }
    *slot = Some(v);
    true
}

/// 关闭成功提示：手动「关闭」按钮、5 秒到期、关闭预览窗、登出共用。
pub fn dismiss_print_success(slot: &mut Option<PrintSuccessView>) {
    *slot = None;
}

/// 任一打印提示在场时禁止再次发起打印 / 打开预览（确认口径 4a）。
/// 失败弹窗需手动关闭，成功弹窗 5 秒后自动关闭，两者期间都算「忙」。
pub fn print_busy(failure: &Option<PrintFailureView>, success: &Option<PrintSuccessView>) -> bool {
    failure.is_some() || success.is_some()
}

/// 展示失败提示（确认口径 5a）：先清掉可能还在倒计时的成功提示，
/// 再沿用 R-42 既有的「保留首次原因、不重复弹出」去重逻辑。
pub fn offer_print_failure_exclusive(
    failure: &mut Option<PrintFailureView>,
    success: &mut Option<PrintSuccessView>,
    v: PrintFailureView,
) -> bool {
    dismiss_print_success(success);
    offer_print_failure(failure, v)
}

/// 只有 `Ok(pages > 0)` 才生成成功提示；`Ok(0)`（用户取消）与 `Err` 一律返回 None。
///
/// 与 [`failure_for_outcome`] 对称：打印完成后的三种结果由这两个纯函数分流，
/// 调用方不会漏判，也不必自己记「取消要静默」。
pub fn success_for_outcome(
    outcome: &std::result::Result<usize, ctp_app::print::PrintError>,
    doc_name: String,
    sheets: usize,
) -> Option<PrintSuccessView> {
    match outcome {
        Ok(pages) if *pages > 0 => Some(PrintSuccessView::new(doc_name, sheets, *pages)),
        _ => None,
    }
}
