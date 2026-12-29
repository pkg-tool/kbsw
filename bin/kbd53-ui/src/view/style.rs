//! Shared visual language. All geometry is in logical points.
use eframe::egui::{
    self, vec2, Align, Button, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Layout, Margin, RichText, Sense, Stroke, TextStyle, Ui, WidgetInfo, WidgetType,
};

pub(super) const BLUE: Color32 = Color32::from_rgb(46, 88, 215);
const SEMIBOLD: &str = "Inter SemiBold";

/// Apply the same type metrics and controls to both platform themes.
pub(crate) fn configure(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            "Inter",
            include_bytes!("../../assets/inter/Inter-Regular.ttf").as_slice(),
        ),
        (
            SEMIBOLD,
            include_bytes!("../../assets/inter/Inter-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    let body = fonts.families.get_mut(&FontFamily::Proportional).unwrap();
    body.insert(0, "Inter".into());
    let mut heading = body.clone();
    heading.insert(0, SEMIBOLD.into());
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), heading);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(style);
}

pub(super) fn heading_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub(super) fn strong(label: impl Into<String>, size: f32) -> RichText {
    RichText::new(label.into()).font(heading_font(size))
}

fn style(style: &mut egui::Style) {
    for (kind, font) in [
        (TextStyle::Small, FontId::proportional(12.)),
        (TextStyle::Body, FontId::proportional(14.)),
        (TextStyle::Button, FontId::proportional(14.)),
        (TextStyle::Heading, heading_font(21.)),
    ] {
        style.text_styles.insert(kind, font);
    }
    let s = &mut style.spacing;
    s.item_spacing = vec2(8., 5.);
    s.button_padding = vec2(10., 6.);
    s.interact_size = vec2(36., 30.);
    s.menu_margin = Margin::same(6);
    s.window_margin = Margin::same(18);
    s.icon_width = 16.;
    s.icon_spacing = 6.;
    s.scroll.bar_width = 6.;
    style.animation_time = 0.12;
    let v = &mut style.visuals;
    let dark = v.dark_mode;
    let pair = |dark_color, light_color| if dark { dark_color } else { light_color };
    let ink = pair(rgb(0xf2f4fa), rgb(0x191f31));
    let line = pair(rgb(0x333743), rgb(0xe0e4ee));
    let tint = pair(rgb(0x283a5d), rgb(0xe1eaff));
    let action = pair(rgb(0x9abaff), rgb(0x244fc8));
    let control = pair(rgb(0x303440), rgb(0xf6f8fc));
    let edge = pair(rgb(0x464b59), rgb(0xcfd5e2));
    v.panel_fill = pair(rgb(0x17191f), rgb(0xf8f9fc));
    v.window_fill = pair(rgb(0x21242d), Color32::WHITE);
    v.extreme_bg_color = pair(rgb(0x181b23), Color32::WHITE);
    v.faint_bg_color = control;
    v.code_bg_color = control;
    v.selection.bg_fill = tint;
    v.selection.stroke = Stroke::new(1.5, action);
    v.hyperlink_color = action;
    v.override_text_color = None;
    v.warn_fg_color = pair(rgb(0xffcd86), rgb(0x8c4a0b));
    v.error_fg_color = pair(rgb(0xffa4aa), rgb(0xb72d43));
    v.window_stroke = Stroke::new(1., line);
    v.window_corner_radius = 14.into();
    v.menu_corner_radius = 10.into();
    v.interact_cursor = Some(CursorIcon::PointingHand);
    let w = &mut v.widgets;
    for (widget, bg, border) in [
        (&mut w.noninteractive, control, line),
        (&mut w.inactive, control, edge),
        (&mut w.hovered, pair(rgb(0x383e4e), rgb(0xeaf0ff)), action),
        (&mut w.active, tint, action),
        (&mut w.open, tint, action),
    ] {
        widget.bg_fill = bg;
        widget.weak_bg_fill = bg;
        widget.bg_stroke = Stroke::new(1., border);
        widget.fg_stroke = Stroke::new(1.5, ink);
        widget.corner_radius = 8.into();
        widget.expansion = 0.;
    }
}

