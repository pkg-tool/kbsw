mod options;
mod sample;

use eframe::egui::{
    self, vec2, Align, Button, Color32, CursorIcon, Frame, Layout, Margin, RichText, Sense, Stroke,
    Ui, WidgetInfo, WidgetType,
};
use kbd53_config::Hotkey;
use kbd53_i18n::{tr, tr_format, Language};

use super::{Action, Duration, Instant, Settings};
use crate::control::{case_keys, case_shortcut_hint, Status, WORD_KEYS};
use crate::editor::Page;

const BLUE: Color32 = Color32::from_rgb(39, 93, 214);

fn accent(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(135, 178, 255)
    } else {
        BLUE
    }
}

fn secondary(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(180, 191, 208)
    } else {
        Color32::from_rgb(83, 99, 123)
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(15.0).strong());
    ui.add_space(3.0);
}

fn panel(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(ui.visuals().window_fill)
        .inner_margin(Margin::symmetric(16, 8))
        .corner_radius(13)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
}

fn caption(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(title).size(15.0));
        ui.label(RichText::new(subtitle).size(13.0).color(secondary(ui)));
    });
}

fn row(ui: &mut Ui, title: &str, subtitle: &str, control: impl FnOnce(&mut Ui) -> bool) -> bool {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 46.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            let clicked = control(ui);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 38.0),
                Layout::top_down(Align::Min),
                |ui| caption(ui, title, subtitle),
            );
            clicked
        },
    )
    .inner
}

fn toggle(ui: &mut Ui, title: &str, on: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(42.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, title));
    let t = ui.ctx().animate_bool(response.id, on);
    let visual = ui.style().interact(&response);
    let bg = if on {
        BLUE
    } else if ui.visuals().dark_mode {
        Color32::from_gray(95)
    } else {
        Color32::from_rgb(172, 181, 195)
    };
    ui.painter().rect_filled(rect, 12, bg);
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            14,
            Stroke::new(1.0, accent(ui)),
            egui::StrokeKind::Outside,
        );
    }
    let center = rect.left_center() + vec2(12.0 + 18.0 * t, 0.0);
    ui.painter()
        .circle_filled(center, 9.0 + visual.expansion, Color32::WHITE);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    button_with_width(ui, label, primary, 102.0)
}

fn button_with_width(ui: &mut Ui, label: &str, primary: bool, width: f32) -> bool {
    let text = RichText::new(label).size(14.0);
    let button = if primary {
        Button::new(text.color(Color32::WHITE))
            .fill(BLUE)
            .stroke(Stroke::NONE)
    } else {
        Button::new(text)
    };
    ui.add(button.corner_radius(8).min_size(vec2(width, 34.0)))
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

pub(super) fn key_name(key: Hotkey) -> &'static str {
    match key {
        Hotkey::Pause if cfg!(target_os = "macos") => "F15",
        Hotkey::Pause => "Pause",
        Hotkey::DoubleShift => tr("Двойной Shift", "Double Shift"),
        Hotkey::DoubleRightOption => tr("2× правый Option", "2× Right Option"),
        Hotkey::F12 => "F12",
        Hotkey::Off => tr("Выкл.", "Off"),
    }
}

fn undo_key(word: Hotkey) -> Option<String> {
    match word {
        Hotkey::Off | Hotkey::DoubleRightOption => None,
        Hotkey::DoubleShift => Some(tr("2× правый Shift", "2× Right Shift").to_owned()),
        Hotkey::Pause | Hotkey::F12 => Some(format!("Shift+{}", key_name(word))),
    }
}

fn case_note(status: &Status, macos: bool) -> String {
    if !status.case_available {
        let next = case_shortcut_hint(macos);
        return tr_format!("Эта клавиша занята. {next}.", "This key is in use. {next}.");
    }
    if let Some(undo) = undo_key(status.hotkey).filter(|_| status.word_available) {
        return tr_format!(
            "Отменить смену регистра — {undo}",
            "Undo the case change with {undo}"
        );
    }
    tr(
        "Для отмены выберите доступную клавишу исправления слова.",
        "Choose an available word shortcut to enable undo.",
    )
    .into()
}

