//! Timer display mode.

use std::any::Any;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout},
    style::Color,
    widgets::Paragraph,
};
use sigye_core::DisplayMode;

use crate::context::RenderContext;
use crate::mode::Mode;
use crate::render::{self, AsciiTextParams};

/// Shortest timer duration allowed, in minutes.
pub const MIN_MINS: u32 = 1;
/// Longest timer duration allowed, in minutes.
pub const MAX_MINS: u32 = 99;

/// Clamp a timer duration to the allowed range. The settings dialog, `+`/`-`, the
/// config file and `--timer` all go through this, so they agree on the limits.
pub fn clamp_mins(mins: u32) -> u32 {
    mins.clamp(MIN_MINS, MAX_MINS)
}

/// Countdown timer display mode.
pub struct TimerMode {
    pub duration_secs: u32,
    pub remaining_secs: u32,
    pub running: bool,
    pub last_tick: Instant,
    pub completed: bool,
}

impl TimerMode {
    /// Create a new `TimerMode` with the given duration in minutes.
    pub fn new(duration_mins: u32) -> Self {
        let secs = clamp_mins(duration_mins) * 60;
        Self {
            duration_secs: secs,
            remaining_secs: secs,
            running: false,
            last_tick: Instant::now(),
            completed: false,
        }
    }

    /// Toggle running state. If completed, restart.
    pub fn toggle(&mut self) {
        if self.completed {
            self.reset();
            self.running = true;
            self.last_tick = Instant::now();
        } else {
            self.running = !self.running;
            if self.running {
                self.last_tick = Instant::now();
            }
        }
    }

    /// Reset the timer to the full duration.
    pub fn reset(&mut self) {
        self.remaining_secs = self.duration_secs;
        self.running = false;
        self.completed = false;
        self.last_tick = Instant::now();
    }

    /// Adjust the duration by `delta` minutes, within the allowed range. Saves to config.
    pub fn adjust_duration(&mut self, delta: i32, ctx: &mut RenderContext) {
        let mins = clamp_mins((self.duration_secs / 60).saturating_add_signed(delta));
        self.duration_secs = mins * 60;
        ctx.config.timer_duration_mins = mins;
        let _ = ctx.save_config();

        // If not running, also update remaining
        if !self.running && !self.completed {
            self.remaining_secs = self.duration_secs;
        }
    }

    /// Sync duration from a config change (e.g., settings dialog).
    pub fn sync_duration(&mut self, mins: u32) {
        self.duration_secs = clamp_mins(mins) * 60;
        if !self.running && !self.completed {
            self.remaining_secs = self.duration_secs;
        }
    }

    /// Count down to `now`. Split from `tick` so tests can supply the clock.
    fn tick_at(&mut self, now: Instant, ctx: &mut RenderContext) {
        if !self.running || self.completed {
            return;
        }

        let elapsed_secs = now.saturating_duration_since(self.last_tick).as_secs() as u32;
        if elapsed_secs >= 1 {
            // Advance by the whole seconds consumed, keeping the fraction for the next
            // tick. Resetting to `now` would drop it and run the timer slow.
            self.last_tick += Duration::from_secs(elapsed_secs.into());

            if self.remaining_secs > elapsed_secs {
                self.remaining_secs -= elapsed_secs;
            } else {
                self.remaining_secs = 0;
                self.running = false;
                self.completed = true;

                ctx.trigger_flash(1.0);
                ctx.ring_bell();
                ctx.send_notification("Timer", "Time's up!");
                ctx.run_on_complete();
            }
        }
    }
}

impl Mode for TimerMode {
    fn display_mode(&self) -> DisplayMode {
        DisplayMode::Timer
    }

    fn tick(&mut self, ctx: &mut RenderContext) {
        self.tick_at(Instant::now(), ctx);
    }

