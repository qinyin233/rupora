//! Shared visual language for the application chrome and document rendering.
//!
//! Colors, typography, icon geometry and font installation live together so a
//! rendering or application caller does not need to duplicate style decisions.

use std::{fs, path::PathBuf, sync::Arc};

use eframe::egui::{
    self, Align, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin,
    RichText, Stroke, TextStyle, Ui, Vec2, text::TextFormat,
};

use crate::{export, markdown::Heading, wysiwyg::VisualStyle};

pub(crate) const WYSIWYG_STRONG_FAMILY: &str = "rupora-wysiwyg-strong";
const DISPLAY_FAMILY: &str = "rupora-display";
pub(crate) const WYSIWYG_BODY_LINE_HEIGHT: f32 = 27.0;
pub(crate) const WYSIWYG_INLINE_CODE_LINE_HEIGHT: f32 = 20.0;
pub(crate) const WYSIWYG_INLINE_CODE_VERTICAL_PADDING: f32 = 2.0;

#[derive(Clone, Copy)]
pub(crate) struct AppPalette {
    pub(crate) canvas: Color32,
    pub(crate) surface: Color32,
    pub(crate) sidebar: Color32,
    pub(crate) text: Color32,
    pub(crate) secondary: Color32,
    pub(crate) border: Color32,
    pub(crate) accent: Color32,
    pub(crate) accent_soft: Color32,
    pub(crate) match_fill: Color32,
    pub(crate) code_bg: Color32,
    pub(crate) code_keyword: Color32,
    pub(crate) code_string: Color32,
    pub(crate) code_comment: Color32,
    pub(crate) code_number: Color32,
    pub(crate) hover: Color32,
}

pub(crate) fn app_palette(dark: bool) -> AppPalette {
    let rgb = Color32::from_rgb;
    if dark {
        AppPalette {
            canvas: rgb(29, 35, 33),
            surface: rgb(35, 42, 39),
            sidebar: rgb(19, 31, 29),
            text: rgb(244, 239, 223),
            secondary: rgb(186, 195, 181),
            border: rgb(64, 76, 70),
            accent: rgb(255, 171, 134),
            accent_soft: rgb(81, 57, 46),
            match_fill: rgb(78, 62, 18),
            code_bg: rgb(26, 32, 30),
            code_keyword: rgb(235, 173, 133),
            code_string: rgb(160, 205, 173),
            code_comment: rgb(168, 178, 169),
            code_number: rgb(228, 196, 141),
            hover: rgb(50, 62, 56),
        }
    } else {
        AppPalette {
            canvas: rgb(247, 245, 237),
            surface: rgb(255, 254, 248),
            sidebar: rgb(30, 55, 50),
            text: rgb(32, 47, 42),
            secondary: rgb(89, 97, 87),
            border: rgb(223, 220, 205),
            accent: rgb(158, 62, 34),
            accent_soft: rgb(248, 229, 212),
            match_fill: rgb(255, 235, 165),
            code_bg: rgb(241, 241, 231),
            code_keyword: rgb(144, 59, 45),
            code_string: rgb(33, 101, 76),
            code_comment: rgb(91, 104, 91),
            code_number: rgb(121, 76, 16),
            hover: rgb(236, 237, 227),
        }
    }
}

/// The library has a dark ink background in both themes.
pub(crate) fn library_palette(dark: bool) -> AppPalette {
    let ink = app_palette(dark).sidebar;
    AppPalette {
        surface: ink,
        canvas: ink,
        sidebar: ink,
        border: Color32::from_rgb(63, 86, 78),
        accent: Color32::from_rgb(255, 178, 137),
        accent_soft: Color32::from_rgb(57, 84, 74),
        secondary: Color32::from_rgb(190, 204, 190),
        hover: Color32::from_rgb(46, 72, 64),
        ..app_palette(true)
    }
}

/// Shared by all document views, including narrow split panes.
pub(crate) struct DocumentPageLayout {
    pub(crate) side_margin: f32,
    pub(crate) top_margin: f32,
    pub(crate) content_width: f32,
    pub(crate) min_content_height: f32,
    horizontal_padding: i8,
    vertical_padding: i8,
}

pub(crate) fn document_page_layout(width: f32, height: f32) -> DocumentPageLayout {
    let gutter = if width < 280.0 {
        0.0
    } else if width < 640.0 {
        12.0
    } else {
        24.0
    };
    let page_width = (width - 2.0 * gutter).clamp(1.0, 826.0);
    let horizontal_padding = if page_width < 280.0 {
        12
    } else if page_width < 440.0 {
        20
    } else if page_width < 680.0 {
        32
    } else {
        56
    };
    let vertical_padding = if width < 640.0 { 18 } else { 32 };
    let top_margin = if width < 640.0 { 8.0 } else { 20.0 };
    DocumentPageLayout {
        side_margin: ((width - page_width) * 0.5).max(0.0),
        top_margin,
        content_width: (page_width - 2.0 * horizontal_padding as f32).max(1.0),
        min_content_height: (height - 2.0 * top_margin - 2.0 * vertical_padding as f32).max(80.0),
        horizontal_padding,
        vertical_padding,
    }
}

