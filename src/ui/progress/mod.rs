mod speed;
mod state;

use speed::SpeedPanel;
pub use state::CopyProgress;
use state::CopyProgressSnapshot;
pub(crate) use state::format_bytes;

use crate::CopyController;
use crate::clipboard::QueueMove;
use crate::copy::ConflictReceiver;
use crate::i18n::t;
use crate::ui::conflict::open_conflict_window;
use crate::ui::shutdown::{self, ShutdownRequest};
use crate::ui::theme::{ButtonTone, Palette, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::ui::widgets::{
    action_button, brand_mark, controls_row, counter_display, drag_region,
    file_name_row, header_row, message_banner, progress_bar, status_text,
    surface_card,
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::time::Duration;

pub struct ProgressWindow {
    progress: CopyProgress,
    controller: CopyController,
    speed_panel: SpeedPanel,
    shutdown: ShutdownRequest,
    refresh_loop_started: bool,
    close_guard_registered: bool,
    appearance_observer: Option<Subscription>,
    activated: bool,
}

impl ProgressWindow {
    pub fn new(progress: CopyProgress, controller: CopyController) -> Self {
        Self {
            progress,
            controller,
            speed_panel: SpeedPanel::default(),
            shutdown: ShutdownRequest::new(),
            refresh_loop_started: false,
            close_guard_registered: false,
            appearance_observer: None,
            activated: false,
        }
    }

    fn ensure_refresh_loop(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refresh_loop_started {
            return;
        }

        self.refresh_loop_started = true;
        let progress = self.progress.clone();

        window
            .spawn(cx, async move |cx| {
                loop {
                    // Register for the next state change *before* reading the
                    // snapshot so a change landing in between is not missed.
                    let changed = progress.notified();
                    futures::pin_mut!(changed);
                    changed.as_mut().enable();

                    let snapshot = progress.snapshot();
                    let should_close = snapshot.should_auto_close;
                    let updated = cx.update(|window, _| {
                        if should_close {
                            shutdown::close(window);
                        } else {
                            window.refresh();
                        }
                    });

                    if updated.is_err() || should_close {
                        break;
                    }

                    if snapshot.is_terminal() {
                        // A time-based auto-close is counting down: wake on the
                        // next change or a short timer to re-check the deadline.
                        let timer = cx
                            .background_executor()
                            .timer(Duration::from_millis(120));
                        futures::pin_mut!(timer);
                        futures::future::select(changed, timer).await;
                    } else {
                        // Otherwise repaint only when the state actually changes.
                        changed.await;
                    }
                }
            })
            .detach();
    }

    /// Repaint when the user switches the OS between light and dark while a
    /// copy is running.
    fn ensure_appearance_observer(
        &mut self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.appearance_observer.is_some() {
            return;
        }

        self.appearance_observer = Some(
            window.observe_window_appearance(|window, _| window.refresh()),
        );
    }

    /// Handle every close affordance through one path.
    ///
    /// A close request while the queue is live means "stop this copy", so it
    /// cancels the controller and lets the window stay up just long enough to
    /// show the Cancelled state before the auto-close timer removes it. That is
    /// visible feedback, unlike 0.2's silent veto. A second close request while
    /// cancellation is winding down closes immediately.
    fn ensure_close_guard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_guard_registered {
            return;
        }

        self.close_guard_registered = true;

        let progress = self.progress.clone();
        let controller = self.controller.clone();
        let shutdown = self.shutdown.clone();
        window.on_window_should_close(cx, move |_, _| {
            if progress.snapshot().is_terminal() {
                return true;
            }

            // `begin` returns true only for the first request; a repeat click
            // means the user wants out now.
            if shutdown.begin() {
                controller.cancel();
                false
            } else {
                true
            }
        });
    }
}

impl Render for ProgressWindow {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_refresh_loop(window, cx);
        self.ensure_close_guard(window, cx);
        self.ensure_appearance_observer(window, cx);

        let palette = Palette::for_appearance(window.appearance());
        let snapshot = self.progress.snapshot();
        let pause_disabled = snapshot.is_terminal()
            || self.controller.is_cancelled()
            || snapshot.total_files == 0
            || (snapshot.processed_files() == 0 && snapshot.active_files == 0);
        let show_close_on_error = snapshot.is_terminal()
            && (snapshot.failed_files > 0 || snapshot.is_failed());
        let cancel_disabled = !show_close_on_error
            && (snapshot.is_terminal() || self.controller.is_cancelled());
        let visual =
            resolve_visual_state(&snapshot, &self.controller, &palette);
        let file_display = if snapshot.current_file.is_empty() {
            visual.file_placeholder.to_string()
        } else {
            snapshot.current_file.clone()
        };

        window.set_window_title(&snapshot.window_title(&self.controller));

        // Bring the window forward once when the job starts, then never steal
        // focus again — the user may deliberately have sent it to the back.
        if !self.activated {
            self.activated = true;
            window.activate_window();
        }

        if snapshot.should_auto_close {
            shutdown::close(window);
        }

        // The main controls stay put while the window reveals the row below.
        let retry = snapshot.is_terminal() && !snapshot.details.is_empty();
        let main = div()
            .w_full()
            .h(px(WINDOW_HEIGHT))
            .flex()
            .flex_col()
            .justify_between()
            .px_6()
            .py_5();
        let card = |body: Div, actions: Div| {
            surface_card(&palette)
                .size_full()
                .overflow_hidden()
                .font_family("Inter")
                .child(
                    body.child(actions.child(self.speed_toggle(&palette, cx))),
                )
                .when(self.speed_panel.visible(), |card| {
                    card.child(self.speed_controls(
                        &palette,
                        snapshot.is_terminal() && !retry,
                    ))
                })
        };

        if let Some((position, paths)) = &snapshot.queued {
            window.set_window_title(&format!(
                "mcopy - {} ({}/{})",
                t("Queued"),
                position.place,
                position.waiting
            ));
            let movement = |id, label, action, disabled| {
                let progress = self.progress.clone();
                action_button(
                    id,
                    label,
                    ButtonTone::Outline,
                    disabled,
                    &palette,
                    move |_, _, _| progress.move_in_queue(action),
                )
            };
            let cancel = self.controller.clone();
            let body = main
                .child(drag_region(header_row(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(brand_mark(&palette))
                        .child(status_text(
                            t("Queued").into(),
                            palette.title_text,
                        )),
                    counter_display(
                        position.place,
                        position.waiting,
                        palette.title_text,
                        palette.muted_text,
                    ),
                )))
                .child(
                    div()
                        .id("queued-paths")
                        .flex_1()
                        .min_h_0()
                        .my_2()
                        .overflow_scroll()
                        .children(paths.lines().enumerate().map(
                            |(index, line)| {
                                let row = div()
                                    .whitespace_nowrap()
                                    .child(line.to_owned());
                                if index == 0 {
                                    row.text_sm()
                                        .text_color(rgb(palette.title_text))
                                        .mb_1()
                                } else {
                                    row.text_xs()
                                        .text_color(rgb(palette.muted_text))
                                }
                            },
                        )),
                );
            return card(
                body,
                controls_row(
                    Some(
                        movement(
                            "earlier",
                            "Move up",
                            QueueMove::Earlier,
                            position.place == 1,
                        )
                        .into_any_element(),
                    ),
                    movement(
                        "later",
                        "Move down",
                        QueueMove::Later,
                        position.place == position.waiting,
                    ),
                    action_button(
                        "remove",
                        "Remove",
                        ButtonTone::Primary,
                        false,
                        &palette,
                        move |_, _, _| cancel.cancel(),
                    ),
                ),
            );
        }

        let pause_controller = self.controller.clone();
        let ready =
            snapshot.waiting_to_start && !self.controller.is_cancelled();
        let pause_progress = self.progress.clone();
        let primary_button = action_button(
            "pause-copy",
            if ready {
                "Copy + verify"
            } else if retry {
                "Retry failed"
            } else {
                visual.primary_label
            },
            visual.primary_tone,
            !ready && !retry && pause_disabled,
            &palette,
            move |_, window, _| {
                if ready {
                    pause_progress.start(true);
                } else if retry {
                    pause_progress.request_retry();
                } else if pause_controller.is_paused() {
                    pause_controller.resume();
                    pause_progress.set_paused(false);
                } else {
                    pause_controller.pause();
                    pause_progress.set_paused(true);
                }
                // Controller changes don't flow through progress.notify, so
                // repaint the toggle immediately.
                window.refresh();
            },
        );

        let cancel_controller = self.controller.clone();
        let cancel_label = if show_close_on_error {
            "Close"
        } else {
            "Cancel"
        };
        let cancel_button = action_button(
            "cancel-copy",
            cancel_label,
            ButtonTone::Outline,
            cancel_disabled,
            &palette,
            move |_, window, _| {
                if show_close_on_error {
                    shutdown::close(window);
                } else {
                    cancel_controller.cancel();
                    window.refresh();
                }
            },
        );

        let open_log_button = if ready {
            let progress = self.progress.clone();
            Some(
                action_button(
                    "source-check-only",
                    "Copy",
                    ButtonTone::Outline,
                    false,
                    &palette,
                    move |_, _, _| progress.start(false),
                )
                .into_any_element(),
            )
        } else if show_close_on_error && crate::util::log::log_path().is_some()
        {
            Some(
                action_button(
                    "open-log",
                    "Open Log",
                    ButtonTone::Outline,
                    false,
                    &palette,
                    move |_, _, _| {
                        if let Err(err) = crate::util::log::open_log_file() {
                            crate::log_warn!("could not open log file: {err}");
                        }
                    },
                )
                .into_any_element(),
            )
        } else {
            None
        };

        let failure = if ready {
            Some(
                t("Both check the source. Copy + verify also checks the output.")
                    .to_string(),
            )
        } else {
            snapshot.failure_summary()
        };
        let failure_is_error = snapshot.failure_is_actionable();
        let stats_display = snapshot.transfer_stats();

        let body = main
            .child(if retry {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(drag_region(status_text(
                        crate::tf!(
                            "{} failed · {} copied · {} skipped",
                            "{} başarısız · {} kopyalandı · {} atlandı",
                            snapshot.failed_files,
                            snapshot.completed_files,
                            snapshot.skipped_files
                        ),
                        palette.error_text,
                    )))
                    .child(
                        div()
                            .id("copy-failures")
                            .h(px(62.))
                            .overflow_scroll()
                            .text_xs()
                            .text_color(rgb(palette.muted_text))
                            .children(snapshot.details.iter().map(|detail| {
                                div().whitespace_nowrap().child(detail.clone())
                            })),
                    )
                    .into_any_element()
            } else {
                drag_region(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(header_row(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(brand_mark(&palette))
                                .child(status_text(
                                    if ready {
                                        t("Ready to copy").into()
                                    } else {
                                        visual.status_label.to_string()
                                    },
                                    visual.status_color,
                                )),
                            counter_display(
                                snapshot.processed_files(),
                                snapshot.total_files,
                                visual.counter_primary_color,
                                visual.counter_secondary_color,
                            ),
                        ))
                        .child(progress_bar(
                            snapshot.percent(),
                            visual.progress_fill,
                            &palette,
                        ))
                        .child(file_name_row(
                            if ready {
                                crate::tf!(
                                    "{} selected",
                                    "{} seçildi",
                                    format_bytes(snapshot.total_bytes)
                                )
                            } else {
                                file_display
                            },
                            stats_display,
                            &palette,
                        )),
                )
                .into_any_element()
            })
            .child(message_banner(
                failure.unwrap_or_default(),
                failure_is_error,
                &palette,
            ));
        card(
            body,
            controls_row(open_log_button, cancel_button, primary_button),
        )
    }
}

