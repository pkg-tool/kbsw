//! Exercise the settings window with real egui input and no desktop or service.
use super::*;
use crate::control::isolated_language_test;
use egui::{Context, Event, FullOutput, Key, Pos2, RawInput, Rect, Vec2};

const LONG_LAYOUT: &str = "DeutscheTastaturbelegungMitUmlautenÄÖÜßUndLangerVariantenbezeichnung";

fn settings(ctx: &Context) -> Settings {
    let mut settings = Settings {
        client: crate::check::disconnected(),
        logo: ctx.load_texture("logo", egui::ColorImage::example(), Default::default()),
        state: Default::default(),
        loaded: true,
        busy: false,
        focused: false,
        editing: false,
        layouts_open: false,
        sample: String::new(),
        editor: None,
        system_page: false,
        case_dialog: false,
        stop_dialog: false,
        #[cfg(target_os = "linux")]
        extension_dialog: false,
        message: None,
        deadline: None,
        #[cfg(target_os = "macos")]
        hide_on_launch: false,
        #[cfg(target_os = "macos")]
        requested: [false; 3],
    };
    settings.state.status = Status::parse("OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift case_key=F12 cycle_word=true offer=7 panel=true example=ru short_words=false");
    settings.state.status.as_mut().unwrap().code = LONG_LAYOUT.into();
    settings.state.startup = Some(true);
    settings
}

fn ready_settings(ctx: &Context) -> Settings {
    let mut app = settings(ctx);
    #[cfg(target_os = "linux")]
    {
        app.state.desktop.gnome = true;
        app.state.desktop.extension = true;
    }
    #[cfg(target_os = "macos")]
    {
        app.state.desktop.listen = true;
        app.state.desktop.accessibility = true;
        app.state.desktop.post = true;
    }
    app
}

fn frame(
    ctx: &Context,
    settings: &mut Settings,
    size: Vec2,
    scale: f32,
    key: Option<Key>,
) -> FullOutput {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&input.viewport_id)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    if let Some(key) = key {
        for pressed in [true, false] {
            input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            });
        }
    }
    let out = ctx.run(input, |ctx| settings.page(ctx));
    assert_eq!(out.pixels_per_point, scale);
    // The page scrolls vertically. Sideways overflow would hide text permanently.
    for shape in &out.shapes {
        if let egui::Shape::Text(t) = &shape.shape {
            let label = t.galley.text();
            if !label.is_empty() {
                let bounds = t.visual_bounding_rect();
                assert!(
                    !t.galley.elided
                        && bounds.left() >= shape.clip_rect.left()
                        && bounds.right() <= shape.clip_rect.right(),
                    "Clipped label {label:?} at {bounds:?} in {:?}",
                    shape.clip_rect
                );
            }
        }
    }
    out
}

fn visible(output: &FullOutput, label: &str) -> Rect {
    visible_at(output, label, |_| true)
}

fn visible_at(output: &FullOutput, label: &str, check: impl Fn(Rect) -> bool) -> Rect {
    output
        .shapes
        .iter()
        .find_map(|s| {
            let egui::Shape::Text(t) = &s.shape else {
                return None;
            };
            let bounds = t.visual_bounding_rect();
            (check(bounds)
                && t.galley.text() == label
                && !t.galley.elided
                && s.clip_rect.contains_rect(bounds))
            .then_some(bounds)
        })
        .unwrap_or_else(|| panic!("Missing or clipped label {label:?}"))
}

fn tab_to(draw: &mut impl FnMut(Option<Key>) -> FullOutput, label: &str) {
    // Look for focus events instead of relying on the number of preceding controls.
    for _ in 0..32 {
        let out = draw(Some(Key::Tab));
        if out.platform_output.events.iter().any(|e| {
            matches!(e, egui::output::OutputEvent::FocusGained(info) if info.label.as_deref() == Some(label))
        }) {
            return;
        }
    }
    panic!("Tab never focused {label:?}");
}

