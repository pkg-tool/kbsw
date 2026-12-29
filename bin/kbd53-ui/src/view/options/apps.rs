//! Pick a foreground application without saving any part of its window title.

use crate::control::State;
use kbd53_config::{AppMode, AppsConfig};
use kbd53_i18n::text;
use kbd53_platform::layout::LayoutMemory;

use super::super::{accent, accessible, button, chip, choose, combo, row, strong, toggle_row};
use super::{egui, link, note, panel, section, Action, Editor, RichText, Ui};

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
        AppMode::Global => text::app_global(),
        AppMode::Manual => text::mode_manual(),
        AppMode::Off => text::app_disabled(),
    }
}

fn memory_note(memory: LayoutMemory, x11: bool) -> &'static str {
    match memory {
        LayoutMemory::Available => text::memory_description(),
        LayoutMemory::SystemManaged => text::memory_gnome(),
        LayoutMemory::Unavailable if cfg!(target_os = "macos") => text::memory_macos(),
        LayoutMemory::Unavailable if x11 => text::memory_x11(),
        LayoutMemory::Unavailable => text::memory_requirements(),
    }
}

fn app_row(ui: &mut Ui, id: &str, mode: AppMode, picked: bool) -> AppMode {
    let mut title = strong(id, 14.0);
    if picked {
        title = title.color(accent(ui));
    }
    let compact = ui.available_width() < 448.0;
    if compact {
        ui.add(egui::Label::new(title.clone()).wrap());
    }
    let mut selected = mode;
    ui.horizontal(|ui| {
        // Keep controls aligned without truncating a reverse-DNS bundle ID.
        if !compact {
            let width = ui.available_width() - 260.0;
            ui.allocate_ui(egui::vec2(width, ui.spacing().interact_size.y), |ui| {
                ui.set_width(width);
                ui.add(egui::Label::new(title).wrap());
            });
        }
        let control = combo(("app-mode", id))
            .width(168.0)
            .selected_text(describe(mode));
        let choices = [AppMode::Manual, AppMode::Off, AppMode::Global].map(|m| (m, describe(m)));
        let picker = choose(ui, control, &mut selected, choices, 0.);
        let name = format!("{} · {id}", text::app_explanation());
        accessible(&picker, &name, Some(describe(selected)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if link(ui, text::app_remove()) {
                selected = AppMode::Global;
            }
        });
    });
    selected
}

fn mode_help(ui: &mut Ui, mode: AppMode, detail: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui(egui::vec2(134.0, 0.0), |ui| {
            ui.set_width(134.0);
            ui.add(egui::Label::new(strong(describe(mode), 13.0)).wrap());
        });
        ui.vertical(|ui| note(ui, detail));
    });
}

impl Editor {
    pub(crate) fn pick(&mut self, id: String) {
        // A pick already in flight must not change the draft a dialog refers to.
        if self.discard.is_some() {
            return;
        }
        if self.cfg.apps.mode(Some(&id)) == AppMode::Global {
            assign(&mut self.cfg.apps, &id, AppMode::Manual);
            self.invalidate();
        }
        self.picked = Some(id);
    }

    pub(super) fn apps_page(&mut self, ui: &mut Ui, state: &State, action: &mut Option<Action>) {
        let status = state.status.as_ref();
        let ids = status.and_then(|s| s.app_ids);
        let memory = status.map(|s| s.memory).unwrap_or_default();
        #[cfg(target_os = "linux")]
        let x11 = state.desktop.x11;
        #[cfg(not(target_os = "linux"))]
        let x11 = false;
        let apps = &self.cfg.apps;
        let mut change = None;
        panel(ui, |ui| {
            if state.picking {
                if row(ui, text::pick_focus(), text::pick_timeout(), |ui| {
                    button(ui, text::pick_cancel(), false)
                }) {
                    *action = Some(Action::Pick(false));
                }
            } else if ids == Some(true) {
                if row(ui, text::app_modes(), text::pick_instructions(), |ui| {
                    button(ui, text::pick_app(), true)
                }) {
                    self.picked = None;
                    *action = Some(Action::Pick(true));
                }
            } else if ids == Some(false) {
                ui.label(strong(text::pick_requires_extension(), 14.0));
                note(ui, text::pick_extension_help());
            } else {
                ui.label(strong(text::app_modes(), 15.0));
                let help = if status.is_some() {
                    text::pick_upgrade()
                } else if state.starting {
                    text::starting()
                } else {
                    text::pick_start()
                };
                note(ui, help);
            }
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
                ui.separator();
                note(ui, text::app_no_modes());
            }
            for id in ids {
                ui.separator();
                let mode = apps.mode(Some(id));
                let selected = app_row(ui, id, mode, self.picked.as_deref() == Some(id));
                if selected != mode {
                    change = Some((id.to_owned(), selected));
                }
            }
        });
        if let Some((id, mode)) = change {
            assign(&mut self.cfg.apps, &id, mode);
            if self.picked.as_ref() == Some(&id) && mode == AppMode::Global {
                self.picked = None;
            }
            self.invalidate();
        }
        let fallback = match self.cfg.apps.mode(None) {
            AppMode::Off => Some(text::app_unknown_disabled()),
            AppMode::Manual => Some(text::app_unknown_manual()),
            AppMode::Global => None,
        };
        if let Some(message) = fallback {
            ui.label(
                RichText::new(message)
                    .size(13.0)
                    .color(ui.visuals().warn_fg_color),
            );
        }

        ui.add_space(6.0);
        panel(ui, |ui| {
            let enabled = &mut self.cfg.apps.remember_layout;
            let title = text::memory_enable();
            let detail = memory_note(memory, x11);
            if memory == LayoutMemory::SystemManaged && !*enabled {
                row(ui, title, detail, |ui| {
                    chip(ui, text::memory_managed(), false);
                    false
                });
            } else if toggle_row(
                ui,
                title,
                detail,
                *enabled,
                memory == LayoutMemory::Available || *enabled,
            ) {
                *enabled = !*enabled;
            }
        });

        section(ui, text::app_explanation());
        let global = if self.cfg.general.auto {
            text::app_auto_on()
        } else {
            text::app_auto_off()
        };
        panel(ui, |ui| {
            mode_help(ui, AppMode::Global, &text::app_default_help(global));
            ui.separator();
            mode_help(ui, AppMode::Manual, text::app_manual_help());
            ui.separator();
            mode_help(ui, AppMode::Off, text::app_disabled_help());
        });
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