pub(crate) fn document_page_frame(palette: AppPalette, layout: &DocumentPageLayout) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.surface)
        .inner_margin(Margin::symmetric(
            layout.horizontal_padding,
            layout.vertical_padding,
        ))
}

pub(crate) fn code_block_frame(palette: AppPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.code_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(16, 12))
}

pub(crate) fn show_code_header(ui: &mut Ui, language: Option<&str>, palette: AppPalette) {
    // Reserve a dedicated toolbar row even for an unlabelled block. The copy
    // control is overlaid here and must never cover editable code glyphs.
    ui.set_min_width(ui.available_width());
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 24.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_height(24.0);
            ui.label(
                RichText::new(language.unwrap_or("纯文本"))
                    .size(13.0)
                    .color(palette.secondary),
            );
        },
    );
    ui.add_space(8.0);
    // Keep short and empty blocks spacious in both reading and editing states.
    let body_offset = ui.next_widget_position().y - ui.min_rect().top();
    ui.set_min_height(body_offset + 54.0);
}

#[derive(Clone, Copy)]
pub(crate) enum AppIcon {
    New,
    Folder,
    Save,
    Sidebar,
    Outline,
    Source,
    File,
    Close,
    Search,
    WorkspaceSearch,
    Write,
    Read,
    Split,
    More,
    Refresh,
    ArrowUp,
    ArrowDown,
    Back,
    Forward,
    Copy,
    Check,
    ChevronRight,
    ChevronDown,
    Undo,
    Redo,
    Bold,
    Italic,
    Strike,
    Link,
    Quote,
    Code,
    Heading,
    Sun,
    Moon,
    Brand,
}

impl AppIcon {
    const fn accessible_label(self) -> &'static str {
        match self {
            Self::New => "新建",
            Self::Folder => "打开",
            Self::Save => "保存",
            Self::Sidebar => "文稿架",
            Self::Outline => "文档大纲",
            Self::Source => "源码",
            Self::File => "Markdown 文档",
            Self::Close => "关闭",
            Self::Search => "查找",
            Self::WorkspaceSearch => "在工作区搜索",
            Self::Write => "写作",
            Self::Read => "阅读",
            Self::Split => "分栏",
            Self::More => "更多操作",
            Self::Refresh => "刷新",
            Self::ArrowUp => "上一个匹配项",
            Self::ArrowDown => "下一个匹配项",
            Self::Back => "返回上一位置",
            Self::Forward => "前进到下一位置",
            Self::Copy => "复制",
            Self::Check => "已完成",
            Self::ChevronRight => "展开",
            Self::ChevronDown => "折叠",
            Self::Undo => "撤销",
            Self::Redo => "重做",
            Self::Bold => "粗体",
            Self::Italic => "斜体",
            Self::Strike => "删除线",
            Self::Link => "链接",
            Self::Quote => "引用",
            Self::Code => "行内代码",
            Self::Heading => "标题级别",
            Self::Sun => "切换浅色主题",
            Self::Moon => "切换深色主题",
            Self::Brand => "Rupora",
        }
    }
}

pub(crate) struct AppIconButton {
    pub(crate) icon: AppIcon,
    pub(crate) selected: bool,
    pub(crate) palette: AppPalette,
    pub(crate) size: f32,
}

pub(crate) trait CommandResponse {
    fn clip_accessible_bounds(self) -> Self;
    fn reveal_on_focus(self) -> Self;
    fn command_clicked(&self) -> bool;
}

impl CommandResponse for egui::Response {
    fn clip_accessible_bounds(self) -> Self {
        // egui reports the full row to AccessKit, even outside a scroll
        // viewport. Keep keyboard targets, but expose only clickable pixels.
        let hit = self.interact_rect;
        if hit != self.rect {
            self.ctx.accesskit_node_builder(self.id, |node| {
                if !hit.is_positive() {
                    node.set_hidden();
                    node.clear_bounds();
                } else if let Some(bounds) = node.bounds() {
                    node.set_bounds(bounds.intersect(egui::accesskit::Rect::new(
                        hit.left().into(),
                        hit.top().into(),
                        hit.right().into(),
                        hit.bottom().into(),
                    )));
                }
            });
        }
        self
    }