    fn render(&self, frame: &mut Frame, ctx: &RenderContext) {
        let area = frame.area();
        let actions = self.all_footer_actions();
        let footer_height = render::footer_height(area.width, &actions);
        let font = ctx.font_registry.get_or_default(&ctx.current_font);
        let font_height = font.height as u16;

        // Layout: Fill(1), font height, Length(1) status, Length(1) progress, Fill(1), Length(1) hints
        let chunks = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(font_height),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(footer_height),
        ])
        .split(area);

        // Format remaining time
        let minutes = self.remaining_secs / 60;
        let seconds = self.remaining_secs % 60;
        let time_str = format!("{:02}:{:02}", minutes, seconds);

        let params = AsciiTextParams::from_ctx(
            ctx,
            if self.completed {
                Color::Red
            } else {
                ctx.color()
            },
        );

        render::render_ascii_text(frame, chunks[1], font, &time_str, &params);

        // Status label
        let (status_text, status_color) = if self.completed {
            ("TIME'S UP!", Color::Red)
        } else if !self.running {
            ("(PAUSED)", ctx.dim_color())
        } else {
            ("RUNNING", ctx.color())
        };

        render::render_centered_text(frame, chunks[2], status_text, status_color);

        // Progress bar
        let progress = if self.duration_secs > 0 {
            1.0 - (self.remaining_secs as f64 / self.duration_secs as f64)
        } else {
            1.0
        };
        let bar_color = if self.completed {
            Color::Red
        } else {
            ctx.color()
        };
        let bar = render::render_progress_bar(progress, area.width.saturating_sub(4), bar_color);
        let bar_widget = Paragraph::new(bar).alignment(Alignment::Center);
        frame.render_widget(bar_widget, chunks[3]);

        render::render_footer(frame, chunks[5], ctx, &actions);
    }

    fn handle_key(&mut self, key: KeyEvent, ctx: &mut RenderContext) -> bool {
        match key.code {
            KeyCode::Char(' ') => {
                self.toggle();
                true
            }
            KeyCode::Char('r') => {
                self.reset();
                true
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.adjust_duration(1, ctx);
                true
            }
            KeyCode::Char('-') => {
                self.adjust_duration(-1, ctx);
                true
            }
            _ => false,
        }
    }

    fn footer_actions(&self) -> Vec<render::FooterAction> {
        vec![
            render::FooterAction::new(KeyCode::Char(' '), "Space", "start/pause"),
            render::FooterAction::new(KeyCode::Char('r'), "r", "reset"),
            render::FooterAction::new(KeyCode::Char('-'), "-", "less"),
            render::FooterAction::new(KeyCode::Char('+'), "+", "more"),
        ]
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression property for the unbounded timer duration: whatever minutes the
    /// constructor, the settings dialog, `+`/`-` or the config are given, in any
    /// order, the duration stays within 1-99 minutes and the config agrees with it.
    #[test]
    fn durations_stay_within_the_allowed_range() {
        let range = MIN_MINS * 60..=MAX_MINS * 60;
        let mins = (0..=200).chain([u32::MAX / 60, u32::MAX - 1, u32::MAX]);
        let mut ctx = RenderContext::for_test();
        for mins in mins {
            let mut timer = TimerMode::new(mins);
            assert!(range.contains(&timer.duration_secs), "new({mins})");
            for delta in [1, -1, 0, 98, -98, i32::MAX, i32::MIN] {
                timer.adjust_duration(delta, &mut ctx);
                assert!(range.contains(&timer.duration_secs), "{mins} {delta:+}");
                assert_eq!(ctx.config.timer_duration_mins * 60, timer.duration_secs);
                timer.sync_duration(mins);
                assert!(range.contains(&timer.duration_secs), "sync({mins})");
                assert_eq!(timer.remaining_secs, timer.duration_secs);
            }
        }
    }

    /// Regression property for timer drift: however unevenly frames arrive, the
    /// timer has counted exactly the whole seconds that have passed, and finishes
    /// on the frame that reaches its duration.
    #[test]
    fn the_timer_never_drifts_whatever_the_frame_interval() {
        // Frame intervals in ms: steady ones around the one-second boundary, then
        // an irregular sequence from a small generator.
        let mut seed = 0x5EED_u64;
        let mut irregular = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            1 + (seed >> 33) % 2_500
        };
        let mut patterns: Vec<Box<dyn FnMut() -> u64>> = vec![Box::new(&mut irregular)];
        for steady in [
            1, 16, 100, 333, 999, 1_000, 1_001, 1_500, 1_999, 2_500, 7_300,
        ] {
            patterns.push(Box::new(move || steady));
        }

        for mut interval in patterns {
            let mut ctx = RenderContext::for_test();
            let mut timer = TimerMode::new(1);
            timer.toggle();
            let start = timer.last_tick;
            let mut elapsed_ms = 0;
            while elapsed_ms < 70_000 {
                elapsed_ms += interval();
                timer.tick_at(start + Duration::from_millis(elapsed_ms), &mut ctx);

                let whole_secs = (elapsed_ms / 1_000) as u32;
                assert_eq!(timer.remaining_secs, 60u32.saturating_sub(whole_secs));
                assert_eq!(timer.completed, whole_secs >= 60, "at {elapsed_ms} ms");
                assert_eq!(timer.running, whole_secs < 60);
            }
        }
    }
}
