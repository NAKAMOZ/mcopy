//! Separate conflict-resolution prompt window.
//!
//! Opened on demand from the progress window's `Application` loop whenever a
//! paste hits an existing file under `ConflictPolicy::Ask`. Closing the window
//! without choosing defaults safely to `Skip` so no file is overwritten
//! silently.

use crate::copy::{ConflictAction, ConflictDecision, ConflictRequest};
use crate::i18n::format_timestamp;
use crate::ui::progress::format_bytes;
use crate::ui::shutdown;
use crate::ui::theme::{ButtonTone, Palette};
use crate::ui::widgets::{action_button, drag_region, logo_mark};
use gpui::*;
use tokio::sync::oneshot;

const CONFLICT_WIDTH: f32 = 540.0;
const CONFLICT_HEIGHT: f32 = 274.0;
const SIDE_PADDING: f32 = 20.0;

pub(crate) struct ConflictWindow {
    request_info: crate::copy::ConflictInfo,
    responder: Option<oneshot::Sender<ConflictDecision>>,
    apply_to_all: bool,
    appearance_observer: Option<Subscription>,
    _closed: oneshot::Sender<()>,
}

impl ConflictWindow {
    fn new(request: ConflictRequest, closed: oneshot::Sender<()>) -> Self {
        Self {
            _closed: closed,
            request_info: request.info,
            responder: Some(request.responder),
            apply_to_all: false,
            appearance_observer: None,
        }
    }

    fn ensure_appearance_observer(&mut self, window: &mut Window) {
        if self.appearance_observer.is_some() {
            return;
        }
        self.appearance_observer = Some(
            window.observe_window_appearance(|window, _| window.refresh()),
        );
    }

    fn respond(&mut self, action: ConflictAction, window: &mut Window) {
        if let Some(tx) = self.responder.take() {
            let _ = tx.send(ConflictDecision {
                action,
                apply_to_all: self.apply_to_all,
            });
        }
        shutdown::close(window);
    }
}

impl Drop for ConflictWindow {
    fn drop(&mut self) {
        // Closing the dialog without clicking a button must unblock the
        // waiting copy worker with a non-destructive Skip.
        if let Some(tx) = self.responder.take() {
            let _ = tx.send(ConflictDecision {
                action: ConflictAction::Skip,
                apply_to_all: false,
            });
        }
    }
}

impl Render for ConflictWindow {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_appearance_observer(window);
        let palette = Palette::for_appearance(window.appearance());