fn case_buttons(
    ui: &mut Ui,
    current: Option<Hotkey>,
    word: Hotkey,
    available: bool,
    macos: bool,
) -> Option<Hotkey> {
    let mut selected = None;
    ui.horizontal(|ui| {
        let width = if macos { 60.0 } else { 102.0 };
        for &key in case_keys(macos) {
            let enabled = key == Hotkey::Off || (available && key != word);
            if ui
                .add_enabled_ui(enabled, |ui| {
                    button_with_width(ui, key_name(key), current == Some(key), width)
                })
                .inner
                && current != Some(key)
            {
                selected = Some(key);
            }
        }
    });
    selected
}

impl Settings {
    pub fn page(&mut self, ctx: &egui::Context) {
        let dark = ctx.style().visuals.dark_mode;
        let background = if dark {
            Color32::from_rgb(25, 28, 35)
        } else {
            Color32::from_rgb(240, 243, 249)
        };
        let frame = Frame::new()
            .fill(background)
            .inner_margin(Margin::symmetric(20, 15));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let visuals = ui.visuals_mut();
            visuals.window_fill = if dark {
                Color32::from_rgb(39, 43, 53)
            } else {
                Color32::WHITE
            };
            visuals.faint_bg_color = if dark {
                Color32::from_gray(62)
            } else {
                Color32::from_rgb(234, 239, 247)
            };
            visuals.widgets.inactive.weak_bg_fill = visuals.faint_bg_color;
            visuals.widgets.inactive.bg_stroke = Stroke::NONE;
            visuals.override_text_color = Some(if dark {
                Color32::from_gray(235)
            } else {
                Color32::from_rgb(25, 39, 65)
            });
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            ui.spacing_mut().button_padding = vec2(12.0, 5.0);
            if self.editor.is_some() {
                self.options(ui);
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_max_width(ui.available_width().min(620.0));
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            self.header(ui);
                            #[cfg(target_os = "macos")]
                            let needs_access = !self.state.desktop.ready();
                            #[cfg(target_os = "linux")]
                            let needs_access = false;
                            if needs_access {
                                self.system_heading(
                                    ui,
                                    tr("Разрешения и запуск", "Permissions & startup"),
                                );
                                panel(ui, |ui| self.integration(ui));
                            }
                            self.navigation(ui);
                            panel(ui, |ui| self.preferences(ui));
                            if !needs_access {
                                self.system_heading(ui, tr("Система", "Integration"));
                                panel(ui, |ui| self.integration(ui));
                            }
                            self.footer(ui);
                        });
                    });
                });
        });
        if self.case_dialog {
            self.show_case_keys(ctx);
        }
        #[cfg(target_os = "linux")]
        if self.extension_dialog {
            self.show_extension(ctx);
        }
        if let Some(message) = &self.message {
            let modal = egui::Modal::new("notice".into()).show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 88.0).min(454.0));
                ui.heading("kbd53");
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(ctx.screen_rect().height() * 0.6)
                    .show(ui, |ui| {
                        ui.label(message);
                    });
                ui.add_space(12.0);
                button(ui, tr("Закрыть", "Close"), true)
            });
            if modal.inner || modal.should_close() {
                self.message = None;
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let waiting = !self.loaded || self.state.starting;
        #[cfg(target_os = "linux")]
        let enable_extension = status.is_none() && self.state.desktop.extension_reason.is_some();
        let (title, action) = match status {
            _ if !self.loaded => (tr("Подключение…", "Connecting…"), tr("Запустить", "Start")),
            _ if self.state.starting => (tr("Запуск…", "Starting…"), tr("Запустить", "Start")),
            #[cfg(target_os = "linux")]
            None if enable_extension => (
                tr("Расширение GNOME", "GNOME extension"),
                tr("Включить…", "Enable…"),
            ),
            None => (
                tr("Свитчер остановлен", "Stopped"),
                tr("Запустить", "Start"),
            ),
            Some(s) if s.paused => (s.mode_title(), tr("Продолжить", "Resume")),
            Some(s) => (s.mode_title(), tr("Пауза", "Pause")),
        };
        let detail = status
            .map(|s| {
                if let Some(hint) = s.hint {
                    return hint.to_owned();
                }
                let layout = s.layout();
                let count = s.corrections;
                tr_format!(
                    "{layout}   ·   Исправлений за сеанс — {count}",
                    "{layout}   ·   Corrections this session — {count}"
                )
            })
            .unwrap_or_else(|| {
                #[cfg(target_os = "linux")]
                if enable_extension {
                    return tr("Нужно для запуска kbd53", "Required to start kbd53").into();
                }
                tr(
                    "Исправление слов во всех приложениях",
                    "Fix words across apps",
                )
                .into()
            });
        ui.horizontal(|ui| {
            ui.image((self.logo.id(), vec2(48.0, 48.0)));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).strong().size(21.0));
                ui.label(RichText::new(detail).color(secondary(ui)).size(13.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                #[cfg(target_os = "macos")]
                let waiting =
                    waiting || (self.state.status.is_none() && !self.state.desktop.ready());
                #[cfg(target_os = "linux")]
                let waiting =
                    waiting || (self.state.status.is_none() && self.state.desktop.missing_layouts);
                if ui
                    .add_enabled_ui(!self.busy && !waiting, |ui| button(ui, action, true))
                    .inner
                {
                    #[cfg(target_os = "linux")]
                    if enable_extension {
                        self.extension_dialog = true;
                        return;
                    }
                    self.send(Action::Power);
                }
            });
        });
        if self.loaded {
            if self
                .state
                .status
                .as_ref()
                .is_some_and(|s| s.layouts_changed)
            {
                ui.add_space(6.0);
                panel(ui, |ui| {
                    #[cfg(target_os = "linux")]
                    if self.state.desktop.extension_reason.is_some() {
                        self.extension_row(ui);
                        return;
                    }
                    if row(
                        ui,
                        tr("Раскладки изменились", "Keyboard layouts changed"),
                        tr(
                            "Перезапустите службу, чтобы обновить список.",
                            "Restart the service to refresh the list.",
                        ),
                        |ui| self.restart_button(ui),
                    ) {
                        self.send(Action::Restart);
                    }
                });
            }
            if let Some(text) = self.state.desktop.warning(&self.state) {
                ui.add_space(6.0);
                let dark = ui.visuals().dark_mode;
                let bg = if dark {
                    Color32::from_rgb(67, 51, 30)
                } else {
                    Color32::from_rgb(255, 242, 211)
                };
                let fg = if dark {
                    Color32::from_rgb(255, 221, 160)
                } else {
                    Color32::from_rgb(115, 69, 4)
                };
                Frame::new()
                    .inner_margin(Margin::symmetric(12, 8))
                    .fill(bg)
                    .corner_radius(9)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(text).size(13.0).color(fg));
                    });
            }
        }
    }

    fn restart_button(&self, ui: &mut Ui) -> bool {
        let running = self.state.status.as_ref().is_some_and(|s| !s.paused);
        let response = ui.add_enabled_ui(running && !self.busy, |ui| {
            button(ui, tr("Перезапустить", "Restart"), true)
        });
        if !running {
            response
                .response
                .on_disabled_hover_text(tr("Сначала снимите паузу.", "Resume before restarting."));
        }
        response.inner
    }

    #[cfg(target_os = "linux")]
    fn extension_row(&mut self, ui: &mut Ui) {
        let detail = if self.state.desktop.extension_reason.is_some() {
            tr(
                "Включите перед перезапуском службы",
                "Enable before restarting the service",
            )
        } else {
            tr(
                "Меню, проверка полей и три раскладки или больше",
                "Panel menu, private fields and 3+ layouts",
            )
        };
        if row(
            ui,
            tr("Расширение GNOME", "GNOME extension"),
            detail,
            |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    button(ui, tr("Включить…", "Enable…"), false)
                })
                .inner
            },
        ) {
            self.extension_dialog = true;
        }
    }

    #[cfg(target_os = "linux")]
    fn show_extension(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new("gnome-extension".into()).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 88.0).min(454.0));
            ui.heading(tr("Расширение GNOME", "GNOME extension"));
            ui.add_space(8.0);
            if let Some(reason) = self.state.desktop.extension_reason {
                ui.label(reason.instructions(self.state.status.is_some()));
                ui.add_space(6.0);
            }
            ui.label(tr(
                "В верхней панели появится меню kbd53. Расширение позволяет выбрать любую раскладку напрямую и отличить одно приложение от другого.",
                "Adds a kbd53 menu to the top bar. The extension lets kbd53 switch directly to any layout and identify the active app.",
            ));
            ui.add_space(6.0);
            ui.label(tr(
                "Исправления пропускаются в полях, которые приложение отмечает как защищённые. Текст выделения запрашивается только для ручного исправления.",
                "Corrections stop in fields the app marks as private. Selected text is requested only for a manual correction.",
            ));
            ui.add_space(6.0);
            ui.label(tr(
                "Расширение включится для вашего пользователя. Возможно, потребуется выйти из сеанса и войти снова. Отключить его можно в приложении «Расширения».",
                "Enables the extension for your account. You may need to sign out and back in. You can turn it off in the Extensions app.",
            ));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if button(ui, tr("Включить", "Enable"), true) {
                    self.extension_dialog = false;
                    self.send(Action::Extension);
                }
                if button(ui, tr("Отмена", "Cancel"), false) {
                    self.extension_dialog = false;
                }
            });
        });
        if modal.should_close() {
            self.extension_dialog = false;
        }
    }

    fn navigation(&mut self, ui: &mut Ui) {
        let offer = self
            .state
            .status
            .as_ref()
            .is_some_and(|s| s.offer.is_some());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr("Исправление", "Correction"))
                    .size(15.0)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy && self.loaded, |ui| {
                    let rules = if offer {
                        tr("Правила (1)", "Rules (1)")
                    } else {
                        tr("Правила", "Rules")
                    };
                    for (label, page) in [
                        (rules, Page::Rules),
                        (tr("Раскладки", "Layouts"), Page::Layouts),
                        (tr("Приложения", "Apps"), Page::Apps),
                    ] {
                        if ui
                            .link(RichText::new(label).size(14.0).color(accent(ui)))
                            .clicked()
                        {
                            self.sample.clear();
                            self.send(Action::Open(page));
                        }
                        ui.add_space(5.0);
                    }
                });
            });
        });
        ui.add_space(3.0);
    }

    fn show_case_keys(&mut self, ctx: &egui::Context) {
        let current = self.state.status.as_ref().and_then(|s| s.case_key);
        let word = self.key();
        let modal = egui::Modal::new("case-keys".into()).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 88.0).min(410.0));
            ui.heading(tr("Регистр выделения", "Selection case"));
            ui.add_space(8.0);
            ui.label(tr(
                "Выделите текст на одной строке и нажмите клавишу. ПРОПИСНЫЕ станут строчными, остальной текст — ПРОПИСНЫМ. Раскладка не меняется.",
                "Select text on one line and press the key. UPPERCASE becomes lowercase. Other text becomes UPPERCASE. The layout stays the same.",
            ));
            ui.add_space(6.0);
            #[cfg(target_os = "linux")]
            let available = self.state.desktop.x11 || self.state.status.as_ref().is_some_and(|s| s.panel);
            #[cfg(target_os = "macos")]
            let available = true;
            if !available {
                ui.label(tr(
                    "В Wayland для отдельной клавиши нужно расширение GNOME. Команда kbd53 case доступна без него.",
                    "On Wayland, a dedicated key needs the GNOME extension. The kbd53 case command works without it.",
                ));
            }
            if current.is_none() {
                ui.label(tr(
                    "Запустите новую версию службы, чтобы выбрать клавишу.",
                    "Start the new service version to choose a key.",
                ));
            }
            let choice = ui.add_enabled_ui(!self.busy && current.is_some(), |ui| {
                case_buttons(ui, current, word, available, cfg!(target_os = "macos"))
            }).inner;
            if let Some(key) = choice {
                self.send(Action::CaseKey(key));
            }
            ui.add_space(6.0);
            if let Some(status) = self.state.status.as_ref() {
                ui.label(case_note(status, cfg!(target_os = "macos")));
            }
            #[cfg(target_os = "macos")]
            if current.is_some() {
                ui.label(tr(
                    "Если двойной Option запускает Диктовку, смените её сочетание или выберите другую клавишу.",
                    "If pressing Option twice starts Dictation, change its shortcut or choose another key.",
                ));
            }
            ui.add_space(8.0);
            button(ui, tr("Закрыть", "Close"), false)
        });
        if modal.inner || modal.should_close() {
            self.case_dialog = false;
        }
    }

    fn preferences(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let running = status.is_some();
        let auto = status.map_or(self.state.saved.auto, |s| s.auto);
        let cycle = status.map_or(Some(self.state.saved.cycle_word), |s| s.cycle);
        let selected = self.key();
        let case_key = status.and_then(|s| s.case_key);
        let word_conflict = status.is_some_and(|s| !s.word_available);
        let case_conflict = status.is_some_and(|s| !s.case_available);
        ui.add_enabled_ui(running && !self.busy, |ui| {
            let title = tr("Автоисправление", "Auto-correct");
            if row(
                ui,
                title,
                tr(
                    "После пробела или знака препинания",
                    "After a space or punctuation",
                ),
                |ui| toggle(ui, title, auto),
            ) {
                self.send(Action::Auto);
            }
            ui.separator();
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let label = if case_key == Some(Hotkey::DoubleRightOption) {
                    tr("Слово или выделение", "Word or selection")
                } else {
                    tr("Исправить слово или выделение", "Fix word or selection")
                };
                ui.label(RichText::new(label).size(15.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let title = match case_key {
                        None | Some(Hotkey::Off) => tr("Регистр…", "Case…").to_owned(),
                        Some(key) => {
                            let name = key_name(key);
                            if case_conflict && key != Hotkey::DoubleRightOption {
                                tr_format!("Регистр · {name} занят", "Case · {name} unavailable")
                            } else {
                                tr_format!("Регистр · {name}", "Case · {name}")
                            }
                        }
                    };
                    if ui
                        .link(RichText::new(title).color(accent(ui)).size(14.0))
                        .clicked()
                    {
                        self.case_dialog = true;
                    }
                });
            });
            ui.add_space(1.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let unit = (ui.available_width() - 15.0) / 4.7;
                for key in WORD_KEYS {
                    let chosen = selected == key;
                    let width = if key == Hotkey::DoubleShift {
                        unit * 1.7
                    } else {
                        unit
                    };
                    let fg = if chosen {
                        Color32::WHITE
                    } else {
                        ui.visuals().text_color()
                    };
                    let mut option = Button::new(RichText::new(key_name(key)).size(14.0).color(fg))
                        .corner_radius(7)
                        .min_size(vec2(width, 31.0));
                    if chosen {
                        option = option.fill(BLUE).stroke(Stroke::NONE);
                    }
                    let free = key == Hotkey::Off || case_key != Some(key);
                    if ui
                        .add_enabled(free, option)
                        .on_disabled_hover_text(tr(
                            "Клавиша занята сменой регистра",
                            "Key is used for case toggle",
                        ))
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                        && !chosen
                    {
                        self.send(Action::Hotkey(key));
                    }
                }
            });
            let hint = match selected {
                _ if word_conflict => tr(
                    "Клавиша недоступна. Выберите другую.",
                    "Shortcut unavailable. Choose another key.",
                )
                .into(),
                Hotkey::DoubleShift => tr(
                    "2× левый Shift — исправить, 2× правый — отменить",
                    "2× Left Shift to fix, 2× Right Shift to undo",
                )
                .into(),
                Hotkey::Off | Hotkey::DoubleRightOption => {
                    tr("Клавиша исправления отключена", "Word shortcut disabled").into()
                }
                key => {
                    let name = key_name(key);
                    tr_format!(
                        "Отменить последнее исправление — Shift+{name}",
                        "Undo last fix — Shift+{name}"
                    )
                }
            };
            ui.label(RichText::new(hint).color(secondary(ui)).size(13.0));
            ui.add_space(2.0);
            ui.separator();
            let title = tr("Раскладки по кругу", "Cycle layouts");
            let hint = if word_conflict {
                tr(
                    "Для повтора смените клавишу исправления",
                    "Change the word shortcut to cycle layouts",
                )
            } else if running && cycle.is_none() {
                tr(
                    "Обновите и перезапустите службу kbd53",
                    "Update and restart kbd53 service",
                )
            } else {
                tr(
                    "Повторное нажатие меняет раскладку того же слова",
                    "Press again to use the next layout for the same word",
                )
            };
            if row(ui, title, hint, |ui| {
                ui.add_enabled_ui(cycle.is_some(), |ui| toggle(ui, title, cycle == Some(true)))
                    .inner
            }) {
                self.send(Action::Cycle);
            }
        });
        ui.separator();
        ui.add_space(2.0);
        let field = sample::show(
            ui,
            &mut self.sample,
            self.state.status.as_ref(),
            self.focused,
        );
        if field.changed() || field.gained_focus() {
            self.deadline = Some(Instant::now() + Duration::from_millis(250));
            ui.ctx().request_repaint_after(Duration::from_millis(260));
        }
        ui.add_space(4.0);
    }

    fn integration(&mut self, ui: &mut Ui) {
        let title = tr("Запускать при входе", "Launch at login");
        let startup = self.state.startup;
        let detail = if self.loaded && startup.is_none() {
            tr(
                "Проверьте доступ к файлу автозапуска",
                "Check access to the autostart file",
            )
        } else {
            tr(
                "Запускать свитчер в фоновом режиме",
                "Start switcher in the background",
            )
        };
        if row(ui, title, detail, |ui| {
            ui.add_enabled_ui(!self.busy && startup.is_some(), |ui| {
                toggle(ui, title, startup == Some(true))
            })
            .inner
        }) {
            self.send(Action::Startup);
        }
        #[cfg(target_os = "linux")]
        {
            let extension_in_header = self.state.desktop.extension_reason.is_some()
                && self.state.status.as_ref().is_none_or(|s| s.layouts_changed);
            if self.state.desktop.gnome && !self.state.desktop.extension && !extension_in_header {
                ui.separator();
                self.extension_row(ui);
            }
            if self.state.desktop.gnome && self.state.desktop.extension {
                ui.separator();
                let connected = self.state.status.as_ref().is_some_and(|s| s.panel);
                let caption = if connected {
                    tr(
                        "Меню и проверка типа поля ввода",
                        "Tray menu and field-type check",
                    )
                } else {
                    tr(
                        "Подключится при следующем запуске",
                        "Connects on next start",
                    )
                };
                let reconnect = !connected
                    && self
                        .state
                        .status
                        .as_ref()
                        .is_some_and(|s| !s.layouts_changed);
                if row(
                    ui,
                    tr("Расширение GNOME", "GNOME extension"),
                    caption,
                    |ui| {
                        if reconnect {
                            return self.restart_button(ui);
                        }
                        ui.label(
                            RichText::new(tr("Включено", "Enabled"))
                                .size(14.0)
                                .color(accent(ui)),
                        );
                        false
                    },
                ) {
                    self.send(Action::Restart);
                }
            }
            if self.loaded && self.state.status.is_none() {
                ui.separator();
                if row(
                    ui,
                    tr("Доступ к клавиатуре", "Keyboard access"),
                    if self.state.desktop.gnome {
                        tr(
                            "Терминал настроит права и расширение GNOME",
                            "Set up device access and the extension in Terminal",
                        )
                    } else {
                        tr(
                            "Настройка прав в терминале",
                            "Configure permissions in Terminal",
                        )
                    },
                    |ui| button(ui, tr("Настроить", "Set up"), false),
                ) {
                    self.send(Action::Configure);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            use crate::system::Permission;
            let access = &self.state.desktop;
            for (enabled, permission, title, text) in [
                (
                    access.listen,
                    Permission::Listen,
                    tr("Мониторинг ввода", "Input Monitoring"),
                    tr(
                        "Распознавание клавиш и сочетаний",
                        "Detect keys and shortcuts",
                    ),
                ),
                (
                    access.accessibility,
                    Permission::Accessibility,
                    tr("Универсальный доступ", "Accessibility"),
                    tr(
                        "Замена текста и проверка поля ввода",
                        "Replace text and check input fields",
                    ),
                ),
                (
                    !access.accessibility || access.post,
                    Permission::Post,
                    tr("Отправка исправлений", "Send corrections"),
                    tr(
                        "Разрешите замену текста в активном поле",
                        "Allow kbd53 to replace text in the active field",
                    ),
                ),
            ] {
                let requested = &mut self.requested[permission as usize];
                if !enabled {
                    ui.separator();
                    let label = if *requested {
                        tr("Открыть", "Open")
                    } else {
                        tr("Разрешить", "Allow")
                    };
                    if row(ui, title, text, |ui| button(ui, label, false)) {
                        crate::system::request(permission, *requested);
                        *requested = true;
                    }
                } else {
                    *requested = false;
                }
            }
            if !access.ready() && self.loaded {
                ui.separator();
                if ui.link(tr("Завершить kbd53", "Quit kbd53")).clicked() {
                    self.send(Action::Quit);
                }
            }
        }
    }

    fn system_heading(&mut self, ui: &mut Ui, title: &str) {
        let current = self.state.saved.language;
        let choices = [
            (Language::System, tr("Как в системе", "System")),
            (Language::Russian, "Русский"),
            (Language::English, "English"),
        ];
        let mut selected = current;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(15.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(self.loaded && !self.busy, |ui| {
                    ui.spacing_mut().button_padding = vec2(5.0, 2.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (value, label) in choices.into_iter().rev() {
                        ui.selectable_value(&mut selected, value, label)
                            .on_hover_text(tr("Язык интерфейса", "Interface language"));
                    }
                });
            });
        });
        ui.add_space(2.0);
        if selected != current {
            self.send(Action::Language(selected));
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .link(
                        RichText::new(tr("Диагностика", "Diagnostics"))
                            .color(accent(ui))
                            .size(14.0),
                    )
                    .clicked()
                {
                    self.send(Action::Doctor);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.state.status.is_some()
                        && ui
                            .link(
                                RichText::new(tr("Остановить службу", "Stop service"))
                                    .color(secondary(ui))
                                    .size(14.0),
                            )
                            .clicked()
                    {
                        self.send(Action::Stop);
                    }
                });
            });
        });
        ui.add_space(6.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn required_gnome_extension_opens_confirmation_instead_of_starting() {
        use crate::system::ExtensionReason;
        use egui::{pos2, Event, PointerButton, RawInput, Rect};

        for (reason, running) in [
            (ExtensionReason::CheckLayout, false),
            (ExtensionReason::MultipleSources, false),
            (ExtensionReason::MultipleSources, true),
        ] {
            let ctx = egui::Context::default();
            let (actions, requests) = std::sync::mpsc::channel();
            let mut settings = Settings {
                client: crate::Client {
                    actions,
                    ..crate::check::disconnected()
                },
                logo: ctx.load_texture("logo", egui::ColorImage::example(), Default::default()),
                state: Default::default(),
                loaded: true,
                busy: false,
                focused: false,
                editing: false,
                sample: String::new(),
                editor: None,
                case_dialog: false,
                extension_dialog: false,
                message: None,
                deadline: None,
            };
            settings.state.desktop.gnome = true;
            settings.state.desktop.extension_reason = Some(reason);
            if running {
                settings.state.status = Status::parse(
                    "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift hint=layouts-changed",
                );
            }
            assert_eq!(
                settings.state.desktop.warning(&settings.state),
                Some(reason.message())
            );

            // Both the top action and its confirmation must be visible at
            // minimum window size, without scrolling down to Integration.
            let screen = Rect::from_min_size(pos2(0., 0.), vec2(456., 410.));
            let mut draw = |screen_rect, events| {
                let input = RawInput {
                    screen_rect: Some(screen_rect),
                    events,
                    ..Default::default()
                };
                ctx.run(input, |ctx| settings.page(ctx))
            };
            let prompt = tr("Включить…", "Enable…");
            let full_page = draw(Rect::from_min_size(screen.min, vec2(456., 1600.)), vec![]);
            let count = full_page.shapes.iter().filter(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == prompt)
            }).count();
            assert_eq!(
                count, 1,
                "the header and Integration must not duplicate the action"
            );
            for label in [prompt, tr("Включить", "Enable")] {
                let output = draw(screen, vec![]);
                if label != prompt {
                    let instructions = reason.instructions(running);
                    assert!(output.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == instructions)
                    }));
                }
                let pos = output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            let bounds = text.visual_bounding_rect();
                            if text.galley.text() == label && screen.contains_rect(bounds) {
                                return Some(bounds.center());
                            }
                        }
                        None
                    })
                    .expect("visible extension button");
                assert!(requests.try_recv().is_err());
                let click = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Default::default(),
                };
                draw(screen, vec![Event::PointerMoved(pos), click(true)]);
                draw(screen, vec![click(false)]);
            }
            assert!(matches!(requests.try_recv(), Ok(Action::Extension)));
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn case_note_only_suggests_option_for_an_unavailable_mac_case_key() {
        let line = "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift case_key=F15 case_available=false";
        let mut status = Status::parse(line).unwrap();
        assert!(case_note(&status, true).contains("2× правый Option"));
        status.case_key = Some(Hotkey::F12);
        assert!(case_note(&status, true).contains("2× правый Option"));
        assert!(!case_note(&status, false).contains("Option"));
        status.case_key = Some(Hotkey::DoubleRightOption);
        status.case_available = true;
        assert!(case_note(&status, true).contains("2× правый Shift"));
        status.hotkey = Hotkey::Pause;
        assert!(!case_note(&status, true).contains("Option"));
        status.word_available = false;
        assert!(!case_note(&status, true).contains("Shift"));
    }

    #[test]
    fn mac_case_buttons_fit_one_row_and_select_the_option_gesture() {
        use egui::{pos2, Event, PointerButton, RawInput, Rect};

        let ctx = egui::Context::default();
        let width = 456. - 88.; // Minimum window width less the modal margins.
        let draw = |events| {
            let mut choice = None;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 70.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().button_padding = vec2(12., 5.);
                        let row = ui.scope(|ui| {
                            case_buttons(ui, Some(Hotkey::Pause), Hotkey::DoubleShift, true, true)
                        });
                        choice = row.inner;
                        let size = row.response.rect.size();
                        assert!(size.x <= width && size.y <= 35., "button row {size:?}");
                    });
            });
            choice
        };
        let pos = pos2(55., 17.);
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        };
        draw(vec![]);
        draw(vec![Event::PointerMoved(pos), click(true)]);
        assert_eq!(draw(vec![click(false)]), Some(Hotkey::DoubleRightOption));
    }

    #[test]
    fn status_messages_leave_room_for_pause_at_minimum_window_width() {
        // The narrowest window still needs both margins, the logo, two
        // item gaps and the power button on the same row.
        let available = 456. - 40. - 48. - 16. - 102.;
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            for flags in [
                "mode=global hint=restricted",
                "mode=global hint=excluded",
                "mode=global hint=ambiguous",
                "mode=global hint=case-layout",
                "mode=global hint=shorter-selection",
                "mode=global hint=word-unavailable",
                "mode=global hint=case-unavailable",
                "mode=global hint=case-unavailable case_key=F15",
                "mode=off hint=app-off",
                "mode=off hint=unknown-off",
                "mode=manual hint=app-manual",
                "mode=manual hint=unknown-manual",
            ] {
                let status = Status::parse(&format!(
                    "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=F12 {flags}"
                ))
                .unwrap();
                for (text, size) in [(status.mode_title(), 21.), (status.hint.unwrap(), 13.)] {
                    let width = ctx.fonts(|fonts| {
                        let font = egui::FontId::proportional(size);
                        fonts.layout_no_wrap(text.into(), font, Color32::WHITE).size().x
                    });
                    assert!(width <= available, "{text} occupies {width} points");
                }
            }
        });
    }
}