fn check_window(language: Language, size: Vec2, scale: f32) {
    language.apply();
    let ctx = Context::default();
    configure(&ctx);
    ctx.style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
    let mut settings = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    settings.client.actions = actions;
    // A connected service may resolve System differently from the GUI process.
    let (current, target, open, select) = match language {
        Language::German => (Language::System, Language::English, Key::Enter, Key::Space),
        Language::English => (language, Language::System, Key::Space, Key::Enter),
        _ => (language, Language::German, Key::Enter, Key::Space),
    };
    settings.state.saved.language = current;
    for count in [0, 1, 2, 5, 21] {
        settings.state.status.as_mut().unwrap().corrections = count;
        let output = frame(&ctx, &mut settings, size, scale, None);
        let detail = visible(
            &output,
            &format!("·   {}", session_status(count, LONG_LAYOUT)),
        );
        let pause = visible(&output, text::pause());
        assert!(detail.top() > pause.bottom());
        let rules = if size.x < 700. {
            text::rules_pending()
        } else {
            text::rules()
        };
        for label in [
            text::apps(),
            text::layouts(),
            rules,
            text::nav_system(),
            text::correction(),
        ] {
            visible(&output, label);
        }
    }
    let system = if current.is_system() {
        language
    } else {
        Language::System
    };
    let automatic = text::language_system(system.native_name());
    let label = |lang: Language| {
        if lang.is_system() {
            automatic.as_str()
        } else {
            lang.native_name()
        }
    };
    let mut draw = |key| frame(&ctx, &mut settings, size, scale, key);
    // The full-size picker and permission controls are on the System page.
    tab_to(&mut draw, text::nav_system());
    draw(Some(Key::Enter));
    draw(None);
    tab_to(&mut draw, text::interface_language());
    // The scroll area applies the requested position on the following pass.
    draw(None);
    let focused = draw(None);
    let caption = visible(&focused, text::ui_language());
    let selected = visible_at(&focused, label(current), |r| {
        r.left() > caption.right() && r.top() < caption.bottom() + 32.
    });
    assert!(caption.right() < selected.left());
    let opener = ctx.memory(|m| m.focused()).expect("language picker focus");
    draw(Some(open));
    let menu = draw(None);
    assert!(ctx.memory(|m| m.any_popup_open()));
    for &choice in LANGUAGES {
        visible(&menu, choice.native_name());
    }
    visible(&menu, &automatic);
    let picker_id = ctx.memory(|m| m.focused());
    draw(Some(Key::ArrowDown));
    draw(None);
    draw(Some(Key::Escape));
    draw(None);
    assert!(!ctx.memory(|m| m.any_popup_open()));
    assert_eq!(ctx.memory(|m| m.focused()), Some(opener));
    assert_ne!(picker_id, Some(opener));
    assert!(requests.try_recv().is_err());
    draw(Some(open));
    draw(None);
    // Start at the current language. Browse backwards, forwards and by Tab.
    match language {
        Language::English => {
            draw(Some(Key::Home));
        }
        Language::German => tab_to(&mut draw, label(target)),
        _ => {
            draw(Some(Key::End));
            draw(None);
            draw(Some(Key::ArrowUp));
            draw(None);
            draw(Some(Key::ArrowUp));
        }
    }
    draw(None);
    draw(Some(select));
    assert!(!ctx.memory(|m| m.any_popup_open()));
    assert!(matches!(requests.try_recv(), Ok(Action::Language(l)) if l == target));
    assert!(requests.try_recv().is_err());
    // Simulate the asynchronous language change. A temporary disabled frame
    // must not send the next Tab back to the beginning of the window.
    draw(None);
    settings.busy = false;
    settings.state.saved.language = target;
    frame(&ctx, &mut settings, size, scale, None);
    assert_eq!(ctx.memory(|m| m.focused()), Some(opener));

    // Keep editors off the real desktop. The same geometry checks in frame()
    // cover their headings, drafts, controls and preview labels.
    for (page, heading) in [
        (Page::Layouts, text::layouts()),
        (Page::Rules, text::rules()),
        (Page::Apps, text::apps()),
    ] {
        let mut editor = crate::editor::tests::test_editor(Default::default());
        editor.page = page;
        editor.advanced = true;
        editor.sample = "ghbdtn".into();
        editor.rule.pattern = "ghbdtn".into();
        editor.review = Some((7, "hello".into()));
        settings.editor = Some(Box::new(editor));
        let output = frame(&ctx, &mut settings, size, scale, None);
        let title = visible_at(&output, heading, |r| r.height() >= 18.);
        assert!(!title.intersects(visible(&output, text::nav_system())));
        assert!(title.right() < visible(&output, text::reload()).left());
        visible(&output, text::save());
        // The confirmation names the draft being saved, even when the user
        // is moving to a different section in the same window.
        use crate::editor::{Destination, Discard};
        settings.editor.as_mut().unwrap().discard = Some(Discard::Navigate(Destination::System));
        frame(&ctx, &mut settings, size, scale, None);
        let dialog = frame(&ctx, &mut settings, size, scale, None);
        let prompt = visible(&dialog, &text::discard_confirm(heading));
        assert!(prompt.bottom() < visible(&dialog, text::stay()).top());
        frame(&ctx, &mut settings, size, scale, Some(Key::Escape));
        assert!(settings.editor.as_ref().unwrap().discard.is_none());
        frame(&ctx, &mut settings, size, scale, None);
    }
}

#[test]
fn correction_counter_uses_the_right_plural_forms() {
    isolated_language_test(
        "view::localization_tests::correction_counter_uses_the_right_plural_forms",
        || {
            Language::Russian.apply();
            for (count, noun) in [
                (0, "исправлений"),
                (1, "исправление"),
                (2, "исправления"),
                (4, "исправления"),
                (5, "исправлений"),
                (11, "исправлений"),
                (12, "исправлений"),
                (14, "исправлений"),
                (21, "исправление"),
                (22, "исправления"),
                (111, "исправлений"),
                (112, "исправлений"),
            ] {
                assert_eq!(
                    session_status(count, "EN"),
                    format!("EN   ·   {count} {noun} за сеанс")
                );
            }
            Language::English.apply();
            assert_eq!(session_status(1, "US"), "US   ·   1 fix this session");
            assert_eq!(session_status(21, "US"), "US   ·   21 fixes this session");
            Language::German.apply();
            assert_eq!(
                session_status(1, "US"),
                "US   ·   1 Korrektur in dieser Sitzung"
            );
            assert_eq!(
                session_status(11, "US"),
                "US   ·   11 Korrekturen in dieser Sitzung"
            );
        },
    );
}

