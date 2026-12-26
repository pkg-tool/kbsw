use super::*;

#[test]
fn selection_no_keyboard_can_type_is_not_reported_as_a_layout_exclusion() {
    let mut h = typing_with_german();
    h.state.cfg.layouts.manual = vec!["us".into(), "de".into()];
    h.state.window = Box::new(Selected::new("ghб"));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert!(h.state.hint.is_none());
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn selected_word_skips_the_unchecked_intermediate_layout_even_without_cycling() {
    let mut h = typing_with_german();
    h.state.cfg.general.cycle_word = false;
    h.state.cfg.layouts.manual = vec!["us".into(), "ru+mac".into()];
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Text("привет".into())]);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
}

#[test]
fn selected_y_needs_an_unambiguous_source_and_prefers_the_active_keyboard() {
    let mut h = typing_with_german();
    let german = LayoutId(8);
    *h.active.lock().unwrap() = RU;
    h.type_keys(&GHBDTN);
    h.state.window = Box::new(Selected::new("Y"));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.hint.unwrap().1, "ambiguous");
    assert!(!h.state.has_history());
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());

    for (active, target, letter) in [(US, german, "Z"), (german, RU, "Я")] {
        *h.active.lock().unwrap() = active;
        h.state.window = Box::new(Selected::new("Y"));
        highlight(&mut h);
        h.type_keys(&[PAUSE]);
        assert!(h.state.hint.is_none());
        assert_eq!(h.state.current_layout, target);
        assert_eq!(h.calls.lock().unwrap().last(), Some(&Text(letter.into())));
    }
}

#[test]
fn excluded_selection_source_is_explained_even_when_another_keyboard_is_active() {
    for active in [US, RU] {
        let mut h = typing_with_german();
        h.state.cfg.layouts.manual = vec!["us".into(), "de".into()];
        *h.active.lock().unwrap() = active;
        h.state.window = Box::new(Selected::new("руддщ"));
        highlight(&mut h);
        h.type_keys(&[PAUSE]);
        assert_eq!(h.state.hint.unwrap().1, "excluded");
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
    }
}
