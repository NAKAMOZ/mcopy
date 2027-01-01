use gpui::App;
use std::borrow::Cow;

/// Let the platform choose fonts for scripts outside the bundled Inter faces.
pub(super) fn font_family() -> &'static str {
    use crate::i18n::Language::*;
    match crate::i18n::current() {
        Zh | ZhTw | Ja | Ko | Ar | Hi | Bn | Th | Ur => ".SystemUIFont",
        _ => "Inter",
    }
}

pub(super) fn right_to_left() -> bool {
    use crate::i18n::Language::*;
    matches!(crate::i18n::current(), Ar | Ur)
}

/// The bundled Inter faces, embedded at compile time.
const INTER_FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../assets/fonts/Inter-Bold.ttf"),
];

/// Register the bundled Inter faces with the text system.
///
/// Best-effort: a font that fails to load just falls back to the system font,
/// which is no worse than today's behavior, so we don't abort window startup.
pub(crate) fn register_fonts(cx: &App) {
    let fonts = INTER_FONTS.iter().map(|b| Cow::Borrowed(*b)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        // stderr is usually unreachable here (no console under
        // `windows_subsystem = "windows"`, discarded by the shell
        // integrations), so the log is what actually preserves this.
        crate::log_warn!("failed to load the bundled Inter font: {err}");
    }
}