#[test]
fn localized_window_and_keyboard_picker() {
    isolated_language_test(
        "view::localization_tests::localized_window_and_keyboard_picker",
        || {
            for &language in LANGUAGES {
                language.apply();
                let options = crate::window_options(egui::IconData::default(), true);
                #[cfg(target_os = "macos")]
                assert!(options.event_loop_builder.is_some());
                let window = options.viewport;
                assert_eq!(window.title.as_deref(), Some(text::settings_title()));
                assert_eq!(window.app_id.as_deref(), Some("io.github.kbd53.ui"));
                let sizes = [window.min_inner_size.unwrap(), window.inner_size.unwrap()];
                assert_eq!(sizes, [vec2(456., 410.), vec2(800., 640.)]);
                for size in
                    sizes
                        .into_iter()
                        .chain([vec2(516., 632.), vec2(699., 640.), vec2(700., 410.)])
                {
                    for scale in [1., 1.25, 1.5] {
                        println!("{language:?} at {size:?} and {scale} pixels per point");
                        check_window(language, size, scale);
                    }
                }
            }
        },
    );
}

#[test]
fn language_picker_accepts_pointer_press_and_release() {
    // A real click reads the input state. Keyboard and AccessKit activations
    // use a different egui path and cannot catch a nested input borrow.
    let ctx = Context::default();
    configure(&ctx);
    let mut app = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    app.state.saved.language = Language::English;
    let mut draw = |events| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 640.))),
                events,
                ..Default::default()
            },
            |ctx| app.page(ctx),
        )
    };
    let before = draw(vec![]);
    let mut click = |pos| {
        draw(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(vec![Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: Default::default(),
            }]);
        }
        draw(vec![])
    };
    let popup = click(visible(&before, "English").center());
    assert!(ctx.memory(|m| m.any_popup_open()));
    click(visible(&popup, "Deutsch").center());
    assert!(!ctx.memory(|m| m.any_popup_open()));
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Language(Language::German))
    ));
    assert!(requests.try_recv().is_err());
}

#[test]
fn short_words_can_be_changed_by_keyboard_without_turning_on_auto() {
    isolated_language_test(
        "view::localization_tests::short_words_can_be_changed_by_keyboard_without_turning_on_auto",
        || {
            for &language in LANGUAGES {
                language.apply();
                for layouts_changed in [false, true] {
                    check_short_words_keyboard(layouts_changed);
                }
            }
        },
    );
}

fn check_short_words_keyboard(layouts_changed: bool) {
    let ctx = Context::default();
    configure(&ctx);
    // Keep the Mac permissions panel and move through the controls quickly.
    // The layout warning adds a second source of scrolling on a small screen.
    let mut app = settings(&ctx);
    let status = app.state.status.as_mut().unwrap();
    status.auto = false;
    status.layouts_changed = layouts_changed;
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    let size = vec2(456., 410.);
    let mut draw = |key| frame(&ctx, &mut app, size, 1., key);
    draw(None);
    tab_to(&mut draw, text::short_words());
    draw(None);
    let focused = draw(None);
    visible(&focused, text::short_words());
    visible(&focused, text::short_words_hint());
    for _ in 0..20 {
        draw(None);
    }
    let settled = draw(None);
    visible(&settled, text::short_words());
    visible(&settled, text::short_words_hint());
    let toggle = ctx.memory(|m| m.focused()).unwrap();
    draw(Some(Key::Space));
    assert!(matches!(requests.try_recv(), Ok(Action::ShortWords(true))));
    draw(None); // While the worker is saving the preference.
    app.busy = false;
    app.state.status.as_mut().unwrap().short_words = Some(true);
    frame(&ctx, &mut app, size, 1., None);
    assert_eq!(ctx.memory(|m| m.focused()), Some(toggle));
    frame(&ctx, &mut app, size, 1., Some(Key::Enter));
    assert!(matches!(requests.try_recv(), Ok(Action::ShortWords(false))));
    assert!(requests.try_recv().is_err());
}

#[test]
fn short_words_is_read_only_when_unsupported_or_stopped() {
    use egui::accesskit::{Role, Toggled};

    let ctx = Context::default();
    configure(&ctx);
    ctx.enable_accesskit();
    let mut app = settings(&ctx);
    app.state.saved.short_words = true;
    app.state.status.as_mut().unwrap().short_words = None;
    for (checked, hint) in [
        (Toggled::False, text::service_upgrade_restart()),
        (Toggled::True, text::short_words_hint()),
    ] {
        let tree = frame(&ctx, &mut app, vec2(800., 640.), 1., None)
            .platform_output
            .accesskit_update
            .unwrap();
        let (_, toggle) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::CheckBox && node.label() == Some(text::short_words())
            })
            .unwrap();
        assert!(toggle.is_disabled());
        assert_eq!(toggle.toggled(), Some(checked));
        assert_eq!(toggle.description(), Some(hint));
        app.state.status = None;
    }
}

