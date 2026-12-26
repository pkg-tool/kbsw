//! Pick a foreground application without saving any part of its window title.

use kbd53_config::{AppMode, AppsConfig};
use kbd53_i18n::{tr, tr_format};
use kbd53_platform::layout::LayoutMemory;

use super::{accent, button, egui, link, note, panel, section, Action, Editor, RichText, Ui};

fn assign(apps: &mut AppsConfig, id: &str, mode: AppMode) {
    for values in [&mut apps.manual_only, &mut apps.blocklist] {
        values.retain(|value| !value.eq_ignore_ascii_case(id));
    }
    match mode {
        AppMode::Global => {}
        AppMode::Manual => apps.manual_only.push(id.to_owned()),
        AppMode::Off => apps.blocklist.push(id.to_owned()),
    }
}

fn describe(mode: AppMode) -> &'static str {
    match mode {
        AppMode::Global => tr("Общий режим", "Default mode"),
        AppMode::Manual => tr("Только вручную", "Manual only"),
        AppMode::Off => tr("Не исправлять", "Disabled"),
    }
}

fn memory_note(memory: LayoutMemory, x11: bool) -> &'static str {
    match memory {
        LayoutMemory::Available => tr(
            "При возвращении в приложение kbd53 может вернуть его последнюю раскладку. Если вы уже начали печатать, переключения не будет.",
            "When you return to an app, kbd53 can restore its last layout. It will not switch if you already started typing.",
        ),
        LayoutMemory::SystemManaged => tr(
            "В GNOME уже включена отдельная раскладка для каждого окна. Переключением управляет система.",
            "GNOME already uses a separate layout per window and manages switching itself.",
        ),
        LayoutMemory::Unavailable if cfg!(target_os = "macos") => tr(
            "Чтобы macOS запоминала раскладку документа, откройте «Системные настройки» → «Клавиатура» → «Ввод текста» → «Изменить» и включите автоматическое переключение на источник ввода документа.",
            "To have macOS remember the layout for each document, open System Settings → Keyboard → Text Input → Edit and enable automatic switching to a document’s input source.",
        ),
        LayoutMemory::Unavailable if x11 => tr(
            "В X11 раскладка может смениться уже после первой буквы. Настройте её запоминание в параметрах рабочего стола.",
            "X11 can switch layouts after you start typing. Check your desktop’s layout settings to remember a layout per app.",
        ),
        LayoutMemory::Unavailable => tr(
            "Доступно в GNOME Wayland с обновлённым расширением и раскладками XKB. Запустите службу для проверки.",
            "Available on GNOME Wayland with the updated extension and XKB layouts. Start the service to check.",
        ),
    }
}

impl Editor {
    pub(crate) fn pick(&mut self, id: String) {
        if self.cfg.apps.mode(Some(&id)) == AppMode::Global {
            assign(&mut self.cfg.apps, &id, AppMode::Manual);
            self.invalidate();
        }
        self.picked = Some(id);
    }

