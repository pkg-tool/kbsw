//! Settings sections stay reachable while scrolling an editor.
use super::*;
use crate::editor::{Destination, Discard};
use egui::{Align2, FontId, Rect, UiBuilder};

const SIDEBAR: f32 = 194.;
const TABS: f32 = 54.;
const BREAKPOINT: f32 = 700.;

impl Page {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Layouts => text::layouts(),
            Self::Rules => text::rules(),
            Self::Apps => text::apps(),
        }
    }
}

impl Destination {
    fn label(self) -> &'static str {
        match self {
            Self::Correction => text::correction(),
            Self::Editor(page) => page.title(),
            Self::System => text::nav_system(),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Correction => Icon::Arrows,
            Self::Editor(Page::Layouts) => Icon::Keyboard,
            Self::Editor(Page::Rules) => Icon::Book,
            Self::Editor(Page::Apps) => Icon::Apps,
            Self::System => Icon::Sliders,
        }
    }
}

impl Settings {
    fn destination(&self) -> Destination {
        if let Some(editor) = &self.editor {
            Destination::Editor(editor.page)
        } else if self.system_page {
            Destination::System
        } else {
            Destination::Correction
        }
    }

    pub(super) fn navigation(&mut self, ui: &mut Ui) -> Ui {
        let area = ui.max_rect();
        let wide = area.width() >= BREAKPOINT;
        let mut content = area;
        let mut nav = area;
        if wide {
            nav.max.x = area.left() + SIDEBAR;
            content.min.x = nav.right();
        } else {
            nav.max.y = area.top() + TABS;
            content.min.y = nav.bottom();
        }
        let bg = themed(ui, 0x12141a, 0xeff2f8);
        let edge = ui.visuals().window_stroke;
        ui.painter().rect_filled(nav, 0, bg);
        let start = if wide {
            nav.right_top()
        } else {
            nav.left_bottom()
        };
        ui.painter().line_segment([start, nav.right_bottom()], edge);
        let mut side = ui.new_child(UiBuilder::new().id_salt("navigation").max_rect(nav));
        if wide {
            let pos = nav.left_top() + vec2(20., 23.);
            let logo = Rect::from_min_size(pos, vec2(39., 39.));
            side.painter().image(
                self.logo.id(),
                logo,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            side.painter().text(
                logo.right_center() + vec2(10., 0.),
                Align2::LEFT_CENTER,
                "kbd53",
                heading_font(22.),
                ui.visuals().text_color(),
            );
        }
        if !self.loaded || self.busy {
            side.disable();
        }
        let current = self.destination();
        let pending = self
            .state
            .status
            .as_ref()
            .is_some_and(|s| s.offer.is_some());
        if let Some(target) = links(&mut side, current, pending, wide) {
            self.navigate(ui.ctx(), target);
        }
        if wide {
            let footer = Rect::from_min_max(
                nav.left_bottom() + vec2(20., -90.),
                nav.right_bottom() - vec2(20., 0.),
            );
            let mut bottom = side.new_child(UiBuilder::new().id_salt("footer").max_rect(footer));
            bottom.separator();
            bottom.add_space(8.);
            if current != Destination::System {
                bottom.horizontal(|ui| {
                    icon(ui, Icon::Globe, 18., secondary(ui));
                    self.select_language(ui, true);
                });
            } else {
                bottom.add_space(35.);
            }
            bottom.add_space(3.);
            bottom.label(
                RichText::new(format!("kbd53  {}", env!("CARGO_PKG_VERSION")))
                    .size(12.)
                    .color(secondary(&bottom)),
            );
        }
        let margin = if wide { 28. } else { 18. };
        content = content.shrink2(vec2(margin, 0.));
        if content.width() > 690. {
            content = Rect::from_center_size(content.center(), vec2(690., content.height()));
        }
        content.min.y += if wide { 22. } else { 14. };
        ui.new_child(UiBuilder::new().id_salt("content").max_rect(content))
    }

    fn navigate(&mut self, ctx: &egui::Context, target: Destination) {
        if self.busy || target == self.destination() {
            return;
        }
        let action = Discard::Navigate(target);
        if self.editor.as_mut().is_none_or(|e| e.confirm_leave(action)) {
            self.leave_editor(ctx, action);
        }
    }

    pub(super) fn cancel_picker(&mut self) {
        if std::mem::take(&mut self.state.picking) {
            self.send(Action::Pick(false));
        }
    }

    pub(crate) fn leave_editor(&mut self, ctx: &egui::Context, next: Discard) {
        sample::reset(ctx, &mut self.sample);
        self.cancel_picker();
        match next {
            Discard::Reload => {
                if let Some(editor) = &self.editor {
                    self.send(Action::Open(editor.page));
                }
            }
            #[cfg(target_os = "macos")]
            Discard::Quit => self.send(Action::Quit),
            Discard::Close => {
                #[cfg(target_os = "macos")]
                self.hide(ctx);
                #[cfg(target_os = "linux")]
                {
                    self.editor = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Discard::Navigate(Destination::Editor(page)) => self.send(Action::Open(page)),
            Discard::Navigate(target) => {
                self.editor = None;
                self.system_page = target == Destination::System;
            }
        }
    }
}

fn links(ui: &mut Ui, current: Destination, pending: bool, wide: bool) -> Option<Destination> {
    use Destination::{Correction, Editor, System};
    let targets = [
        Correction,
        Editor(Page::Layouts),
        Editor(Page::Rules),
        Editor(Page::Apps),
        System,
    ];
    let bounds = ui.max_rect();
    let font = if wide { 14. } else { 12. };
    let labels = targets.map(|target| {
        if target == Editor(Page::Rules) && pending && !wide {
            text::rules_pending()
        } else {
            target.label()
        }
    });
    let widths = ui.fonts(|f| {
        labels.map(|label| {
            f.layout_no_wrap(label.into(), heading_font(font), Color32::WHITE)
                .size()
                .x
                .ceil()
        })
    });
    let gap = 3.;
    let spacing = (bounds.width() - 20. - gap * 4. - widths.iter().sum::<f32>()) / 5.;
    let mut x = bounds.left() + 10.;
    let mut selected = None;
    for (i, &target) in targets.iter().enumerate() {
        let label = labels[i];
        let active = target == current;
        let rect = if wide {
            Rect::from_min_size(
                bounds.left_top() + vec2(12., 86. + 45. * i as f32),
                vec2(SIDEBAR - 24., 41.),
            )
        } else {
            let width = widths[i] + spacing;
            let rect =
                Rect::from_min_size(egui::pos2(x, bounds.top() + 9.), vec2(width, TABS - 18.));
            x += width + gap;
            rect
        };
        let response = ui
            .interact(rect, ui.make_persistent_id(i), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let name = if target == Editor(Page::Rules) && pending {
            text::rules_pending()
        } else {
            label
        };
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, name)
        });
        if active || response.hovered() {
            let fill = if active {
                ui.visuals().selection.bg_fill
            } else {
                themed(ui, 0x22252f, 0xe5eaf2)
            };
            ui.painter().rect_filled(rect, 9, fill);
        }
        focus(ui, &response);
        let fg = if active {
            accent(ui)
        } else {
            themed(ui, 0xc0c6d5, 0x3e4a62)
        };
        let (position, alignment) = if wide {
            target
                .icon()
                .draw(ui.painter(), rect.left_center() + vec2(21., 0.), 19., fg);
            if target == Editor(Page::Rules) && pending {
                let badge = rect.right_center() - vec2(18., 0.);
                ui.painter().circle_filled(badge, 9., BLUE);
                ui.painter().text(
                    badge,
                    Align2::CENTER_CENTER,
                    "1",
                    heading_font(11.),
                    Color32::WHITE,
                );
            }
            (rect.left_center() + vec2(42., 0.), Align2::LEFT_CENTER)
        } else {
            (rect.center(), Align2::CENTER_CENTER)
        };
        let face = if active {
            heading_font(font)
        } else {
            FontId::proportional(font)
        };
        ui.painter().text(position, alignment, label, face, fg);
        if response.clicked() {
            selected = Some(target);
        }
    }
    selected
}
