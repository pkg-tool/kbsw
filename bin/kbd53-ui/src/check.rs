//! Native package check. Exercise the real event loop, graphics backend and
//! settings pages without a service, permission requests or saved changes.

use std::sync::mpsc;

use eframe::egui;
use kbd53_i18n::LANGUAGES;

use crate::editor::{Editor, Page};
use crate::{system, Client, Settings};

pub fn disconnected() -> Client {
    Client {
        actions: mpsc::channel().0,
        updates: mpsc::channel().1,
    }
}

pub fn run(mut settings: Settings) -> Box<dyn eframe::App> {
    settings.loaded = true;
    system::update_menu(&settings.state, false);
    Box::new(Check { settings, step: 0 })
}

struct Check {
    settings: Settings,
    step: usize,
}

impl eframe::App for Check {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.events.clear();
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        const PAGES: [Option<Page>; 7] = [
            None,
            None,
            Some(Page::Layouts),
            Some(Page::Rules),
            Some(Page::Apps),
            None,
            None,
        ];
        let Some(&language) = LANGUAGES.get(self.step / PAGES.len()) else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let page = PAGES[self.step % PAGES.len()];
        self.settings.state.saved.language = language;
        language.apply();
        self.settings.system_page = self.step % PAGES.len() == 1;
        self.settings.case_dialog = self.step % PAGES.len() == PAGES.len() - 1;
        self.settings.state.status = if self.step % PAGES.len() == PAGES.len() - 2 {
            Some(crate::control::Status::parse(
                "OK paused=false layout=None app=None events=0 auto=true corrections=0 hotkey=DoubleShift case_key=Off panel=true blocked=true shortcuts=false hint=layouts-changed",
            ).expect("changed layouts status"))
        } else if self.settings.case_dialog {
            let key = if cfg!(target_os = "macos") {
                "DoubleRightOption"
            } else {
                "F12"
            };
            Some(crate::control::Status::parse(&format!(
                "OK paused=false layout=None app=None events=0 auto=true corrections=0 hotkey=DoubleShift case_key={key} panel=true",
            )).expect("case shortcut status"))
        } else {
            None
        };
        system::update_menu(&self.settings.state, false);
        // This runs on the main thread. The TIS query is safe on macOS
        // even on a runner with one layout and no Accessibility permission.
        self.settings.editor = page.map(|p| Box::new(Editor::open(p, Default::default(), false)));
        self.settings.page(ctx);
        self.step += 1;
        if self.step % PAGES.len() == 0 {
            println!(
                "PASS kbd53-ui rendered all settings pages ({})",
                language.code()
            );
        }
        ctx.request_repaint();
    }
}