struct VisualState {
    status_label: &'static str,
    status_color: u32,
    counter_primary_color: u32,
    counter_secondary_color: u32,
    progress_fill: u32,
    primary_label: &'static str,
    primary_tone: ButtonTone,
    file_placeholder: &'static str,
}

fn resolve_visual_state(
    snapshot: &CopyProgressSnapshot,
    controller: &CopyController,
    palette: &Palette,
) -> VisualState {
    if snapshot.is_terminal() {
        if snapshot.is_failed()
            || (snapshot.failed_files > 0 && !snapshot.is_cancelled_terminal())
        {
            VisualState {
                status_label: t("Copy Failed"),
                status_color: palette.error_text,
                counter_primary_color: palette.muted_text,
                counter_secondary_color: palette.soft_text,
                progress_fill: palette.error_text,
                primary_label: t("Failed"),
                primary_tone: ButtonTone::Primary,
                file_placeholder: t("Could not complete the copy operation."),
            }
        } else if snapshot.is_cancelled_terminal() || controller.is_cancelled()
        {
            VisualState {
                status_label: t("Cancelled"),
                status_color: palette.muted_text,
                counter_primary_color: palette.muted_text,
                counter_secondary_color: palette.soft_text,
                progress_fill: palette.warning_fill,
                primary_label: t("Stopped"),
                primary_tone: ButtonTone::Primary,
                file_placeholder: t("Copy stopped before the next item."),
            }
        } else {
            VisualState {
                status_label: t("Completed"),
                status_color: palette.title_text,
                counter_primary_color: palette.title_text,
                counter_secondary_color: palette.muted_text,
                progress_fill: palette.success_fill,
                primary_label: t("Done"),
                primary_tone: ButtonTone::Primary,
                file_placeholder: t("All items were copied."),
            }
        }
    } else if controller.is_cancelled() {
        VisualState {
            status_label: t("Cancelling"),
            status_color: palette.muted_text,
            counter_primary_color: palette.muted_text,
            counter_secondary_color: palette.soft_text,
            progress_fill: palette.warning_fill,
            primary_label: t("Pause"),
            primary_tone: ButtonTone::Primary,
            file_placeholder: t("Finishing active copies before exit."),
        }
    } else if controller.is_paused() {
        VisualState {
            status_label: t("Paused"),
            status_color: palette.muted_text,
            counter_primary_color: palette.muted_text,
            counter_secondary_color: palette.soft_text,
            progress_fill: palette.paused_fill,
            primary_label: "Resume",
            primary_tone: ButtonTone::Success,
            file_placeholder: t("Waiting to resume the queue."),
        }
    } else {
        VisualState {
            status_label: t("Copying Items"),
            status_color: palette.title_text,
            counter_primary_color: palette.title_text,
            counter_secondary_color: palette.muted_text,
            progress_fill: palette.active_fill,
            primary_label: t("Pause"),
            primary_tone: ButtonTone::Primary,
            file_placeholder: t("Preparing the copy queue."),
        }
    }
}