#[test]
fn narrow_keyboard_navigation_keeps_settings_visible_and_unchanged() {
    let ctx = Context::default();
    configure(&ctx);
    ctx.style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
    let mut app = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    let size = vec2(456., 410.);
    let focus = || ctx.memory(|m| m.focused()).expect("keyboard focus");
    let mut draw = |key| frame(&ctx, &mut app, size, 1., key);
    draw(None);
    tab_to(&mut draw, text::nav_system());
    draw(Some(Key::Enter));
    draw(None);
    let output = draw(Some(Key::Tab));
    assert!(output.platform_output.events.iter().any(|e| matches!(e,
        egui::output::OutputEvent::FocusGained(info) if info.label.as_deref() == Some(text::interface_language())
    )), "the scroll area should not take a Tab stop");
    let opener = focus();
    for (boundary, backwards) in [(Key::End, false), (Key::Home, true)] {
        frame(&ctx, &mut app, size, 1., Some(Key::Enter));
        frame(&ctx, &mut app, size, 1., None);
        frame(&ctx, &mut app, size, 1., Some(boundary));
        frame(&ctx, &mut app, size, 1., None);
        assert!(ctx.memory(|m| m.any_popup_open()));
        assert_ne!(focus(), opener);
        let modifiers = egui::Modifiers {
            shift: backwards,
            ..Default::default()
        };
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            modifiers,
            events: [true, false]
                .map(|pressed| Event::Key {
                    key: Key::Tab,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .into(),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| app.page(ctx));
        frame(&ctx, &mut app, size, 1., None);
        assert!(!ctx.memory(|m| m.any_popup_open()));
        assert_eq!(focus(), opener);
        assert!(requests.try_recv().is_err());
    }
    let mut editor = crate::editor::tests::test_editor(Default::default());
    editor.page = Page::Rules;
    editor.sample.clear();
    app.editor = Some(Box::new(editor));
    app.system_page = false;
    ctx.enable_accesskit();
    let mut draw = |key| frame(&ctx, &mut app, size, 1., key);
    draw(None);
    let tab_field = |draw: &mut dyn FnMut(Option<Key>) -> FullOutput, label: &str| {
        for _ in 0..24 {
            let tree = draw(Some(Key::Tab))
                .platform_output
                .accesskit_update
                .unwrap();
            if tree
                .nodes
                .iter()
                .any(|(id, n)| *id == tree.focus && n.label() == Some(label))
            {
                return;
            }
        }
        panic!("Unreachable field {label}");
    };
    tab_field(&mut draw, text::rule_input());
    let pattern = focus();
    draw(Some(Key::Enter));
    draw(None);
    assert_eq!(focus(), pattern);
    tab_field(&mut draw, text::preview_word());
    draw(None);
    visible(&draw(None), text::preview_word());
    assert!(requests.try_recv().is_err());
}

fn keyboard_paths(size: Vec2, ready: bool) {
    let ctx = Context::default();
    configure(&ctx);
    ctx.enable_accesskit();
    ctx.style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
    let mut app = if ready {
        ready_settings(&ctx)
    } else {
        settings(&ctx)
    };
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    let focused = || ctx.memory(|m| m.focused()).expect("keyboard focus");
    let mut draw = |key| frame(&ctx, &mut app, size, 1., key);
    draw(None);
    let word_label = format!("{} 2× {}", text::word_selection_fix(), text::left_shift());
    tab_to(&mut draw, &word_label);
    draw(None);
    let word = focused();
    draw(Some(Key::Enter));
    let popup = draw(None);
    assert!(ctx.memory(|m| m.any_popup_open()));
    assert_ne!(focused(), word);
    let chosen = format!("2× {}", text::left_shift());
    check_shortcut_menu(&popup, &chosen, size, ready);
    for (key, label) in [
        (Key::End, text::off()),
        (Key::ArrowLeft, text::off()),
        (Key::ArrowRight, text::off()),
        (Key::ArrowDown, key_name(Hotkey::Pause)),
        (Key::ArrowDown, &chosen),
        (Key::ArrowDown, text::off()),
        (Key::Home, key_name(Hotkey::Pause)),
        (Key::ArrowUp, text::off()),
    ] {
        draw(Some(key));
        let next = draw(None);
        if key == Key::End {
            check_shortcut_menu(&next, &chosen, size, ready);
        }
        let tree = next.platform_output.accesskit_update.unwrap();
        let (_, selected) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(selected.label(), Some(label), "after {key:?}");
    }
    draw(Some(Key::Escape));
    draw(None);
    assert_eq!(focused(), word);
    assert!(!ctx.memory(|m| m.any_popup_open()));

    // The safe default of each modal is keyboard accessible. Esc and the
    // default action should both return focus to the control that opened it.
    tab_to(&mut draw, &format!("{} F12", text::case_label()));
    draw(None);
    let case = focused();
    for key in [Key::Escape, Key::Enter] {
        draw(Some(Key::Space));
        draw(None);
        assert_ne!(focused(), case);
        assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
        draw(Some(key));
        draw(None);
        draw(None);
        assert!(ctx.memory(|m| m.top_modal_layer().is_none()));
        assert_eq!(focused(), case);
    }
    tab_to(&mut draw, text::nav_system());
    draw(Some(Key::Enter));
    draw(None);
    tab_to(&mut draw, text::stop_action());
    draw(None);
    let stop = focused();
    visible(&draw(None), text::stop_action());
    draw(Some(Key::Enter));
    draw(None);
    assert_ne!(focused(), stop);
    draw(Some(Key::Enter));
    draw(None);
    draw(None);
    assert_eq!(focused(), stop);
    assert!(requests.try_recv().is_err());

    tab_to(&mut draw, text::correction());
    draw(Some(Key::Enter));
    draw(None);
    tab_to(&mut draw, &word_label);
    draw(None);
    draw(Some(Key::Space));
    draw(None);
    draw(Some(Key::ArrowUp)); // F12 is already used for changing case.
    draw(Some(Key::Enter));
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Hotkey(Hotkey::Pause))
    ));
    assert!(requests.try_recv().is_err());
}