    pub(super) fn apps_page(
        &mut self,
        ui: &mut Ui,
        ids: Option<bool>,
        memory: LayoutMemory,
        picking: bool,
        x11: bool,
        action: &mut Option<Action>,
    ) {
        panel(ui, |ui| {
            if picking {
                ui.label(tr(
                    "Переключитесь в нужное приложение, затем вернитесь сюда.",
                    "Switch to the target app, then return here.",
                ));
                note(
                    ui,
                    tr(
                        "Выбор доступен в течение 20 секунд. Вводить текст не нужно.",
                        "Picking stays active for 20 seconds. No typing required.",
                    ),
                );
                if link(ui, tr("Отменить выбор", "Cancel")) {
                    *action = Some(Action::Pick(false));
                }
            } else if ids == Some(true) {
                if button(ui, tr("Выбрать приложение", "Pick app"), true) {
                    self.picked = None;
                    *action = Some(Action::Pick(true));
                }
                note(
                    ui,
                    tr(
                        "Перейдите в нужное окно и вернитесь. Проверьте идентификатор и режим перед сохранением.",
                        "Focus the target window and come back. Check the ID and mode before saving.",
                    ),
                );
            } else if ids == Some(false) {
                ui.label(tr(
                    "Без расширения GNOME определить приложение нельзя.",
                    "Apps cannot be identified without the GNOME extension.",
                ));
                note(
                    ui,
                    tr(
                        "Включите расширение и перезапустите службу. Существующие ограничения можно снять здесь.",
                        "Enable the extension and restart the service. Existing limits can be removed here.",
                    ),
                );
            } else {
                ui.label(tr(
                    "Для выбора приложения запустите новую версию службы.",
                    "Start the new service version to pick an app.",
                ));
            }
        });
        let apps = &self.cfg.apps;
        section(ui, tr("Режимы исправления", "App modes"));
        let mut ids = Vec::<&str>::new();
        for id in self
            .picked
            .iter()
            .chain(&apps.blocklist)
            .chain(&apps.manual_only)
        {
            if !ids.iter().any(|entry| entry.eq_ignore_ascii_case(id)) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            note(
                ui,
                tr(
                    "Все приложения следуют общим настройкам.",
                    "All apps follow the global settings.",
                ),
            );
        }
        let mut change = None;
        for id in ids {
            let mode = apps.mode(Some(id));
            panel(ui, |ui| {
                let picked = self.picked.as_deref() == Some(id);
                let mut title = RichText::new(id).strong();
                if picked {
                    title = title.color(accent(ui));
                }
                ui.add(egui::Label::new(title).wrap());
                ui.horizontal(|ui| {
                    let mut new_mode = mode;
                    egui::ComboBox::from_id_salt(("app-mode", id))
                        .width(176.0)
                        .selected_text(describe(mode))
                        .show_ui(ui, |ui| {
                            for choice in [AppMode::Manual, AppMode::Off, AppMode::Global] {
                                ui.selectable_value(&mut new_mode, choice, describe(choice));
                            }
                        });
                    if link(ui, tr("Убрать", "Remove")) {
                        new_mode = AppMode::Global;
                    }
                    if mode != new_mode {
                        change = Some((id.to_owned(), new_mode));
                    }
                });
            });
        }
        if let Some((id, mode)) = change {
            assign(&mut self.cfg.apps, &id, mode);
            if self.picked.as_ref() == Some(&id) && mode == AppMode::Global {
                self.picked = None;
            }
            self.invalidate();
        }
        section(ui, tr("Раскладка приложения", "Per-app layout"));
        panel(ui, |ui| {
            let enabled = &mut self.cfg.apps.remember_layout;
            ui.add_enabled(
                memory == LayoutMemory::Available || *enabled,
                egui::Checkbox::new(
                    enabled,
                    tr(
                        "Запоминать раскладку до выхода из kbd53",
                        "Remember layout until kbd53 exits",
                    ),
                ),
            );
            note(ui, memory_note(memory, x11));
        });
        section(ui, tr("Как это работает", "How it works"));
        let global = if self.cfg.general.auto {
            tr("автоисправление включено", "auto-correct on")
        } else {
            tr("автоисправление выключено", "auto-correct off")
        };
        note(
            ui,
            tr_format!(
                "Общий режим — {global}. Чтобы вернуться к нему, уберите приложение из списка.",
                "Default mode — {global}. Remove an app from the list to reset it."
            ),
        );
        note(
            ui,
            tr(
                "Только вручную — исправляйте слово или выделение своей клавишей. Отмена доступна.",
                "Manual only — fix a word or selection with your shortcut. Undo stays available.",
            ),
        );
        note(
            ui,
            tr(
                "Не исправлять — без истории ввода. Клавиши остаются приложению.",
                "Disabled — no input history. Keys pass straight to the app.",
            ),
        );
        let fallback = match self.cfg.apps.mode(None) {
            AppMode::Off => tr(
                "Если приложение не определено, исправления тоже отключаются.",
                "When an app cannot be identified, fixes are disabled too.",
            ),
            AppMode::Manual => tr(
                "Если приложение не определено, доступно только ручное исправление.",
                "When an app cannot be identified, only manual fixes are available.",
            ),
            AppMode::Global => return,
        };
        ui.label(RichText::new(fallback).color(ui.visuals().warn_fg_color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Page, Save};
    use kbd53_config::Config;

    #[test]
    fn picking_never_relaxes_an_existing_exclusion_or_writes_to_disk() {
        let mut config = Config::default();
        config.apps.blocklist = vec!["Editor".into(), "EDITOR".into()];
        config.apps.manual_only.push("editor".into());
        let mut editor = Editor::open(Page::Apps, config, false);
        editor.pick("editor".into());
        assert!(!editor.changed());
        editor.pick("example.chat".into());
        assert!(editor.changed());
        let Save::Apps(old, mut new) = *editor.save() else {
            panic!()
        };
        assert_eq!(old.mode(Some("example.chat")), AppMode::Global);
        assert_eq!(new.mode(Some("example.chat")), AppMode::Manual);
        assert_eq!(new.mode(Some("Editor")), AppMode::Off);
        assign(&mut new, "eDitor", AppMode::Global);
        assert_eq!(new.mode(Some("editor")), AppMode::Global);
        assert_eq!(new.manual_only, ["example.chat"]);
        assert!(new.blocklist.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unavailable_memory_note_distinguishes_x11_from_wayland() {
        assert!(memory_note(LayoutMemory::Unavailable, true).contains("X11"));
        assert!(memory_note(LayoutMemory::Unavailable, false).contains("GNOME Wayland"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn document_layout_note_points_to_macos_settings() {
        assert!(memory_note(LayoutMemory::Unavailable, false).contains("macOS"));
    }
}