        let file_name = self
            .request_info
            .dst
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.request_info.dst.display().to_string());
        let conflict = if self.request_info.type_mismatch {
            crate::i18n::t("File and folder conflict")
        } else {
            crate::i18n::t("File already exists")
        };
        let source = crate::tf!(
            "Source · {}",
            "Kaynak · {}",
            self.request_info.src.display()
        );
        let destination = crate::tf!(
            "Destination · {}",
            "Hedef · {}",
            self.request_info.dst.display()
        );

        let src_line = crate::tf!(
            "Source   {} · {}",
            "Kaynak   {} · {}",
            format_bytes(self.request_info.src_size),
            format_timestamp(self.request_info.src_modified)
        );
        let dst_line = crate::tf!(
            "Existing   {} · {}",
            "Mevcut   {} · {}",
            format_bytes(self.request_info.dst_size),
            format_timestamp(self.request_info.dst_modified)
        );

        let toggle_all =
            cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                this.apply_to_all = !this.apply_to_all;
                cx.notify();
            });
        let on_skip =
            cx.listener(|this: &mut Self, _: &ClickEvent, window, _| {
                this.respond(ConflictAction::Skip, window);
            });
        let on_rename =
            cx.listener(|this: &mut Self, _: &ClickEvent, window, _| {
                this.respond(ConflictAction::Rename, window);
            });
        let on_replace =
            cx.listener(|this: &mut Self, _: &ClickEvent, window, _| {
                this.respond(ConflictAction::Overwrite, window);
            });

        let check_bg = if self.apply_to_all {
            palette.success_fill
        } else {
            palette.card_bg
        };
        let check_border = if self.apply_to_all {
            palette.success_fill
        } else {
            palette.subtle_border
        };

        div()
            .w(px(CONFLICT_WIDTH))
            .h(px(CONFLICT_HEIGHT))
            .bg(rgb(palette.card_bg))
            .rounded(px(12.))
            .font_family("Inter")
            .px(px(SIDE_PADDING))
            .py(px(18.))
            .flex()
            .flex_col()
            .justify_between()
            .child(drag_region(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(logo_mark(18., 27., palette.logo_ink))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .truncate()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(palette.title_text))
                                            .child(format!(
                                                "{conflict} · {file_name}"
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id("conflict-paths")
                                            .overflow_scroll()
                                            .h(px(40.))
                                            .text_xs()
                                            .text_color(rgb(palette.muted_text))
                                            .children(
                                                [source, destination].map(
                                                    |line| {
                                                        div()
                                                            .whitespace_nowrap()
                                                            .child(line)
                                                    },
                                                ),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(rgb(palette.subtle_border))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(palette.title_text))
                                    .child(src_line),
                            )
                            .child(
                                div()
                                    .text_color(rgb(palette.muted_text))
                                    .child(dst_line),
                            ),
                    ),
            ))
            .child(
                div()
                    .id("apply-all-conflicts")
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(toggle_all)
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(14.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(rgb(check_border))
                            .bg(rgb(check_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(palette.on_fill_text))
                            .child(if self.apply_to_all { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted_text))
                            .child(crate::i18n::t(
                                "Apply to all remaining conflicts",
                            )),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(action_button(
                        "conflict-skip",
                        "Skip",
                        ButtonTone::Outline,
                        false,
                        &palette,
                        on_skip,
                    ))
                    .child(action_button(
                        "conflict-rename",
                        "Keep Both",
                        ButtonTone::Outline,
                        false,
                        &palette,
                        on_rename,
                    ))
                    .child(action_button(
                        "conflict-replace",
                        "Replace",
                        ButtonTone::Primary,
                        self.request_info.type_mismatch,
                        &palette,
                        on_replace,
                    )),
            )
    }
}

pub(crate) fn conflict_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(crate::i18n::t("mcopy - File Conflict").into()),
            appears_transparent: true,
            ..Default::default()
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_resizable: false,
        is_minimizable: true,
        app_id: Some(crate::APP_ID.to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

pub(crate) async fn open_conflict_window(
    request: ConflictRequest,
    cx: &AsyncApp,
) -> anyhow::Result<(WindowHandle<ConflictWindow>, oneshot::Receiver<()>)> {
    let (tx, closed) = oneshot::channel();
    let handle = super::open_window(
        cx,
        size(px(CONFLICT_WIDTH), px(CONFLICT_HEIGHT)),
        conflict_window_options,
        ConflictWindow::new(request, tx),
    )
    .await?;
    Ok((handle, closed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::time::UNIX_EPOCH;

    #[test]
    fn conflict_window_is_normal_and_titled() {
        let opts = conflict_window_options(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(CONFLICT_WIDTH), px(CONFLICT_HEIGHT)),
        });
        assert_eq!(opts.kind, WindowKind::Normal);
        assert!(opts.is_minimizable);
        assert_eq!(opts.app_id.as_deref(), Some(crate::APP_ID));
        assert_eq!(
            opts.titlebar
                .and_then(|t| t.title)
                .map(|s| s.to_string())
                .as_deref(),
            Some("mcopy - File Conflict")
        );
    }

    #[test]
    fn timestamp_formatting_converts_epoch_to_utc_calendar() {
        assert_eq!(format_timestamp(Some(UNIX_EPOCH)), "1970-01-01 00:00 UTC");
        // 2023-11-14 22:13:20 UTC
        let sample = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        assert_eq!(format_timestamp(Some(sample)), "2023-11-14 22:13 UTC");
        assert_eq!(format_timestamp(None), "unknown time");
    }
}