fn check_shortcut_menu(popup: &FullOutput, chosen: &str, size: Vec2, ready: bool) {
    use egui::accesskit::{Role, Toggled};
    let tree = popup.platform_output.accesskit_update.as_ref().unwrap();
    let node = |role, label: &str| {
        &tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .unwrap_or_else(|| panic!("Missing shortcut menu entry {label}"))
            .1
    };
    let item = node(Role::Button, chosen);
    assert_eq!(item.toggled(), Some(Toggled::True));
    let entry = item.bounds().unwrap();
    let text_bounds = visible(popup, chosen);
    assert!(f64::from(text_bounds.left()) > entry.x0);
    assert!(f64::from(text_bounds.right()) < entry.x1 - 20.);
    // The chosen key stays highlighted with a check mark even when the
    // keyboard focus has moved to a different option.
    let highlighted = |node: &egui::accesskit::Node| {
        let row = node.bounds().unwrap();
        let bounds = Rect::from_min_max(
            egui::pos2(row.x0 as f32, row.y0 as f32),
            egui::pos2(row.x1 as f32, row.y1 as f32),
        );
        assert!(popup
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Rect(r)
            if r.rect == bounds && r.fill != Color32::TRANSPARENT)));
        bounds
    };
    let bounds = highlighted(item);
    assert!(popup
        .shapes
        .iter()
        .any(|s| matches!(&s.shape, egui::Shape::Path(p)
        if p.points.len() == 3 && p.points.iter().all(|&point|
            bounds.contains(point) && point.x > text_bounds.right()))));
    let control = node(Role::ComboBox, text::word_selection_fix())
        .bounds()
        .unwrap();
    assert!((entry.x1 - control.x1).abs() < 12.);
    assert!(
        entry.width() < 240.,
        "a shortcut menu should not span the window"
    );
    // An arrow key can move focus without selecting, hovering or clicking.
    // The focused row still needs its own background next to the saved key.
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    highlighted(&focused.1);
    // A permissions panel can push the trigger down even in a tall window.
    // Check both ends of the menu independently of the selected row.
    let first = node(Role::Button, key_name(Hotkey::Pause))
        .bounds()
        .unwrap();
    let last = node(Role::Button, text::off()).bounds().unwrap();
    assert!(first.y0 >= 0. && last.y1 <= f64::from(size.y));
    assert!(first.y1 <= entry.y0 && entry.y1 <= last.y0);
    assert!(last.y1 < control.y0 || first.y0 > control.y1);
    if size.y == 640. {
        assert!(last.y1 < control.y0);
    } else if ready && size.y > 800. {
        assert!(first.y0 > control.y1);
    }
}

#[test]
fn keyboard_menus_and_safe_dialog_defaults() {
    isolated_language_test(
        "view::localization_tests::keyboard_menus_and_safe_dialog_defaults",
        || {
            for &language in LANGUAGES {
                language.apply();
                for size in [vec2(800., 640.), vec2(456., 410.), vec2(800., 840.)] {
                    println!("{language:?} at {size:?}");
                    keyboard_paths(size, true);
                    #[cfg(target_os = "macos")]
                    keyboard_paths(size, false);
                }
            }
        },
    );
}

fn check_accesskit(size: Vec2) {
    use egui::accesskit::{Action as A11yAction, ActionRequest, Role, Toggled};

    let ctx = Context::default();
    crate::view::configure(&ctx);
    // eframe normally enables this on a native assistive technology request.
    ctx.enable_accesskit();
    let mut app = ready_settings(&ctx);
    app.state.status.as_mut().unwrap().code = "us".into();
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    let output = frame(&ctx, &mut app, size, 1., None);
    if size == vec2(800., 640.) {
        // The extra typing option must leave the last shortcut in view.
        let auto = visible(&output, text::auto_boundary());
        let words = visible(&output, text::short_words_hint());
        let cycle = visible(&output, text::cycle_layouts());
        assert!(auto.bottom() < words.top() && words.bottom() < cycle.top());
        visible(&output, text::case_label());
    }
    let tree = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let control = |name, role| {
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(name))
            .unwrap_or_else(|| panic!("missing {name}"));
        assert!(node.supports_action(A11yAction::Focus));
        assert!(node.supports_action(A11yAction::Click));
        (*id, node)
    };
    for label in [
        text::pause(),
        text::layouts(),
        text::rules_pending(),
        text::apps(),
    ] {
        control(label, Role::Button);
    }
    let (target, automatic) = control(text::auto_correct(), Role::CheckBox);
    assert_eq!(automatic.toggled(), Some(Toggled::True));
    assert_eq!(automatic.description(), Some(text::auto_boundary()));
    let (_, short_words) = control(text::short_words(), Role::CheckBox);
    assert_eq!(short_words.toggled(), Some(Toggled::False));
    assert_eq!(short_words.description(), Some(text::short_words_hint()));
    let mut perform = |action| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events: vec![Event::AccessKitActionRequest(ActionRequest {
                action,
                target,
                data: None,
            })],
            ..Default::default()
        };
        ctx.run(input, |ctx| app.page(ctx))
            .platform_output
            .accesskit_update
            .unwrap()
    };
    assert_eq!(perform(A11yAction::Focus).focus, target);
    assert!(requests.try_recv().is_err());
    perform(A11yAction::Click);
    assert!(matches!(requests.try_recv(), Ok(Action::Auto)));
    assert!(requests.try_recv().is_err());
}

