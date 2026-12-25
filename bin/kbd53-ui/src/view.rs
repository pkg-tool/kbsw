use eframe::egui::{
    self, vec2, Align, Button, Color32, CursorIcon, Frame, Layout, Margin, RichText, Sense, Stroke,
    Ui, WidgetInfo, WidgetType,
};
use kbd53_config::Hotkey;

use super::{Action, Duration, Instant, Settings};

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
    let mut button = Button::new(RichText::new(label).size(14.0))
        .corner_radius(8)
        .min_size(vec2(102.0, 34.0));
    if primary {
        button = Button::new(RichText::new(label).size(14.0).color(Color32::WHITE))
            .fill(BLUE)
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(vec2(102.0, 34.0));
    }
    ui.add(button)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn key_name(key: Hotkey) -> &'static str {
    match key {
        Hotkey::Pause if cfg!(target_os = "macos") => "F15",
        Hotkey::Pause => "Pause",
        Hotkey::DoubleShift => "Двойной Shift",
        Hotkey::F12 => "F12",
        Hotkey::Off => "Выкл.",
    }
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
                                section(ui, "Разрешения и запуск");
                                panel(ui, |ui| self.integration(ui));
                            }
                            section(ui, "Исправление раскладки");
                            panel(ui, |ui| self.preferences(ui));
                            if !needs_access {
                                section(ui, "Система");
                                panel(ui, |ui| self.integration(ui));
                            }
                            self.footer(ui);
                        });
                    });
                });
        });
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
                button(ui, "Закрыть", true)
            });
            if modal.inner || modal.should_close() {
                self.message = None;
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let waiting = !self.loaded || self.state.starting;
        let (title, action) = match status {
            _ if !self.loaded => ("Подключение…", "Запустить"),
            _ if self.state.starting => ("Запуск…", "Запустить"),
            None => ("Свитчер остановлен", "Запустить"),
            Some(s) if s.paused => ("На паузе", "Продолжить"),
            Some(s) if s.auto => ("Авторежим", "Пауза"),
            Some(_) => ("Ручной режим", "Пауза"),
        };
        let detail = status
            .map(|s| {
                format!(
                    "{}   ·   Исправлений за сеанс — {}",
                    s.layout(),
                    s.corrections
                )
            })
            .unwrap_or_else(|| "Исправление слов во всех приложениях".into());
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
                if ui
                    .add_enabled_ui(!self.busy && !waiting, |ui| button(ui, action, true))
                    .inner
                {
                    self.send(Action::Power);
                }
            });
        });
        if self.loaded {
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

    fn preferences(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let running = status.is_some();
        let auto = status.map_or(self.state.saved.auto, |s| s.auto);
        let cycle = status.map_or(Some(self.state.saved.cycle_word), |s| s.cycle);
        let selected = self.key();
        let paused = status.is_some_and(|s| s.paused);
        let russian = status.is_some_and(|s| s.code.starts_with("ru"));
        ui.add_enabled_ui(running && !self.busy, |ui| {
            let title = "Автоисправление";
            if row(
                ui,
                title,
                "После пробела или знака препинания",
                |ui| toggle(ui, title, auto),
            ) {
                self.send(Action::Auto);
            }
            ui.separator();
            ui.add_space(2.0);
            ui.label(RichText::new("Исправить выделение или последнее слово").size(15.0));
            ui.add_space(1.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let unit = (ui.available_width() - 15.0) / 4.7;
                for key in [Hotkey::Pause, Hotkey::F12, Hotkey::DoubleShift, Hotkey::Off] {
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
                    if ui
                        .add(option)
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                        && !chosen
                    {
                        self.send(Action::Hotkey(key));
                    }
                }
            });
            let hint = match selected {
                Hotkey::DoubleShift => "2× левый Shift — исправить, 2× правый — отменить".into(),
                Hotkey::Off => "Горячие клавиши отключены".into(),
                key => format!("Отменить последнее исправление — Shift+{}", key_name(key)),
            };
            ui.label(RichText::new(hint).color(secondary(ui)).size(13.0));
            ui.add_space(2.0);
            ui.separator();
            let title = "Раскладки по кругу";
            let hint = if running && cycle.is_none() {
                "Обновите и перезапустите службу kbd53"
            } else {
                "Повторное нажатие меняет раскладку того же слова"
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
        ui.label(RichText::new("Проверка ввода").size(15.0));
        let example = if russian { "руддщ" } else { "ghbdtn" };
        let hint = if !running || paused {
            "Запустите свитчер для проверки".into()
        } else if auto {
            format!("Наберите {example} и пробел")
        } else if selected == Hotkey::Off {
            "Включите автоисправление или выберите клавишу".into()
        } else {
            format!("Наберите {example} и нажмите {}", key_name(selected))
        };
        ui.add_enabled_ui(running && !paused, |ui| {
            let field = egui::TextEdit::singleline(&mut self.sample)
                .hint_text(RichText::new(hint).color(secondary(ui)))
                .font(egui::FontId::proportional(15.0))
                .margin(Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY)
                .char_limit(512);
            if ui.add(field).changed() {
                self.deadline = Some(Instant::now() + Duration::from_millis(250));
                ui.ctx().request_repaint_after(Duration::from_millis(260));
            }
        });
        ui.add_space(4.0);
    }

    fn integration(&mut self, ui: &mut Ui) {
        let title = "Запускать при входе";
        let startup = self.state.startup;
        let detail = if self.loaded && startup.is_none() {
            "Проверьте доступ к файлу автозапуска"
        } else {
            "Запускать свитчер в фоновом режиме"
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
            if self.state.desktop.gnome && !self.state.desktop.extension {
                ui.separator();
                if row(
                    ui,
                    "Расширение GNOME",
                    "Меню и проверка типа поля ввода",
                    |ui| {
                        ui.add_enabled_ui(!self.busy, |ui| button(ui, "Включить", false))
                            .inner
                    },
                ) {
                    self.send(Action::Extension);
                }
            }
            if self.state.desktop.gnome && self.state.desktop.extension {
                ui.separator();
                let connected = self.state.status.as_ref().is_some_and(|s| s.panel);
                let caption = if connected {
                    "Меню и проверка типа поля ввода"
                } else {
                    "Подключится при следующем запуске"
                };
                row(ui, "Расширение GNOME", caption, |ui| {
                    ui.label(RichText::new("Включено").size(14.0).color(accent(ui)));
                    false
                });
            }
            if self.loaded && self.state.status.is_none() {
                ui.separator();
                if row(
                    ui,
                    "Доступ к клавиатуре",
                    "Настройка прав в терминале",
                    |ui| button(ui, "Настроить", false),
                ) {
                    self.send(Action::Configure);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let access = &self.state.desktop;
            for (enabled, listen, title, text) in [
                (
                    access.listen,
                    true,
                    "Мониторинг ввода",
                    "Распознавание клавиш и сочетаний",
                ),
                (
                    access.accessibility,
                    false,
                    "Универсальный доступ",
                    "Замена текста и проверка поля ввода",
                ),
            ] {
                if !enabled {
                    ui.separator();
                    let requested = &mut self.requested[usize::from(listen)];
                    let label = if *requested {
                        "Открыть"
                    } else {
                        "Разрешить"
                    };
                    if row(ui, title, text, |ui| button(ui, label, false)) {
                        crate::system::request(listen, *requested);
                        *requested = true;
                    }
                }
            }
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .link(RichText::new("Диагностика").color(accent(ui)).size(14.0))
                    .clicked()
                {
                    self.send(Action::Doctor);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.state.status.is_some()
                        && ui
                            .link(
                                RichText::new("Остановить службу")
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