    fn reveal_on_focus(self) -> Self {
        if self.gained_focus() {
            self.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
        }
        self
    }

    /// egui reports keyboard activation as a click but leaves the keystroke
    /// for widgets drawn later. A command may focus a TextEdit in this frame.
    fn command_clicked(&self) -> bool {
        if !self.clicked() {
            return false;
        }
        // A queued accessibility click can outlive its visible target.
        if self.layer_id.order == egui::Order::Foreground
            && !self.interact_rect.is_positive()
            && self.ctx.input(|input| {
                input.has_accesskit_action_request(self.id, egui::accesskit::Action::Click)
            })
        {
            return false;
        }
        if self.has_focus() && !self.clicked_by(egui::PointerButton::Primary) {
            self.ctx.input_mut(|input| {
                use egui::{Event, Key};
                let events = &mut input.events;
                let Some(index) = events.iter().position(|event| {
                    matches!(
                        event,
                        Event::Key {
                            key: Key::Enter | Key::Space,
                            pressed: true,
                            ..
                        }
                    )
                }) else {
                    return;
                };
                if matches!(
                    events.remove(index),
                    Event::Key {
                        key: Key::Space,
                        ..
                    }
                ) && matches!(events.get(index), Some(Event::Text(text)) if text == " ")
                {
                    events.remove(index);
                }
            });
        }
        true
    }
}

impl egui::Widget for AppIconButton {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(self.size), egui::Sense::click());
        let enabled = ui.is_enabled();
        let fill = if enabled && (self.selected || response.is_pointer_button_down_on()) {
            self.palette.accent_soft
        } else if response.hovered() && enabled {
            self.palette.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 6.0, fill);
        if response.has_focus() && enabled {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                6.0,
                Stroke::new(2.0, self.palette.accent),
                egui::StrokeKind::Inside,
            );
        }
        let color = if !enabled {
            self.palette.secondary.gamma_multiply(0.45)
        } else if self.selected {
            self.palette.accent
        } else {
            self.palette.secondary
        };
        paint_app_icon(
            ui.painter(),
            egui::Rect::from_center_size(
                rect.center(),
                Vec2::splat((self.size - 10.0).clamp(14.0, 20.0)),
            ),
            self.icon,
            color,
        );
        response.widget_info(|| {
            if matches!(
                self.icon,
                AppIcon::Sidebar
                    | AppIcon::Outline
                    | AppIcon::Source
                    | AppIcon::Write
                    | AppIcon::Read
                    | AppIcon::Split
                    | AppIcon::Search
            ) {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    enabled,
                    self.selected,
                    self.icon.accessible_label(),
                )
            } else {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    enabled,
                    self.icon.accessible_label(),
                )
            }
        });
        response
    }
}

pub(crate) fn icon_button_widget(
    icon: AppIcon,
    selected: bool,
    palette: AppPalette,
) -> AppIconButton {
    AppIconButton {
        icon,
        selected,
        palette,
        size: 32.0,
    }
}

pub(crate) fn app_icon_button(
    ui: &mut Ui,
    icon: AppIcon,
    selected: bool,
    tooltip: &str,
    palette: AppPalette,
) -> egui::Response {
    ui.add(icon_button_widget(icon, selected, palette))
        .on_hover_text(tooltip)
}

/// A single focusable target for an icon and its visible label. The icon is
/// decorative here; assistive technology receives the action once, as text.
pub(crate) fn app_action_button(
    ui: &mut Ui,
    icon: AppIcon,
    label: &str,
    selected: bool,
    palette: AppPalette,
    width: f32,
) -> egui::Response {
    let (_, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), egui::Sense::click());
    paint_action_button(ui, response, icon, label, 0, selected, palette)
}