fn check_accesskit_fields(language: Language) {
    use egui::accesskit::{Action, Node, Role, Toggled, TreeUpdate};

    fn named<'a>(tree: &'a TreeUpdate, role: Role, name: &str) -> &'a Node {
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(name))
            .unwrap_or_else(|| panic!("Missing {role:?} named {name:?}"));
        assert!(node.supports_action(Action::Focus));
        node
    }

    let ctx = Context::default();
    crate::view::configure(&ctx);
    ctx.enable_accesskit();
    let draw = |app: &mut Settings| {
        let tree = frame(&ctx, app, vec2(800., 1100.), 1., None)
            .platform_output
            .accesskit_update
            .unwrap();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Window
                && node.label() == Some(text::settings_title())));
        for (_, node) in &tree.nodes {
            #[cfg(target_os = "linux")]
            if node.role() == Role::ComboBox {
                assert!(
                    node.value().is_some_and(|s| !s.is_empty()),
                    "{:?}",
                    node.label()
                );
                assert_eq!(node.description(), node.value(), "{:?}", node.label());
            }
            if matches!(
                node.role(),
                Role::TextInput | Role::ComboBox | Role::CheckBox
            ) {
                assert!(
                    node.label().is_some_and(|s| !s.is_empty()),
                    "{:?} has no name",
                    node.role()
                );
            }
        }
        tree
    };
    let mut app = settings(&ctx);
    app.state.saved.language = Language::System;
    app.sample = "тест".into();
    let tree = draw(&mut app);
    assert_eq!(
        named(&tree, Role::TextInput, text::sample_title()).value(),
        Some("тест")
    );
    let auto = text::language_short_auto(language.native_name());
    assert_eq!(
        named(&tree, Role::ComboBox, text::ui_language()).value(),
        Some(auto.as_str())
    );
    app.system_page = true;
    app.state.saved.language = language;
    let tree = draw(&mut app);
    assert_eq!(
        named(&tree, Role::ComboBox, text::ui_language()).value(),
        Some(language.native_name())
    );

    app.system_page = false;
    let mut editor = crate::editor::tests::test_editor(Default::default());
    editor.cfg.rules.entries.push(kbd53_config::Rule {
        enabled: false,
        ..kbd53_config::Rule::keep("example".into())
    });
    editor.rule.pattern = "ghb".into();
    editor.rule.prefix = true;
    editor.rule.target = Some("ru".into());
    editor.sample = "ghbdtn".into();
    app.editor = Some(Box::new(editor));
    let tree = draw(&mut app);
    let target = text::rule_target(text::layout_russian());
    for (role, name, value) in [
        (Role::ComboBox, text::rule_match(), text::rule_prefix()),
        (Role::ComboBox, text::rule_action(), target.as_str()),
        (Role::TextInput, text::rule_input(), "ghb"),
        (Role::ComboBox, text::source(), text::layout_english()),
        (Role::TextInput, text::preview_word(), "ghbdtn"),
    ] {
        assert_eq!(named(&tree, role, name).value(), Some(value), "{name}");
    }
    let rule = format!("{} · example", text::rule_exact());
    assert_eq!(
        named(&tree, Role::CheckBox, &rule).toggled(),
        Some(Toggled::False)
    );

    let editor = app.editor.as_mut().unwrap();
    editor.page = Page::Layouts;
    editor.advanced = true;
    let tree = draw(&mut app);
    let manual = format!("{} · {}", text::pair_manual(), text::layout_english());
    assert_eq!(
        named(&tree, Role::CheckBox, &manual).toggled(),
        Some(Toggled::True)
    );

    let editor = app.editor.as_mut().unwrap();
    editor.page = Page::Apps;
    editor.pick("org.example.Writer".into());
    let tree = draw(&mut app);
    let mode = format!("{} · org.example.Writer", text::app_explanation());
    assert_eq!(
        named(&tree, Role::ComboBox, &mode).value(),
        Some(text::mode_manual())
    );
}

