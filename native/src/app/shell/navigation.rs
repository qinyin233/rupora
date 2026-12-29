//! Keep the full width available for editing and find at high app zoom.
//! Floating panels own neither the pinned visibility settings nor their widths.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Navigation {
    Shelf,
    Outline,
}

impl Navigation {
    fn id(self) -> egui::Id {
        egui::Id::new(("floating-navigation", self))
    }

    fn open(self, ctx: &Context) -> bool {
        egui::Popup::is_id_open(ctx, self.id())
    }

    pub(super) fn active(ctx: &Context) -> Option<Self> {
        [Self::Shelf, Self::Outline]
            .into_iter()
            .find(|panel| panel.open(ctx))
    }

    pub(super) fn visible(self, app: &RuporaApp, ctx: &Context) -> bool {
        if app.compact_navigation {
            self.open(ctx)
        } else {
            match self {
                Self::Shelf => app.state.show_sidebar,
                Self::Outline => app.state.show_outline,
            }
        }
    }

    pub(super) fn toggle(self, app: &mut RuporaApp, ctx: &Context) {
        if app.compact_navigation {
            let closing = self.open(ctx);
            egui::Popup::toggle_id(ctx, self.id());
            if !closing {
                return;
            }
        } else {
            let visible = match self {
                Self::Shelf => &mut app.state.show_sidebar,
                Self::Outline => &mut app.state.show_outline,
            };
            *visible = !*visible;
        }
        app.restore_text_focus();
    }
}

impl RuporaApp {
    pub(in crate::app) fn navigation_and_toolbar(&mut self, ui: &mut Ui) {
        let compact = ui.available_width() < SHELF_MIN + find::BAR_MIN;
        if self.compact_navigation && !compact && Navigation::active(ui.ctx()).is_some() {
            egui::Popup::close_all(ui.ctx());
            self.restore_text_focus();
        }
        self.compact_navigation = compact;
        if !compact {
            self.sidebar(ui);
        }
        self.top_bar(ui);
        if compact && let Some(panel) = Navigation::active(ui.ctx()) {
            self.floating_navigation(ui, panel);
        }
    }

    fn floating_navigation(&mut self, root: &mut Ui, panel: Navigation) {
        let rect = root.available_rect_before_wrap().shrink(5.0);
        let width = rect.width().min(280.0);
        let x = match panel {
            Navigation::Shelf => rect.left(),
            Navigation::Outline => rect.right() - width,
        };
        let frame = egui::Frame::popup(root.style()).inner_margin(0.0);
        let before = self.session.active_id();
        egui::Popup::new(
            panel.id(),
            root.ctx().clone(),
            egui::pos2(x, rect.top()),
            root.layer_id(),
        )
        .open_memory(None)
        .frame(frame)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width);
            ui.set_height(rect.height());
            match panel {
                Navigation::Shelf => self.sidebar(ui),
                Navigation::Outline => self.outline(ui),
            }
            if before != self.session.active_id() || self.dialog_open() || self.opening.busy() {
                ui.close();
            }
        });
    }
}