fn paint_action_surface(
    ui: &Ui,
    response: &egui::Response,
    icon: AppIcon,
    selected: bool,
    palette: AppPalette,
) -> Color32 {
    let rect = response.rect;
    let enabled = ui.is_enabled();
    let fill = if enabled && (selected || response.is_pointer_button_down_on()) {
        palette.accent_soft
    } else if enabled && response.hovered() {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    if response.has_focus() && enabled {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            6.0,
            Stroke::new(2.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let color = if !enabled {
        palette.secondary.gamma_multiply(0.45)
    } else if selected {
        palette.accent
    } else {
        palette.text
    };
    paint_app_icon(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 19.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        icon,
        color,
    );
    color
}

pub(crate) fn recent_file_button(
    ui: &mut Ui,
    name: &DocumentTabLabel,
    palette: AppPalette,
) -> egui::Response {
    let width = ui.available_width();
    let height = if name.folder.is_some() { 38. } else { 34. };
    let (mut rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
    paint_action_surface(ui, &response, AppIcon::File, false, palette);
    rect.min.x += 32.;
    rect.max.x -= 4.;
    paint_document_label(ui, rect, &name.title, name, false, palette);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name.full_name())
    });
    response
}

pub(crate) fn paint_action_button(
    ui: &Ui,
    response: egui::Response,
    icon: AppIcon,
    label: &str,
    prefix: usize,
    selected: bool,
    palette: AppPalette,
) -> egui::Response {
    let rect = response.rect;
    let width = rect.width();
    let enabled = ui.is_enabled();
    let color = paint_action_surface(ui, &response, icon, selected, palette);
    let galley = document_line(ui, label, prefix, width - 42.0, 13.0, color);
    ui.painter().galley(
        egui::pos2(rect.left() + 35.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response.widget_info(|| {
        if matches!(
            icon,
            AppIcon::Write | AppIcon::Read | AppIcon::Split | AppIcon::Source
        ) && label == icon.accessible_label()
        {
            egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, label)
        } else {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label)
        }
    });
    response
}

// egui can clamp a long tooltip back over its own button when neither
// horizontal alignment fits. Pick the roomier vertical side first and
// limit wrapping to that space. Keep full accessible descriptions.
pub(crate) fn path_tooltip(response: &egui::Response, text: impl FnOnce() -> String) {
    let mut tip = egui::Tooltip::for_enabled(response);
    if !tip.popup.is_open() {
        return;
    }
    let screen = response.ctx.content_rect();
    let above = response.rect.top() - screen.top();
    let below = screen.bottom() - response.rect.bottom();
    let align = if above > below {
        egui::RectAlign::TOP_START
    } else {
        egui::RectAlign::BOTTOM_START
    };
    tip.popup = tip.popup.align(align).align_alternatives(&[]);
    tip.show(|ui| {
        // Leave room for the popup frame and the gap next to the row.
        let height = above.max(below) - 24.;
        let width = ui
            .spacing()
            .tooltip_width
            .min((screen.width() - 32.).max(1.));
        ui.set_max_width(width);
        let mut job = egui::text::LayoutJob::simple(
            text(),
            TextStyle::Body.resolve(ui.style()),
            ui.visuals().text_color(),
            width,
        );
        job.wrap.max_rows = (height / ui.text_style_height(&TextStyle::Body)).max(1.) as usize;
        ui.add(egui::Label::new(job).wrap().show_tooltip_when_elided(false));
    });
}

pub(crate) struct DocumentTabResponse {
    pub(crate) response: egui::Response,
    pub(crate) activate: bool,
    pub(crate) close: bool,
}

pub(crate) fn document_tab(
    ui: &mut Ui,
    label: &DocumentTabLabel,
    path: Option<&std::path::Path>,
    dirty: bool,
    selected: bool,
    palette: AppPalette,
    width: f32,
) -> DocumentTabResponse {
    let title = label.title.as_str();
    let mut activate = false;
    let mut close = false;
    let mut reveal = false;
    let tab = egui::Frame::new()
        .fill(if selected {
            palette.accent_soft
        } else {
            Color32::TRANSPARENT
        })
        .corner_radius(5)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_height(30.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let (marker, _) =
                    ui.allocate_exact_size(Vec2::new(14.0, 28.0), egui::Sense::hover());
                if dirty {
                    ui.painter()
                        .circle_filled(marker.center(), 3.5, palette.accent);
                } else {
                    paint_app_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(marker.center(), Vec2::splat(16.0)),
                        AppIcon::File,
                        if selected {
                            palette.accent
                        } else {
                            palette.secondary
                        },
                    );
                }
                let text_width = (width - 66.0).max(40.0);
                let response = ui.add_sized([text_width, 30.0], egui::Button::new("").frame(false));
                let mut colors = palette;
                if !selected && label.folder.is_none() {
                    colors.text = palette.secondary;
                }
                paint_document_label(ui, response.rect, title, label, selected, colors);
                path_tooltip(&response, || {
                    let name =
                        path.map_or_else(|| title.to_owned(), |path| path.display().to_string());
                    if dirty {
                        format!("有未保存的修改\n{name}")
                    } else {
                        name
                    }
                });
                activate = response.command_clicked();
                reveal = response.gained_focus();
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        selected,
                        if dirty {
                            format!("{}，未保存", label.full_name())
                        } else {
                            label.full_name()
                        },
                    )
                });
                if let Some(path) = path {
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_description(path.display().to_string());
                    });
                }
                let close_button = ui.add(AppIconButton {
                    icon: AppIcon::Close,
                    selected: false,
                    palette,
                    size: 24.0,
                });
                reveal |= close_button.gained_focus();
                close = close_button.command_clicked()
                    && ui.clip_rect().contains_rect(close_button.rect);
                if close {
                    // A held Enter must not close the next tab at this position.
                    close_button.surrender_focus();
                }
                let name = || match path {
                    Some(path) => format!("关闭 {}", path.display()),
                    None => format!("关闭 {title}"),
                };
                ui.ctx()
                    .accesskit_node_builder(close_button.id, |node| node.set_label(name()));
                path_tooltip(&close_button, name);
            });
        });
    if reveal {
        tab.response
            .scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
    }
    DocumentTabResponse {
        response: tab.response,
        activate,
        close,
    }
}

