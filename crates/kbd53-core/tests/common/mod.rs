//! Deterministic US and Russian Mac typing fixtures.

use kbd53_core::{Layout, LayoutId, LayoutMap, ReplacementUnit};

pub const US: LayoutId = LayoutId(0);
pub const RU: LayoutId = LayoutId(1);

pub fn layouts() -> [Layout; 2] {
    let mut en = LayoutMap::new();
    let mut ru = LayoutMap::new();
    for (first, us, mac, us_shift, mac_shift) in [
        (
            2,
            "1234567890-=",
            "1234567890-=",
            "!@#$%^&*()_+",
            "!\"№%:,.;()_+",
        ),
        (
            16,
            "qwertyuiop[]",
            "йцукенгшщзхъ",
            "QWERTYUIOP{}",
            "ЙЦУКЕНГШЩЗХЪ",
        ),
        (
            30,
            "asdfghjkl;'",
            "фывапролджэ",
            "ASDFGHJKL:\"",
            "ФЫВАПРОЛДЖЭ",
        ),
        (43, "\\", "ё", "|", "Ё"),
        (44, "zxcvbnm,./", "ячсмитьбю/", "ZXCVBNM<>?", "ЯЧСМИТЬБЮ?"),
        (57, " ", " ", " ", " "),
    ] {
        let us_keys = us.chars().zip(us_shift.chars());
        let mac_keys = mac.chars().zip(mac_shift.chars());
        for (code, ((a, b), (c, d))) in (first..).zip(us_keys.zip(mac_keys)) {
            en.insert(code, a, b);
            ru.insert(code, c, d);
        }
    }
    [
        Layout {
            id: US,
            code: "us".into(),
            language: "en".into(),
            display_name: "US".into(),
            map: en,
        },
        Layout {
            id: RU,
            code: "ru+mac".into(),
            language: "ru".into(),
            display_name: "RU".into(),
            map: ru,
        },
    ]
}

pub fn units(layout: &Layout, text: &str) -> Vec<ReplacementUnit> {
    text.chars()
        .map(|ch| {
            let (code, shift) = layout.map.encode(ch).expect("fixture must map key");
            ReplacementUnit::new(code, shift, ch)
        })
        .collect()
}