/// Window options for the copy progress window.
///
/// Extracted from the open call so the taskbar/Dock-visibility contract can be
/// asserted in a unit test without a display server.
///
/// `WindowKind::Normal` is load-bearing. gpui maps `PopUp` to `WS_EX_TOOLWINDOW`
/// on Windows (no taskbar button, no minimize box), to a non-activating
/// `NSPanel` at pop-up level on macOS (no Dock tile, no Cmd-Tab entry), and to
/// `_NET_WM_WINDOW_TYPE_NOTIFICATION` on X11 (taskbars skip it by spec). A long
/// copy therefore had no way back once it lost focus.
pub(crate) fn progress_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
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
        // Lets Wayland and X11 match the window to the installed
        // `mcopy.desktop` entry, so the switcher shows the real name and icon.
        app_id: Some(crate::APP_ID.to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

pub fn show_progress_window(
    progress: CopyProgress,
    controller: CopyController,
    conflict_rx: Option<ConflictReceiver>,
) {
    super::run_app(async move |cx| {
        // Never continue a copy invisibly if the progress window fails.
        super::open_window(
            cx,
            size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
            progress_window_options,
            ProgressWindow::new(progress, controller.clone()),
        )
        .await
        .inspect_err(|_| controller.cancel())?;

        if let Some(mut rx) = conflict_rx {
            while let Some(request) = rx.recv().await {
                if controller.is_cancelled() {
                    break;
                }
                let Ok((handle, closed)) =
                    open_conflict_window(request, cx).await
                else {
                    crate::log_error!("Could not open the conflict dialog");
                    controller.cancel();
                    break;
                };
                // Only one prompt can be outstanding. Close it immediately
                // when the progress window cancels the operation.
                tokio::select! {
                    _ = closed => {},
                    _ = controller.cancelled() => {
                        let _ = handle.update(cx, |_, window, _| shutdown::close(window));
                        break;
                    }
                }
            }
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::AUTO_CLOSE_DELAY;
    // `use gpui::*` above pulls in gpui's own `test` attribute macro, which
    // would shadow the built-in one and expand recursively.
    use core::prelude::v1::test;

    fn options() -> WindowOptions {
        progress_window_options(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
        })
    }

    /// Regression guard for issue 2: a copy that outlives the user's attention
    /// must remain reachable from the taskbar, Dock, or window switcher.
    #[test]
    fn progress_window_is_a_normal_window() {
        assert_eq!(options().kind, WindowKind::Normal);
    }

    #[test]
    fn progress_window_can_be_minimized_and_restored() {
        assert!(options().is_minimizable);
    }

    #[test]
    fn progress_window_declares_an_app_id_for_linux_taskbars() {
        assert_eq!(options().app_id.as_deref(), Some(crate::APP_ID));
    }

    /// The taskbar label is read from the window title at map time, so it must
    /// be set before the first paint rather than only in `render`.
    #[test]
    fn progress_window_has_a_title_before_first_paint() {
        let title = options()
            .titlebar
            .and_then(|titlebar| titlebar.title)
            .expect("a titlebar title must be set up front");
        assert_eq!(title.as_ref(), "mcopy");
    }

    #[test]
    fn auto_close_delay_is_short_enough_to_feel_automatic() {
        assert!(AUTO_CLOSE_DELAY <= Duration::from_secs(2));
    }
}
