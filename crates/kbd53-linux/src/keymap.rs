//! Translate GNOME XKB source identifiers to maps of physical typing keys.

use std::ffi::CString;

use kbd53_core::layout::LayoutMap;
use kbd53_platform::error::PlatformError;

use crate::xkb;

/// Compile a single XKB layout, optionally with a variant such as `ru+mac`.
///
/// # Errors
/// Returns an error if the requested layout cannot be compiled. Substituting
/// the base layout would make the daemon replay different physical keys.
pub fn build_for_code(code: &str) -> Result<LayoutMap, PlatformError> {
    let (layout, variant) = code
        .split_once('+')
        .map_or((code, None), |(layout, variant)| (layout, Some(variant)));
    let layout = component(layout)?;
    let variant = variant.map(component).transpose()?;
    xkb::compile(&layout, variant.as_deref()).ok_or_else(|| {
        PlatformError::Unavailable(format!(
            "libxkbcommon could not compile {code:?}; check the installed XKB layouts"
        ))
    })
}

// RMLVO accepts multiple layouts separated by commas and XKB include
// expressions. Each input source here must describe exactly one group.
fn component(value: &str) -> Result<CString, PlatformError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(PlatformError::Malformed(format!(
            "invalid XKB name {value:?}"
        )));
    }
    CString::new(value).map_err(|e| PlatformError::Malformed(e.to_string()))
}