pub(super) const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub(super) fn themed(ui: &Ui, dark: u32, light: u32) -> Color32 {
    rgb(if ui.visuals().dark_mode { dark } else { light })
}

pub(super) fn accent(ui: &Ui) -> Color32 {
    ui.visuals().hyperlink_color
}

pub(super) fn secondary(ui: &Ui) -> Color32 {
    themed(ui, 0xabb3c6, 0x55617a)
}

pub(super) fn success(ui: &Ui) -> Color32 {
    themed(ui, 0x62dbb6, 0x087054)
}

pub(super) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(11.);
    ui.label(strong(title, 15.));
    ui.add_space(2.);
}

pub(super) fn panel<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(ui.visuals().window_stroke)
        .inner_margin(Margin::symmetric(16, 11))
        .corner_radius(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

pub(super) fn combo(id: impl std::hash::Hash) -> egui::ComboBox {
    egui::ComboBox::from_id_salt(id).icon(|ui, rect, _, _, _| {
        super::Icon::Down.draw(ui.painter(), rect.center(), 14., secondary(ui));
    })
}

/// Name the existing widget after egui has populated its role and actions.
/// Pickers supply their displayed value. Text edits keep their native contents
/// and selection, while checkboxes keep their native checked state.
pub(super) fn accessible(response: &egui::Response, name: &str, value: Option<&str>) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_label(name);
        if let Some(value) = value {
            node.set_value(value);
            // AT-SPI exposes a combo box's description, but not its text value.
            #[cfg(target_os = "linux")]
            node.set_description(value);
        }
    });
}

pub(super) fn chip(ui: &mut Ui, label: &str, positive: bool) {
    let (fg, bg) = if positive {
        (success(ui), themed(ui, 0x193b36, 0xe2f7ef))
    } else {
        (accent(ui), ui.visuals().selection.bg_fill)
    };
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), heading_font(12.), fg);
    let (rect, _) = ui.allocate_exact_size(text.size() + vec2(16., 8.), Sense::hover());
    ui.painter().rect_filled(rect, 11, bg);
    ui.painter()
        .galley(rect.center() - text.size() / 2., text, fg);
}

/// Give the control its natural width. Descriptions may wrap below the label.
pub(super) fn row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    control: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    row_layout(ui, title, subtitle, control).inner
}

fn row_layout<T>(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    control: impl FnOnce(&mut Ui) -> T,
) -> egui::InnerResponse<T> {
    let height = if subtitle.is_empty() { 36. } else { 46. };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        |ui| {
            let value = control(ui);
            ui.allocate_ui_with_layout(
                vec2(
                    ui.available_width(),
                    if subtitle.is_empty() { 18. } else { 38. },
                ),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.add(egui::Label::new(RichText::new(title).size(14.)).wrap());
                    if !subtitle.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(subtitle).size(13.).color(secondary(ui)),
                            )
                            .wrap(),
                        );
                    }
                },
            );
            value
        },
    )
}

