//! 导航侧栏与状态栏的纯绘制/格式化工具。
//!
//! 从 `main.rs` 拆出，通过 glob 引入，调用点无需改路径。

use super::*;

/// 版本标识文本：软件版本恒有，结构版本可能尚未就绪（库未打开时为空）。
pub fn format_version(schema: &str) -> String {
    if schema.is_empty() {
        format!("版本 {APP_VERSION}")
    } else {
        format!("版本 {} · 结构 {}", APP_VERSION, schema)
    }
}

/// 状态栏右侧块内元素间距（版本号与身份之间隔一条竖线）。
pub(crate) const STATUS_GAP: f32 = 10.0;
/// 竖线「│」的渲染宽度，作为固定值参与宽度预算。
pub(crate) const STATUS_SEP_W: f32 = 5.0;
/// 左侧提示文字必须保住的最小宽度：低于它就把责任推到身份标签上。
pub(crate) const STATUS_MIN_LEFT: f32 = 160.0;

/// 量一段文字在指定字号下的自然宽度（不换行）。
///
/// 用于状态栏分栏前做像素级预算 —— 先量后画，宽度分配与绘制结果必然一致。
pub(crate) fn text_width(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.fonts(|f| {
        f.layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(size),
            Color32::WHITE,
        )
        .size()
        .x
    })
}

/// 状态栏右侧块的宽度预算：返回 `(是否显示身份标签, 右栏总宽)`。
///
/// 规则是「版本号常显，其余先收缩」：
/// 1. 总宽足够（右栏 + 左侧最小宽度）→ 身份与版本号都显示；
/// 2. 不够 → 身份标签退出，只留版本号。
///
/// 版本号自身宽度不受窗口影响，所以右栏最窄也是 `ver_w`，
/// 左侧提示文字则按剩余宽度截断，两者不会重叠。
pub(crate) fn status_right_plan(avail: f32, ver_w: f32, role_w: f32, min_left: f32) -> (bool, f32) {
    let with_role = ver_w + STATUS_GAP * 2.0 + STATUS_SEP_W + role_w + 1.0;
    if avail >= with_role + min_left {
        (true, with_role)
    } else {
        // +1.0 吸收字体度量与布局取整的浮点误差，避免差一像素就换行
        (false, ver_w + 1.0)
    }
}

/// 导航项：选中态为主色浅底 + 主色文字 + 左侧色条。
pub(crate) fn nav_item(
    ui: &mut egui::Ui,
    p: &Palette,
    text: &str,
    selected: bool,
    narrow: bool,
) -> egui::Response {
    let width = ui.available_width();
    let height = 38.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let hovered = resp.hovered();
    let bg = if selected {
        p.primary_soft
    } else if hovered {
        p.surface_alt
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, Rounding::same(9.0), bg);
    if selected {
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 1.0, rect.center().y - 8.0),
            egui::vec2(3.0, 16.0),
        );
        ui.painter()
            .rect_filled(bar, Rounding::same(2.0), p.primary);
    }
    let color = if selected { p.primary } else { p.text };
    let font = egui::FontId::proportional(if narrow { 12.5 } else { 13.5 });
    ui.painter().text(
        egui::pos2(
            rect.left() + if narrow { rect.width() / 2.0 } else { 16.0 },
            rect.center().y,
        ),
        if narrow {
            egui::Align2::CENTER_CENTER
        } else {
            egui::Align2::LEFT_CENTER
        },
        text,
        font,
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 把渲染器截图写成 PPM（P6），避免为一个调试用途引入图片编码依赖。
pub(crate) fn write_ppm(path: &str, image: &egui::ColorImage) {
    let (w, h) = (image.size[0], image.size[1]);
    let mut buf = Vec::with_capacity(w * h * 3 + 32);
    buf.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
    for px in &image.pixels {
        buf.push(px.r());
        buf.push(px.g());
        buf.push(px.b());
    }
    let _ = std::fs::write(path, buf);
}

pub(crate) fn shorten_path(path: &str) -> String {
    let s = path.replace('\\', "/");
    if s.chars().count() <= 46 {
        return s;
    }
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() >= 3 {
        format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        s
    }
}