mod icons;
mod labels;
pub(crate) use icons::paint_app_icon;
pub(crate) use labels::{
    DocumentTabLabel, break_before_difference, common_prefix, document_line, mark_label_prefixes,
    paint_document_label,
};

pub(crate) fn library_section(ui: &mut Ui, label: &str, palette: AppPalette) {
    ui.horizontal(|ui| {
        ui.add_space(3.0);
        ui.label(RichText::new(label).size(12.0).color(palette.secondary));
        let rect = ui.available_rect_before_wrap();
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(1.0, palette.border),
        );
    });
    ui.add_space(6.0);
}

pub(crate) fn library_section_action(
    ui: &mut Ui,
    heading: &str,
    action: &str,
    tooltip: &str,
    palette: AppPalette,
) -> bool {
    let clicked = ui
        .horizontal(|ui| {
            ui.add_space(3.0);
            ui.label(RichText::new(heading).size(12.0).color(palette.secondary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = RichText::new(action).size(12.0).color(palette.accent);
                ui.add(egui::Button::new(label).frame(false).truncate())
                    .on_hover_text(tooltip)
                    .reveal_on_focus()
                    .command_clicked()
            })
            .inner
        })
        .inner;
    ui.add_space(6.0);
    clicked
}

pub(crate) fn outline_row(
    ui: &Ui,
    response: egui::Response,
    heading: &Heading,
    current: bool,
    palette: AppPalette,
) -> egui::Response {
    let rect = response.rect;
    // A single long line can be an entire document. Bound the text laid out
    // for a sidebar row and tooltip without changing the underlying heading.
    let prefix = &heading.text[..heading.text.floor_char_boundary(1024)];
    let truncated;
    let title = if prefix.len() < heading.text.len() {
        truncated = format!("{prefix}…");
        &truncated
    } else if prefix.trim().is_empty() {
        "未命名标题"
    } else {
        prefix
    };
    let painter = ui.painter();
    if current || response.hovered() || response.is_pointer_button_down_on() {
        painter.rect_filled(
            rect,
            5.0,
            if current {
                palette.accent_soft
            } else {
                palette.hover
            },
        );
    }
    if current {
        painter.vline(
            rect.left() + 4.,
            rect.shrink(7.).y_range(),
            Stroke::new(2.5, palette.accent),
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(1.0),
            5.,
            Stroke::new(1.5, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let color = if current {
        palette.accent
    } else if heading.level <= 2 {
        palette.text
    } else {
        palette.secondary
    };
    let indent = 11.0 + f32::from(heading.level.saturating_sub(1)) * 9.;
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        FontId::proportional(if heading.level == 1 { 14.0 } else { 13.0 }),
        color,
    );
    job.wrap.max_width = (rect.width() - indent - 6.).max(1.);
    job.wrap.max_rows = 1;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    painter.galley(
        egui::pos2(
            rect.left() + indent,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, response.enabled(), current, title)
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(current);
        node.set_level(usize::from(heading.level));
        node.set_description(format!("第 {} 行 · H{}", heading.line, heading.level));
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui_at_pointer(|ui| {
            ui.label(title);
            ui.label(
                RichText::new(format!("第 {} 行 · H{}", heading.line, heading.level))
                    .small()
                    .weak(),
            );
        })
        .reveal_on_focus()
}

pub(crate) fn display_family(ui: &Ui) -> FontFamily {
    let face = FontFamily::Name(DISPLAY_FAMILY.into());
    if ui.fonts(|fonts| fonts.definitions().families.contains_key(&face)) {
        face
    } else {
        FontFamily::Proportional
    }
}

pub(crate) fn visual_text_format(
    style: VisualStyle,
    palette: AppPalette,
    display: Option<&FontFamily>,
    compact: bool,
) -> TextFormat {
    let size = if style.code && style.marker {
        17.0
    } else if style.footnote {
        11.0
    } else {
        match (style.code, style.heading) {
            (_, 1) if compact => 30.0,
            (_, 2) if compact => 23.0,
            (_, 3) if compact => 20.0,
            (_, 1) => 39.0,
            (_, 2) => 26.0,
            (_, 3) => 21.0,
            (_, 4) => 18.0,
            (true, _) => 15.0,
            _ => 17.0,
        }
    };
    let family = if style.code {
        FontFamily::Monospace
    } else if style.heading == 1
        && let Some(face) = display
    {
        face.clone()
    } else if style.strong || style.heading > 0 || style.table_header {
        FontFamily::Name(WYSIWYG_STRONG_FAMILY.into())
    } else {
        FontFamily::Proportional
    };
    let mut format = TextFormat::simple(
        FontId::new(size, family),
        if style.marker && (style.code || style.quote) {
            palette.accent
        } else if style.marker || style.quote {
            palette.secondary
        } else if style.link {
            palette.accent
        } else {
            palette.text
        },
    );
    format.line_height = Some(match (style.code, style.heading) {
        (_, 1) if compact => 40.0,
        (_, 2) if compact => 33.0,
        (_, 3) if compact => 29.0,
        (_, 1) => 53.0,
        (_, 2) => 36.0,
        (_, 3) => 31.0,
        (_, 4) => WYSIWYG_BODY_LINE_HEIGHT,
        (true, _) => WYSIWYG_INLINE_CODE_LINE_HEIGHT,
        _ => WYSIWYG_BODY_LINE_HEIGHT,
    });
    if style.code {
        format.valign = Align::Center;
    } else if style.footnote {
        format.valign = Align::Min;
    }
    if style.strong || style.heading > 0 || style.table_header {
        format.extra_letter_spacing = 0.2;
    }
    if style.heading == 1 {
        format.extra_letter_spacing = 0.8;
    }
    if style.table_header {
        format.background = palette.code_bg.gamma_multiply(0.7);
    } else if style.table {
        format.background = palette.surface.gamma_multiply(0.98);
    }
    format.italics = style.emphasis;
    if style.strikethrough {
        format.strikethrough = Stroke::new(1.0, format.color);
    }
    if style.link {
        format.underline = Stroke::new(1.0, palette.accent);
    }
    if style.code {
        format.extra_letter_spacing = 0.1;
    }
    format
}

/// Clipped dialogs need a visible scroll affordance even without a mouse.
pub(crate) fn dialog_scroll(ui: &mut Ui, max_height: f32) -> egui::ScrollArea {
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.foreground_color = true;
    scroll.floating_width = 3.0;
    scroll.floating_allocated_width = 9.0;
    scroll.dormant_handle_opacity = 0.36;
    scroll.active_handle_opacity = 0.52;
    egui::ScrollArea::vertical().max_height(max_height)
}

pub(crate) fn apply_theme(ctx: &Context, dark: bool) {
    let palette = app_palette(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.secondary);
    visuals.panel_fill = palette.canvas;
    visuals.window_fill = palette.surface;
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.window_corner_radius = egui::CornerRadius::same(10);
    visuals.menu_corner_radius = egui::CornerRadius::same(8);
    visuals.faint_bg_color = palette.hover;
    visuals.extreme_bg_color = palette.surface;
    visuals.text_edit_bg_color = Some(palette.surface);
    visuals.code_bg_color = palette.code_bg;
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.accent;
    visuals.selection.bg_fill = palette.accent_soft;
    visuals.selection.stroke = Stroke::new(1.5, palette.accent);
    visuals.button_frame = true;
    visuals.collapsing_header_frame = false;
    visuals.indent_has_left_vline = false;

    visuals.widgets.noninteractive.bg_fill = palette.surface;
    visuals.widgets.noninteractive.weak_bg_fill = palette.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = palette.hover;
    visuals.widgets.hovered.weak_bg_fill = palette.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(6);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = palette.accent_soft;
    visuals.widgets.active.weak_bg_fill = palette.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(6);
    visuals.widgets.active.expansion = 0.0;
    visuals.widgets.open = visuals.widgets.active;

    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.global_style_mut(|style| {
        style.visuals = visuals;
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.interact_size = Vec2::new(32.0, 30.0);
        style.spacing.window_margin = Margin::same(14);
        style.spacing.scroll.bar_width = 7.0;
        style.spacing.scroll.floating_width = 2.0;
        style.spacing.scroll.foreground_color = false;
        style.spacing.scroll.active_handle_opacity = 0.35;
        style.spacing.scroll.active_background_opacity = 0.0;
        style.spacing.scroll.interact_background_opacity = 0.0;
        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(18.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(15.0, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(15.0, FontFamily::Monospace),
        );
    });
}

pub(crate) fn install_fonts(ctx: &Context) {
    let regular_font = export::cjk_font_candidates()
        .into_iter()
        .find_map(|path| fs::read(&path).ok().map(|bytes| (path, bytes)));
    let mut fonts = FontDefinitions::default();
    if let Some((path, bytes)) = regular_font {
        let font_name = format!("rupora-cjk-{}", path.display());
        fonts
            .font_data
            .insert(font_name.clone(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, font_name.clone());
        let monospace = fonts.families.entry(FontFamily::Monospace).or_default();
        monospace.insert(monospace.len().min(1), font_name);
    }
    #[cfg(target_os = "windows")]
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\seguiemj.ttf") {
        let name = "rupora-emoji".to_owned();
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
    }
    let mut strong_fonts = Vec::new();
    if let Some((bold_path, bold_bytes)) = cjk_bold_font_candidates()
        .into_iter()
        .find_map(|path| fs::read(&path).ok().map(|bytes| (path, bytes)))
    {
        let bold_name = format!("rupora-cjk-bold-{}", bold_path.display());
        fonts.font_data.insert(
            bold_name.clone(),
            Arc::new(FontData::from_owned(bold_bytes)),
        );
        strong_fonts.push(bold_name);
    }
    strong_fonts.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    let candidates = if cfg!(windows) {
        [
            "C:/Windows/Fonts/georgiab.ttf",
            "C:/Windows/Fonts/STZHONGS.TTF",
            "C:/Windows/Fonts/simsun.ttc",
        ]
    } else if cfg!(target_os = "macos") {
        [
            "/System/Library/Fonts/Supplemental/Georgia Bold.ttf",
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
        ]
    } else {
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
        ]
    };
    let mut display_fonts = Vec::new();
    for (index, path) in candidates.iter().enumerate() {
        if let Ok(data) = fs::read(path) {
            let name = format!("display-{index}");
            fonts
                .font_data
                .insert(name.clone(), Arc::new(FontData::from_owned(data)));
            display_fonts.push(name);
            if index > 0 {
                break;
            }
        }
    }
    display_fonts.extend(strong_fonts.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name(DISPLAY_FAMILY.into()), display_fonts);
    fonts
        .families
        .insert(FontFamily::Name(WYSIWYG_STRONG_FAMILY.into()), strong_fonts);
    ctx.set_fonts(fonts);
}

fn cjk_bold_font_candidates() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        vec![
            PathBuf::from(r"C:\Windows\Fonts\msyhbd.ttc"),
            PathBuf::from(r"C:\Windows\Fonts\msyhbd.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/System/Library/Fonts/PingFang.ttc"),
            PathBuf::from("/System/Library/Fonts/STHeiti Medium.ttc"),
        ]
    } else {
        vec![
            PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"),
            PathBuf::from("/usr/share/fonts/truetype/noto/NotoSansCJK-Bold.ttc"),
            PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "windows")]
    use std::path::Path;

    #[test]
    fn normal_text_and_syntax_colors_remain_readable_in_both_themes() {
        fn luminance(color: Color32) -> f32 {
            let linear = |channel: u8| {
                let value = channel as f32 / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
        }
        let check = |foreground, background| {
            let a = luminance(foreground);
            let b = luminance(background);
            let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(
                contrast >= 4.5,
                "{foreground:?} on {background:?}: {contrast:.2}:1"
            );
        };
        for palette in [
            app_palette(false),
            app_palette(true),
            library_palette(false),
            library_palette(true),
        ] {
            for background in [
                palette.surface,
                palette.canvas,
                palette.hover,
                palette.accent_soft,
            ] {
                for foreground in [palette.text, palette.secondary, palette.accent] {
                    check(foreground, background);
                }
            }
            for foreground in [
                palette.text,
                palette.code_comment,
                palette.code_keyword,
                palette.code_string,
                palette.code_number,
            ] {
                check(foreground, palette.code_bg);
            }
        }
        for palette in [app_palette(false), app_palette(true)] {
            for foreground in [
                palette.text,
                palette.secondary,
                palette.accent,
                palette.code_comment,
                palette.code_keyword,
                palette.code_string,
                palette.code_number,
            ] {
                check(foreground, palette.match_fill);
            }
        }
    }

    #[test]
    fn rendered_document_page_fits_narrow_split_panes() {
        for width in [120.0, 180.0, 240.0, 340.0, 600.0, 1000.0] {
            let context = Context::default();
            let _ = context.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 560.0))),
                ..Default::default()
            }, |ui| {
                let available = ui.available_rect_before_wrap();
                let layout = document_page_layout(available.width(), available.height());
                ui.add_space(layout.top_margin);
                let frame = ui.horizontal(|ui| {
                    ui.add_space(layout.side_margin);
                    document_page_frame(app_palette(false), &layout).show(ui, |ui| {
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.set_width(layout.content_width);
                            ui.set_min_height(layout.min_content_height);
                            ui.label("A narrow paragraph with enough words to wrap across multiple lines.");
                        });
                    }).response.rect
                }).inner;
                assert!(available.expand(1.0).contains_rect(frame), "width={width}: {frame:?} outside {available:?}");
            });
        }
    }

    #[test]
    fn partially_visible_commands_only_expose_their_clickable_bounds() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let area = egui::Rect::from_min_size(egui::pos2(20., 20.), Vec2::new(96., 32.));
            ui.set_clip_rect(egui::Rect::from_min_size(
                egui::pos2(30., 44.),
                Vec2::new(96., 12.),
            ));
            ui.put(area, egui::Button::new("Next"))
                .clip_accessible_bounds();
        });
        let tree = out.platform_output.accesskit_update.unwrap();
        let (_, button) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Next"))
            .unwrap();
        assert!(!button.is_hidden());
        let rect = button.bounds().unwrap();
        assert!(
            rect.area() > 0. && rect.x0 >= 30. && rect.y0 >= 44. && rect.y1 <= 52.,
            "{rect:?}"
        );
    }

    #[test]
    fn oversized_paths_leave_the_hovered_row_uncovered_at_each_screen_edge() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(410., 280.));
        for (x, y) in [(10., 8.), (300., 125.), (10., 235.)] {
            let ctx = Context::default();
            install_fonts(&ctx);
            ctx.memory_mut(|m| m.set_everything_is_visible(true));
            let row = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(84., 30.));
            let id = egui::Id::new("path");
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |ui| {
                    let response = ui.interact(row, id, egui::Sense::click());
                    path_tooltip(&response, || "候鸟观察记录/".repeat(120));
                });
            }
            let tip = egui::AreaState::load(&ctx, egui::Tooltip::tooltip_id(id, 0))
                .unwrap()
                .rect();
            assert!(screen.expand(0.5).contains_rect(tip), "{tip:?}");
            assert!(!row.intersects(tip), "tooltip {tip:?} hides {row:?}");
        }
    }

    #[test]
    fn long_document_tab_keeps_its_close_control_visible_and_clickable() {
        for selected in [false, true] {
            for dirty in [false, true] {
                let context = Context::default();
                let mut tab_rect = egui::Rect::NOTHING;
                for phase in 0..3 {
                    let position = egui::pos2(tab_rect.right() - 22.5, tab_rect.center().y);
                    let events = if phase == 0 {
                        vec![]
                    } else {
                        vec![
                            egui::Event::PointerMoved(position),
                            egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Primary,
                                pressed: phase == 1,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    };
                    let _ = context.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                        ui.horizontal(|ui| {
                            let tab = document_tab(ui, &DocumentTabLabel {title: "An extremely long document title that must never hide the close control.md".to_owned(), folder: None, title_prefix:0, folder_prefix:0 }, None, dirty, selected, app_palette(false), 160.0);
                            tab_rect = tab.response.rect;
                            assert!(tab_rect.width() <= 161.0, "tab grew to {}", tab_rect.width());
                            assert_eq!(tab.close, phase == 2);
                            assert!(!tab.activate);
                        });
                    });
                }
            }
        }
    }

    #[test]
    fn icon_keyboard_focus_is_visible_without_moving_the_control() {
        let context = Context::default();
        let palette = app_palette(false);
        let mut initial = egui::Rect::NOTHING;
        for phase in 0..3 {
            let events = if phase == 2 {
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]
            } else {
                vec![]
            };
            let output = context.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.add(icon_button_widget(AppIcon::Sidebar, false, palette));
                    if phase == 0 {
                        initial = response.rect;
                        response.request_focus();
                    } else {
                        assert!(response.has_focus());
                        assert_eq!(response.rect, initial);
                        assert_eq!(response.clicked(), phase == 2);
                    }
                },
            );
            if phase > 0 {
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.stroke.color == palette.accent && rect.stroke.width >= 2.0)), "keyboard focus must be painted");
            }
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn human_entered_emoji_has_a_real_glyph_in_body_and_code_fonts() {
        if !Path::new(r"C:\Windows\Fonts\seguiemj.ttf").is_file() {
            return;
        }
        let context = Context::default();
        install_fonts(&context);
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                assert!(
                    ui.fonts_mut(|fonts| fonts.has_glyph(&FontId::new(17.0, family.clone()), '🙂')),
                    "the emoji must not be rendered as a missing-glyph box: {family:?}"
                );
            }
        });
    }
}