#[test]
fn closing_an_app_draft_cancels_the_picker_and_ignores_late_results() {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    let mut editor = crate::editor::tests::test_editor(Default::default());
    editor.page = Page::Apps;
    editor.cfg.apps.remember_layout = true;
    app.editor = Some(Box::new(editor));
    app.state.picking = true;
    app.handle_close(&ctx);
    let size = vec2(800., 640.);
    frame(&ctx, &mut app, size, 1., None);
    assert!(matches!(requests.try_recv(), Ok(Action::Pick(false))));
    assert!(!app.state.picking);
    let editor = app.editor.as_mut().unwrap();
    editor.pick("org.example.TooLate".into());
    assert!(editor.picked.is_none());
    assert!(editor.cfg.apps.manual_only.is_empty());
    assert!(editor.discard.is_some());
    frame(&ctx, &mut app, size, 1., None);
    frame(&ctx, &mut app, size, 1., Some(Key::Escape));
    let editor = app.editor.as_ref().unwrap();
    assert!(editor.discard.is_none() && editor.cfg.apps.remember_layout);
    assert!(requests.try_recv().is_err());
}

#[test]
fn pending_destination_requires_a_successful_save() {
    use crate::editor::{Discard, Event as EditorEvent};
    #[cfg(target_os = "linux")]
    let next = Discard::Navigate(crate::editor::Destination::Editor(Page::Layouts));
    #[cfg(target_os = "macos")]
    let next = Discard::Quit;

    let ctx = Context::default();
    configure(&ctx);
    let mut app = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    let (reports, updates) = std::sync::mpsc::channel();
    app.client = crate::control::Client { actions, updates };
    let mut editor = crate::editor::tests::test_editor(Default::default());
    assert!(editor.confirm_leave(next));
    editor.rule.pattern = "ghbdtn".into();
    assert!(!editor.confirm_leave(next));
    app.editor = Some(Box::new(editor));
    let size = vec2(800., 640.);
    for key in [None, None, Some(Key::Escape)] {
        frame(&ctx, &mut app, size, 1., key);
    }
    let editor = app.editor.as_mut().unwrap();
    assert_eq!(editor.discard, None);
    assert!(editor.dirty());
    assert!(!editor.confirm_leave(next));
    assert!(requests.try_recv().is_err());
    for success in [false, true] {
        let change = app.editor.as_ref().unwrap().save();
        app.send(Action::Save(change));
        assert!(matches!(requests.try_recv(), Ok(Action::Save(_))));
        reports
            .send(crate::control::Update {
                state: app.state.clone(),
                message: (!success).then(|| "Write failed".into()),
                completed: true,
                event: success.then_some(EditorEvent::Saved),
            })
            .unwrap();
        app.receive_updates(&ctx);
        if !success {
            assert!(requests.try_recv().is_err());
            assert_eq!(app.message.take().as_deref(), Some("Write failed"));
            let editor = app.editor.as_ref().unwrap();
            assert_eq!(editor.discard, Some(next));
            assert_eq!(editor.rule.pattern, "ghbdtn");
        }
    }
    assert!(app.editor.is_none());
    #[cfg(target_os = "linux")]
    assert!(matches!(
        requests.try_recv(),
        Ok(Action::Open(Page::Layouts))
    ));
    #[cfg(target_os = "macos")]
    assert!(matches!(requests.try_recv(), Ok(Action::Quit)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn save_and_reload_buttons_include_edits_from_the_same_frame() {
    use egui::accesskit::{Action as Request, ActionRequest};

    for (button, initial, edit) in [
        (text::save(), "ghbdt", "n"),
        (text::save(), "ghbdt", " n"),
        (text::reload(), "", "n"),
    ] {
        let ctx = Context::default();
        configure(&ctx);
        ctx.enable_accesskit();
        let mut app = settings(&ctx);
        let (actions, requests) = std::sync::mpsc::channel();
        app.client.actions = actions;
        let mut editor = crate::editor::tests::test_editor(Default::default());
        editor.rule.pattern = initial.into();
        app.editor = Some(Box::new(editor));
        let size = vec2(800., 840.);
        let tree = frame(&ctx, &mut app, size, 1., None)
            .platform_output
            .accesskit_update
            .unwrap();
        let request = |label, action| {
            let (target, _) = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap_or_else(|| panic!("missing {label}"));
            Event::AccessKitActionRequest(ActionRequest {
                action,
                target: *target,
                data: None,
            })
        };
        let mut draw = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.page(ctx));
        };
        draw(vec![request(text::rule_input(), Request::Focus)]);
        draw(vec![
            Event::Text(edit.into()),
            request(button, Request::Click),
        ]);
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.rule.pattern, format!("{initial}{edit}"));
        if button == text::reload() {
            assert_eq!(editor.discard, Some(crate::editor::Discard::Reload));
        } else if edit == "n" {
            let Action::Save(change) = requests.try_recv().unwrap() else {
                panic!("expected save");
            };
            let crate::editor::Save::Rules(_, rules) = *change else {
                panic!("expected rules");
            };
            assert_eq!(rules.entries[0].pattern, "ghbdtn");
        }
        assert!(requests.try_recv().is_err());
    }
}