/// egui 0.31 registers the scroll surface and its thumb as two unlabeled
/// Tab stops. Keep them out of keyboard navigation. Restore both pointer
/// targets on movement, wheel, touch or press, including inertial scrolling.
pub(super) fn scroll(ui: &mut Ui, area: egui::ScrollArea, contents: impl FnOnce(&mut Ui)) {
    use egui::{Event, Key, Modifiers};
    let pointer = ui.input(|input| {
        input.events.iter().rev().find_map(|e| match e {
            Event::PointerMoved(_)
            | Event::PointerButton { .. }
            | Event::MouseWheel { .. }
            | Event::Touch { .. } => Some(true),
            Event::Key {
                key: Key::Tab,
                pressed: true,
                ..
            } => Some(false),
            _ => None,
        })
    });
    let enabled = ui.data_mut(|data| {
        let pointer_mode =
            data.get_temp_mut_or_insert_with(egui::Id::new("scroll-pointer"), || true);
        if let Some(value) = pointer {
            *pointer_mode = value;
        }
        *pointer_mode
    });
    // Consecutive Tab presses must reveal the next row from the actual
    // offset, without adding its scroll delta to a pending animation.
    area.animated(enabled)
        .enable_scrolling(enabled)
        .show(ui, |ui| {
            let active = ui.memory(|m| {
                !m.any_popup_open()
                    && m.top_modal_layer()
                        .is_none_or(|layer| layer == ui.layer_id())
            });
            if active {
                let page = ui.clip_rect().height() * 0.85;
                let shift = ui.input_mut(|input| {
                    if input.consume_key(Modifiers::NONE, Key::PageDown) {
                        -page
                    } else if input.consume_key(Modifiers::NONE, Key::PageUp) {
                        page
                    } else {
                        0.
                    }
                });
                if shift != 0. {
                    ui.scroll_with_delta(vec2(0., shift));
                }
            }
            contents(ui);
        });
}

/// Keep a focused control and its focus ring in view without fighting
/// someone who deliberately scrolls the viewport after moving focus.
pub(super) fn reveal(ui: &Ui, response: &egui::Response) {
    if response.gained_focus() {
        let rect = response.rect.expand(4.);
        if !ui.clip_rect().contains_rect(rect) {
            ui.scroll_to_rect(rect, None);
        }
    }
}

pub(super) fn focus(ui: &Ui, response: &egui::Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            10,
            Stroke::new(1.5, accent(ui)),
            egui::StrokeKind::Outside,
        );
    }
    reveal(ui, response);
}

/// The label, hint and switch are one pointer target and one Tab stop.
pub(super) fn toggle_row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    on: bool,
    enabled: bool,
) -> bool {
    ui.scope(|ui| {
        let line = row_layout(ui, title, subtitle, |ui| {
            ui.allocate_exact_size(vec2(42., 30.), Sense::hover()).0
        });
        if !enabled {
            // Only dim the thumb. Keep the explanation for the disabled state readable.
            ui.disable();
        }
        let response = ui.interact(
            line.response.rect,
            line.response.id.with("toggle"),
            Sense::click(),
        );
        response
            .widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, title));
        if !subtitle.is_empty() {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_description(subtitle));
        }
        draw_toggle(ui, line.inner, &response, on);
        response.on_hover_cursor(CursorIcon::PointingHand).clicked()
    })
    .inner
}

fn toggle_color(ui: &Ui, on: bool) -> Color32 {
    if on {
        themed(ui, 0x5076ef, 0x305ee7)
    } else {
        themed(ui, 0x687085, 0x818aa0)
    }
}

fn draw_toggle(ui: &Ui, rect: egui::Rect, response: &egui::Response, on: bool) {
    let t = ui.ctx().animate_bool(response.id, on);
    let bg = toggle_color(ui, on);
    let track = egui::Rect::from_center_size(rect.center(), vec2(40., 23.));
    ui.painter().rect_filled(track, 12, bg);
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            track.expand(2.),
            14,
            Stroke::new(1.5, accent(ui)),
            egui::StrokeKind::Outside,
        );
    }
    let center = track.left_center() + vec2(11.5 + 17. * t, 0.);
    ui.painter()
        .circle_filled(center + vec2(0., 1.), 9.25, Color32::from_black_alpha(42));
    ui.painter().circle_filled(center, 9., Color32::WHITE);
    reveal(ui, response);
}

pub(super) fn button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    button_with_width(ui, label, primary, 86.)
}

pub(super) fn button_with_width(ui: &mut Ui, label: &str, primary: bool, width: f32) -> bool {
    button_response(ui, label, primary, width).clicked()
}

