//! Render populated editors without opening a native window or reading desktop data.
use super::{egui, text, Page, Ui};
use crate::control::{isolated_language_test, State, Status};
use crate::editor::tests::test_editor;
use egui::{vec2, Context, Pos2, RawInput, Rect};
use kbd53_config::Rule;

// Use a tall canvas to include controls that are normally reached by scrolling.
// Horizontal overflow, on the other hand, would leave a control inaccessible.
fn render(ctx: &Context, width: f32, mut draw: impl FnMut(&mut Ui)) -> Labels {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1800.0))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&input.viewport_id)
        .unwrap()
        .native_pixels_per_point = Some(1.25);
    let output = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                draw(ui);
                assert!(
                    ui.min_rect().right() <= width + 1.0,
                    "Editor wider than {width} points"
                );
            });
    });
    let mut labels = Vec::new();
    for shape in output.shapes {
        if let egui::Shape::Text(t) = shape.shape {
            let label = t.galley.text();
            if label.is_empty() {
                continue;
            }
            let bounds = t.visual_bounding_rect();
            assert!(
                !t.galley.elided && shape.clip_rect.contains_rect(bounds),
                "Clipped {label:?} at {bounds:?} in {:?}",
                shape.clip_rect
            );
            labels.push((label.to_owned(), bounds));
        }
    }
    Labels(labels)
}

struct Labels(Vec<(String, Rect)>);

impl Labels {
    fn at(&self, label: &str) -> Rect {
        self.0
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("Missing {label:?}"))
            .1
    }
}

fn check_editors(ctx: &Context, width: f32) {
    let mut editor = test_editor(Default::default());
    editor.page = Page::Layouts;
    editor.sources[0].current = true;
    editor.registry.current = Some(editor.registry.layouts[0].id);
    editor.sources.push(kbd53_app::sources::Source {
        id: "com.apple.keylayout.ABC".into(),
        current: false,
        ..editor.sources[0].clone()
    });
    editor.cfg.layouts.manual.push("us".into());
    for expanded in [false, true] {
        editor.advanced = expanded;
        let labels = render(ctx, width, |ui| editor.layouts_page(ui));
        assert!(
            labels.at(text::layout_english()).right() < labels.at(text::layout_active()).left()
        );
        let warning = labels.at(text::manual_min_layouts());
        if expanded {
            assert!(labels.at(text::pair_manual()).bottom() < warning.top());
            assert!(warning.bottom() < labels.at(text::pair_auto()).top());
        } else {
            assert!(labels.at(text::pair_more()).bottom() < warning.top());
        }
    }
    let variant = "CustomKeyboardLayoutWithAVeryLongVariantName".repeat(2);
    editor.sources[0].current = false;
    editor.sources.push(kbd53_app::sources::Source {
        id: variant.clone(),
        current: true,
        language: "custom".repeat(8),
        ..editor.sources[0].clone()
    });
    let labels = render(ctx, width, |ui| editor.layouts_page(ui));
    assert!(labels.at(&variant).bottom() < labels.at(text::pair_title()).top());

    editor.page = Page::Rules;
    editor.cfg.rules.suggest_exceptions = true;
    editor.cfg.rules.entries.push(Rule::keep("Example".into()));
    editor
        .cfg
        .rules
        .entries
        .push(Rule::keep("longword".repeat(12)));
    editor.rule = Rule {
        target: Some("com.apple.keylayout.ABC".into()),
        ..Rule::keep("EXAMPLE".into())
    };
    let labels = render(ctx, width, |ui| editor.rules_page(ui));
    let target = text::rule_target(format!("{} (ABC)", text::layout_english()));
    assert!(labels.at("EXAMPLE").bottom() < labels.at(text::rule_duplicate()).top());
    assert!(labels.at(text::rule_duplicate()).bottom() < labels.at(&target).top());
    assert!(labels.at(&target).right() < labels.at(text::cancel()).left());
    assert!(labels.at(text::edit()).right() < labels.at(text::delete()).left());
    editor.rule.prefix = true;
    editor.rule.pattern = "x".into();
    editor.rule.target = Some(variant.clone());
    let labels = render(ctx, width, |ui| editor.rules_page(ui));
    assert!(labels.at("x").bottom() < labels.at(text::rule_prefix_min()).top());
    assert!(labels.at(&text::rule_target(variant)).right() < labels.at(text::cancel()).left());

    editor.page = Page::Apps;
    let id = "org.example.Desktop.ALongApplicationIdentifierWithoutSpaces".repeat(2);
    editor.cfg.apps.blocklist.push("org.example.Writer".into());
    editor.pick(id.clone());
    let mut state = State::default();
    let mut apps = |state: &State| render(ctx, width, |ui| editor.apps_page(ui, state, &mut None));
    let stopped = apps(&state);
    assert!(stopped.at(text::pick_start()).bottom() < stopped.at(&id).top());
    state.starting = true;
    apps(&state).at(text::starting());
    state.starting = false;
    state.status = Status::parse("OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift memory=on");
    apps(&state).at(text::pick_upgrade());
    state.status.as_mut().unwrap().app_ids = Some(true);
    let labels = apps(&state);
    assert!(!labels.at(&id).intersects(labels.at(text::mode_manual())));
    assert!(labels.at(text::mode_manual()).right() < labels.at(text::app_remove()).left());
    assert!(
        labels.at(text::app_disabled()).bottom() < labels.at(text::app_unknown_disabled()).top()
    );
}

#[test]
fn populated_editors_fit_and_explain_invalid_drafts() {
    isolated_language_test(
        "view::options::editor_tests::populated_editors_fit_and_explain_invalid_drafts",
        || {
            let ctx = Context::default();
            crate::view::configure(&ctx);
            for language in kbd53_i18n::LANGUAGES {
                language.apply();
                for width in [412.0, 548.0] {
                    println!("{language:?} at {width} points");
                    check_editors(&ctx, width);
                }
            }
        },
    );
}