#[test]
fn save_shortcut_obeys_validation_and_dialogs() {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = settings(&ctx);
    let (actions, requests) = std::sync::mpsc::channel();
    app.client.actions = actions;
    app.editor = Some(Box::new(crate::editor::tests::test_editor(
        Default::default(),
    )));
    let save = |app: &mut Settings| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 640.))),
            events: vec![Event::Key {
                key: Key::S,
                physical_key: Some(Key::S),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.page(ctx));
    };
    save(&mut app);
    app.editor.as_mut().unwrap().rule.pattern = "two words".into();
    save(&mut app);
    app.editor.as_mut().unwrap().rule.pattern = "ghbdtn".into();
    app.handle_close(&ctx);
    save(&mut app);
    assert!(requests.try_recv().is_err());
    for key in [None, Some(Key::Escape), None, None] {
        frame(&ctx, &mut app, vec2(800., 640.), 1., key);
    }
    save(&mut app);
    let Action::Save(change) = requests.try_recv().unwrap() else {
        panic!("expected save")
    };
    let crate::editor::Save::Rules(original, draft) = *change else {
        panic!("expected rules")
    };
    assert!(original.entries.is_empty());
    assert_eq!(draft.entries.len(), 1);
    assert_eq!(draft.entries[0].pattern, "ghbdtn");
    assert!(requests.try_recv().is_err());
}

#[test]
fn open_layouts_page_updates_active_badge_and_list_without_clicks() {
    let ctx = Context::default();
    configure(&ctx);
    let (actions, _requests) = std::sync::mpsc::channel();
    let (reports, updates) = std::sync::mpsc::channel();
    let mut app = ready_settings(&ctx);
    app.client = crate::Client { actions, updates };

    let mut editor = crate::editor::tests::test_editor(Default::default());
    editor.page = Page::Layouts;
    let us = editor.registry.layouts[0].clone();
    let de = kbd53_core::Layout {
        id: kbd53_core::LayoutId(2),
        code: "de".into(),
        language: "de".into(),
        display_name: "de".into(),
        map: us.map.clone(),
    };
    editor.set_active(Some(us.id));
    editor.sample = "custom".into();
    editor.sample_changed(true);
    editor.cfg.layouts.manual = vec!["us".into(), "ru".into()];
    assert!(!editor.confirm_leave(crate::editor::Discard::Close));

    let base_state = app.state.clone();
    let send = |layout: &str, event| {
        let mut state = base_state.clone();
        state.status = Status::parse(&format!(
            "OK paused=false layout={layout} app=None events=1 auto=true corrections=0 hotkey=DoubleShift panel=true"
        ));
        reports
            .send(crate::control::Update {
                state,
                message: None,
                completed: false,
                event,
            })
            .unwrap();
    };
    let text_rect = |out: &FullOutput, needle: &str| {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == needle => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text {needle:?}"))
    };
    let render = |app: &mut Settings| {
        app.receive_updates(&ctx);
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 640.))),
                ..Default::default()
            },
            |ctx| app.page(ctx),
        )
    };
    let snapshot = |registry: crate::editor::Registry| {
        let sources =
            kbd53_app::sources::describe(&registry.layouts, registry.current, &Default::default());
        crate::editor::Event::Layouts(Box::new(crate::editor::LayoutSnapshot {
            registry,
            sources,
            dictionaries: None,
        }))
    };

    send(
        r#"Some("us")"#,
        Some(crate::editor::Event::Open(Box::new(editor))),
    );
    let out = render(&mut app);
    assert!(
        (text_rect(&out, text::layout_active()).center().y
            - text_rect(&out, text::layout_english()).center().y)
            .abs()
            < 12.
    );

    // Switching OS keyboard updates the badge with no clicks or focus.
    send(r#"Some("ru")"#, None);
    let out = render(&mut app);
    assert!(
        (text_rect(&out, text::layout_active()).center().y
            - text_rect(&out, text::layout_russian()).center().y)
            .abs()
            < 12.
    );

    // Enabled-list change preserves draft, typed sample and discard modal.
    send(
        r#"Some("us")"#,
        Some(snapshot(crate::editor::Registry::for_test(
            vec![us.clone(), de],
            Some(us.id),
        ))),
    );
    let out = render(&mut app);
    text_rect(&out, text::layout_german());
    text_rect(&out, &text::pair_missing("ru"));
    assert_eq!(app.editor.as_ref().unwrap().sample, "custom");
    assert_eq!(
        app.editor.as_ref().unwrap().discard,
        Some(crate::editor::Discard::Close)
    );

    // Unknown/IME clears the badge; OS read error renders verbatim.
    send("None", None);
    let out = render(&mut app);
    text_rect(&out, text::source_unavailable());
    send(
        "None",
        Some(snapshot(crate::editor::Registry::unavailable(
            "test",
            "TIS denied".into(),
        ))),
    );
    text_rect(&render(&mut app), "TIS denied");
}

#[test]
fn accesskit_settings_tree_and_action() {
    isolated_language_test(
        "view::localization_tests::accesskit_settings_tree_and_action",
        || {
            for &language in LANGUAGES {
                language.apply();
                check_accesskit_fields(language);
                for size in [vec2(456., 410.), vec2(800., 640.)] {
                    check_accesskit(size);
                }
            }
        },
    );
}