fn button_response(ui: &mut Ui, label: &str, primary: bool, width: f32) -> egui::Response {
    let button = if primary {
        Button::new(strong(label, 13.).color(Color32::WHITE))
            .fill(BLUE)
            .stroke(Stroke::NONE)
    } else {
        Button::new(strong(label, 13.))
    };
    let response = ui.add(button.corner_radius(8).min_size(vec2(width, 34.)));
    focus(ui, &response);
    if primary && response.hovered() {
        ui.painter()
            .rect_filled(response.rect, 8, Color32::from_white_alpha(20));
    }
    response
}

/// Enter on a freshly opened dialog must never discard changes or stop the service.
pub(super) fn dismiss_button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    let response = button_response(ui, label, primary, 86.);
    if ui.memory(|m| m.top_modal_layer()) != Some(ui.layer_id()) {
        response.request_focus();
    }
    response.clicked()
}

// egui keeps the previous frame's modal layer active for input. Returning
// focus before that layer is gone would immediately take it away again.
pub(super) fn restore_focus(ctx: &egui::Context, busy: bool) {
    ctx.memory_mut(|m| {
        if m.top_modal_layer().is_none() {
            // The async worker can briefly disable a focused control. egui
            // clears its focus while disabled. Prefer any new user focus.
            let pending = egui::Id::new("pending-control");
            if busy {
                if let Some(id) = m.focused() {
                    m.data.insert_temp(pending, Some(id));
                }
            } else if let Some(Some(id)) = m.data.remove_temp::<Option<egui::Id>>(pending) {
                if m.focused().is_none() {
                    m.request_focus(id);
                }
            }
            let key = egui::Id::new("dialog-opener");
            if let Some(Some(id)) = m.data.remove_temp::<Option<egui::Id>>(key) {
                m.request_focus(id);
            }
        }
    });
}

pub(super) fn modal(ctx: &egui::Context, name: &'static str) -> egui::Modal {
    ctx.memory_mut(|m| {
        if m.top_modal_layer().is_none() {
            m.data
                .insert_temp(egui::Id::new("dialog-opener"), m.focused());
        }
    });
    let style = ctx.style();
    let frame = Frame::popup(&style)
        .fill(style.visuals.window_fill)
        .stroke(style.visuals.window_stroke)
        .corner_radius(16)
        .inner_margin(Margin::same(21));
    egui::Modal::new(name.into())
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(125))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Contrast for the opaque foreground and background colors in the window.
    fn check(ink: Color32, surface: Color32, minimum: f32) {
        let luminance = |color| {
            let rgba = egui::Rgba::from(color);
            rgba.r() * 0.2126 + rgba.g() * 0.7152 + rgba.b() * 0.0722
        };
        let a = luminance(ink);
        let b = luminance(surface);
        let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
        assert!(
            contrast >= minimum,
            "{ink:?} on {surface:?}: {contrast:.2} < {minimum}"
        );
    }

    #[test]
    fn both_themes_keep_text_and_switches_distinct() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let ctx = egui::Context::default();
            configure(&ctx);
            ctx.set_theme(theme);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let v = ui.visuals();
                    assert_eq!(v.dark_mode, theme == egui::Theme::Dark);
                    let (left, right) = crate::view::sample::keycaps::gradient(ui);
                    for surface in [left, right, v.window_fill, v.panel_fill] {
                        for ink in [v.text_color(), secondary(ui), accent(ui), success(ui)] {
                            check(ink, surface, 4.5);
                        }
                    }
                    check(secondary(ui), v.extreme_bg_color, 4.5);
                    check(accent(ui), v.selection.bg_fill, 4.5);
                    check(v.warn_fg_color, v.window_fill, 4.5);
                    check(v.error_fg_color, v.faint_bg_color, 4.5);
                    check(Color32::WHITE, BLUE, 4.5);
                    for on in [true, false] {
                        let track = toggle_color(ui, on);
                        check(track, v.window_fill, 3.);
                        check(Color32::WHITE, track, 3.);
                    }
                });
            });
        }
    }
}
