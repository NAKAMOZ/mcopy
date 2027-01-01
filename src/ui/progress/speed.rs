use super::ProgressWindow;
use crate::i18n::t;
use crate::ui::theme::{
    ButtonTone, Palette, SPEED_PANEL_HEIGHT, WINDOW_HEIGHT,
};
use crate::ui::widgets::action_button;
use gpui::*;
use std::time::{Duration, Instant};

const TRANSITION: Duration = Duration::from_millis(200);

#[derive(Default)]
pub(super) struct SpeedPanel {
    expanded: bool,
    elapsed: Duration,
    last_frame: Option<Instant>,
}

impl SpeedPanel {
    pub(super) fn visible(&self) -> bool {
        self.expanded || !self.elapsed.is_zero()
    }

    // Reverse the same timeline on a second click, even halfway through.
    fn toggle(&mut self, now: Instant) -> bool {
        self.expanded = !self.expanded;
        self.last_frame.replace(now).is_none()
    }

    fn advance(&mut self, now: Instant, reduce_motion: bool) {
        let delta = if reduce_motion {
            TRANSITION
        } else {
            now - self.last_frame.unwrap_or(now)
        };
        let target = if self.expanded {
            TRANSITION
        } else {
            Duration::ZERO
        };
        self.elapsed = if self.expanded {
            (self.elapsed + delta).min(TRANSITION)
        } else {
            self.elapsed.saturating_sub(delta)
        };
        self.last_frame = (self.elapsed != target).then_some(now);
    }

    fn openness(&self) -> f32 {
        ease_in_out(self.elapsed.as_secs_f32() / TRANSITION.as_secs_f32())
    }

    fn height(&self) -> Pixels {
        px(WINDOW_HEIGHT + (SPEED_PANEL_HEIGHT * self.openness()).round())
    }
}

impl ProgressWindow {
    fn animate_speed_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.speed_panel.advance(Instant::now(), cx.reduce_motion());
        let height = self.speed_panel.height();
        let viewport = window.viewport_size();
        if viewport.height != height {
            window.resize(size(viewport.width, height));
        }
        if self.speed_panel.last_frame.is_some() {
            cx.on_next_frame(window, Self::animate_speed_panel);
        }
        cx.notify();
    }

    pub(super) fn speed_toggle(
        &self,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (hover, active, ink) = (
            palette.outline_hover_bg,
            palette.outline_active_bg,
            palette.title_text,
        );
        div()
            .id("toggle-speed-limit")
            .role(Role::Button)
            .aria_label(t("Speed limit"))
            .aria_expanded(self.speed_panel.expanded)
            .tab_index(0)
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .border_color(rgb(palette.subtle_border))
            .hover(move |style| style.bg(rgb(hover)))
            .active(move |style| style.bg(rgb(active)))
            .focus_visible(move |style| style.border_color(rgb(ink)))
            .cursor_pointer()
            .child(chevron(self.speed_panel.openness(), ink))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.speed_panel.toggle(Instant::now()) {
                    this.animate_speed_panel(window, cx);
                }
            }))
    }

    pub(super) fn speed_controls(
        &self,
        palette: &Palette,
        disabled: bool,
    ) -> impl IntoElement + use<> {
        let limit = self.controller.speed_limit();
        let value = if limit == 0 {
            t("Unlimited").to_owned()
        } else {
            format!("{limit} MiB/s")
        };
        // Double/halve a custom CLI value as well as the initial 8 MiB/s.
        let button = |id, label, next| {
            let controller = self.controller.clone();
            action_button(
                id,
                label,
                ButtonTone::Outline,
                disabled || limit == next,
                palette,
                move |_, window, _| {
                    controller.set_speed_limit(next);
                    window.refresh();
                },
            )
        };
        let slower = if limit == 0 { 8 } else { (limit / 2).max(1) };
        div()
            .w_full()
            .h(px(SPEED_PANEL_HEIGHT))
            .px_6()
            .border_t_1()
            .border_color(rgb(palette.subtle_border))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(palette.title_text))
                    .child(format!("{} · {value}", t("Speed limit"))),
            )
            .child(button("slower", "−", slower))
            .child(button("faster", "+", limit.saturating_mul(2)))
            .child(button("unlimited", "Unlimited", 0))
    }
}

fn chevron(openness: f32, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let (sin, cos) = (openness * std::f32::consts::PI).sin_cos();
            let rotate = |x: f32, y: f32| {
                center + point(px(x * cos - y * sin), px(x * sin + y * cos))
            };
            let mut path = PathBuilder::stroke(px(1.8));
            path.move_to(rotate(-6., -3.));
            path.line_to(rotate(0., 3.));
            path.line_to(rotate(6., -3.));
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .size(px(16.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn speed_panel_starts_closed_and_returns_to_its_original_height() {
        let mut panel = SpeedPanel::default();
        let start = Instant::now();
        assert!(!panel.visible());
        assert_eq!(panel.height(), px(WINDOW_HEIGHT));

        assert!(panel.toggle(start));
        panel.advance(start + TRANSITION, false);
        assert!(panel.visible());
        assert_eq!(panel.height(), px(WINDOW_HEIGHT + SPEED_PANEL_HEIGHT));
        assert!(panel.last_frame.is_none());

        assert!(panel.toggle(start + TRANSITION));
        panel.advance(start + TRANSITION * 2, false);
        assert!(!panel.visible());
        assert_eq!(panel.height(), px(WINDOW_HEIGHT));
        assert!(panel.last_frame.is_none());
    }

    #[test]
    fn reversing_midway_reuses_the_pending_frame() {
        let mut panel = SpeedPanel::default();
        let start = Instant::now();
        let halfway = start + TRANSITION / 2;
        panel.toggle(start);
        panel.advance(halfway, false);
        assert_eq!(panel.openness(), 0.5);
        assert!(!panel.toggle(halfway));
        assert!(panel.visible());
        panel.advance(halfway + TRANSITION / 4, false);
        assert!((0.0..0.5).contains(&panel.openness()));
        panel.advance(start + TRANSITION, false);
        assert!(!panel.visible());
    }

    #[test]
    fn reduced_motion_skips_intermediate_frames() {
        let mut panel = SpeedPanel::default();
        let now = Instant::now();
        for expected in [1., 0.] {
            assert!(panel.toggle(now));
            panel.advance(now, true);
            assert_eq!(panel.openness(), expected);
            assert!(panel.last_frame.is_none());
        }
    }
}
