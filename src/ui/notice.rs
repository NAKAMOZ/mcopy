//! A one-message window.
//!
//! mcopy's paste command is almost always launched from a file manager, which
//! attaches no console — and on Windows the binary is linked with
//! `windows_subsystem = "windows"`, so there is not even a stream to write to.
//! Version 0.2 responded to "nothing to paste" and to unreadable sources by
//! returning `Ok(())`, which the user experienced as the menu item doing
//! literally nothing.
//!
//! This window is the smallest thing that turns those silent exits into an
//! explanation.

use crate::profile::{Operation, Profile, Settings};
use crate::ui::shutdown;
use crate::ui::theme::{ButtonTone, Palette};
use crate::ui::widgets::{action_button, logo_mark};
use crate::{
    CopyController,
    copy::recovery::{Action, Recovery},
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::sync::Arc;

const NOTICE_WIDTH: f32 = 460.0;
const NOTICE_HEIGHT: f32 = 198.0;
const SIDE_PADDING: f32 = 20.0;

struct NoticeWindow {
    title: SharedString,
    message: SharedString,
    appearance_observer: Option<Subscription>,
    job: Option<Arc<Recovery>>,
    runtime: Option<tokio::runtime::Handle>,
    active: Option<CopyController>,
    settings: Settings,
    history: Option<bool>,
}

impl NoticeWindow {
    fn recover(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(job) = self.job.take() else { return };
        let control = CopyController::new();
        let settings = self.settings;
        let history = self.history;
        control.set_speed_limit(settings.limit);
        self.active = Some(control.clone());
        self.message =
            crate::i18n::t("Checking files and applying your choice…").into();
        cx.notify();
        let task = self.runtime.as_ref().unwrap().spawn(async move {
            let start = std::time::Instant::now();
            let result = job.recover(action, &control, None).await;
            if settings.history
                && !matches!(action, Action::Discard)
                && let Ok(profile) = Profile::current()
            {
                profile.record(
                    history,
                    Operation::Recovery,
                    start,
                    result.is_ok(),
                );
            }
            result
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                view.active = None;
                view.message = match result {
                    Ok(Ok(())) => match action {
                        Action::Discard => {
                            crate::i18n::t("Partial copy discarded.")
                        },
                        _ => crate::i18n::t("Copy completed."),
                    }
                    .into(),
                    Ok(Err(e)) => e.to_string().into(),
                    Err(e) => e.to_string().into(),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn ensure_appearance_observer(&mut self, window: &mut Window) {
        if self.appearance_observer.is_some() {
            return;
        }
        self.appearance_observer = Some(
            window.observe_window_appearance(|window, _| window.refresh()),
        );
    }
}

impl Render for NoticeWindow {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_appearance_observer(window);
        let palette = Palette::for_appearance(window.appearance());

        let dismiss = cx.listener(|_, _: &ClickEvent, window, _| {
            shutdown::close(window);
        });

        let height = if self.runtime.is_some() {
            244.
        } else {
            NOTICE_HEIGHT
        };
        let actions = if self.job.is_some() {
            div().flex().gap_2().children(
                [
                    ("discard", "Discard", Action::Discard),
                    ("restart", "Restart", Action::Restart),
                    ("resume", "Resume", Action::Resume),
                ]
                .map(|(id, label, action)| {
                    action_button(
                        id,
                        label,
                        if matches!(action, Action::Resume) {
                            ButtonTone::Primary
                        } else {
                            ButtonTone::Outline
                        },
                        false,
                        &palette,
                        cx.listener(move |view, _: &ClickEvent, _, cx| {
                            view.recover(action, cx)
                        }),
                    )
                }),
            )
        } else if let Some(control) = self.active.clone() {
            div().child(action_button(
                "cancel",
                "Cancel",
                ButtonTone::Outline,
                false,
                &palette,
                move |_, _, _| control.cancel(),
            ))
        } else {
            div().child(action_button(
                "dismiss-notice",
                "OK",
                ButtonTone::Primary,
                false,
                &palette,
                dismiss,
            ))
        };
        div()
            .relative()
            .w(px(NOTICE_WIDTH))
            .h(px(height))
            .bg(rgb(palette.card_bg))
            .rounded(px(12.))
            .font_family(crate::ui::assets::font_family())
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w_full()
                    .h(px(height - 52.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .absolute()
                    .left(px(SIDE_PADDING))
                    .top(px(SIDE_PADDING))
                    .child(logo_mark(18., 27., palette.logo_ink)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(SIDE_PADDING + 30.))
                    .top(px(SIDE_PADDING + 4.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(palette.title_text))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(SIDE_PADDING))
                    .top(px(64.))
                    .w(px(NOTICE_WIDTH - SIDE_PADDING * 2.))
                    .when(crate::ui::assets::right_to_left(), |text| {
                        text.text_right()
                    })
                    .id("notice-text")
                    .h(px(height - 126.))
                    .overflow_scroll()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(palette.muted_text))
                    .child(self.message.clone()),
            )
            .child(
                div()
                    .absolute()
                    .right(px(SIDE_PADDING))
                    .bottom(px(SIDE_PADDING))
                    .child(actions),
            )
    }
}

pub(crate) fn notice_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("mcopy".into()),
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

/// Show `message` and block until the user dismisses it.
pub fn show_notice_window(title: &str, message: &str) {
    show(title, message, None, Settings::default(), None)
}

pub fn show_recovery(job: Recovery) -> anyhow::Result<()> {
    let settings = Profile::current().map(|p| p.load()).unwrap_or_default();
    show_recovery_with_settings(job, settings, None)
}

pub fn show_recovery_with_settings(
    job: Recovery,
    settings: Settings,
    history: Option<bool>,
) -> anyhow::Result<()> {
    let message = job.description()?;
    show(
        crate::i18n::t("Interrupted copy"),
        &message,
        Some(Arc::new(job)),
        settings,
        history,
    );
    Ok(())
}

fn show(
    title: &str,
    message: &str,
    job: Option<Arc<Recovery>>,
    settings: Settings,
    history: Option<bool>,
) {
    let runtime = job.as_ref().map(|_| tokio::runtime::Handle::current());
    let height = if job.is_some() { 244. } else { NOTICE_HEIGHT };
    let title: SharedString = title.to_string().into();
    let message: SharedString = message.to_string().into();

    super::run_app(async move |cx| {
        super::open_window(
            cx,
            size(px(NOTICE_WIDTH), px(height)),
            notice_window_options,
            NoticeWindow {
                title,
                message,
                appearance_observer: None,
                job,
                runtime,
                active: None,
                settings,
                history,
            },
        )
        .await?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    // `use gpui::*` above pulls in gpui's own `test` attribute macro, which
    // would shadow the built-in one and expand recursively.
    use core::prelude::v1::test;

    #[test]
    fn the_notice_is_reachable_from_the_taskbar() {
        let options = notice_window_options(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(NOTICE_WIDTH), px(NOTICE_HEIGHT)),
        });

        assert_eq!(options.kind, WindowKind::Normal);
        assert!(options.is_minimizable);
    }
}
