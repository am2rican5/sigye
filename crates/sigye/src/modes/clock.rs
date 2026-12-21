//! Clock display mode.

use std::any::Any;
use std::time::Instant;

use chrono::{Datelike, Local, NaiveDateTime, Timelike};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::Color,
};
use sigye_core::{ClockDisplayFormat, DisplayMode, TimeFormat, color_to_rgb};

use crate::context::RenderContext;
use crate::mode::Mode;
use crate::render::{self, AsciiTextParams};

/// Duration in milliseconds for toast visibility.
const TOAST_DURATION_MS: u128 = 2000;

/// Clock display mode — shows the current time as big ASCII art.
pub struct ClockMode {
    pub last_second: u32,
    pub last_minute: u32,
    pub last_hour: u32,
    pub display_format: ClockDisplayFormat,
    /// Toast message to display temporarily.
    toast_message: Option<String>,
    /// When the toast was triggered.
    toast_start: Option<Instant>,
}

impl ClockMode {
    /// Create a new `ClockMode` initialized from the current local time.
    pub fn new() -> Self {
        let now = Local::now();
        Self {
            last_second: now.second(),
            last_minute: now.minute(),
            last_hour: now.hour(),
            display_format: ClockDisplayFormat::HumanReadable,
            toast_message: None,
            toast_start: None,
        }
    }

    /// Record the time and return the flash intensity for the largest unit that
    /// changed since the last call, if any. All three units are recorded every time,
    /// so an hour or minute change flashes once instead of being cut short by the
    /// weaker flashes of the units below it on the following frames.
    fn record_time(&mut self, hour: u32, minute: u32, second: u32) -> Option<f32> {
        let intensity = if hour != self.last_hour {
            Some(1.0)
        } else if minute != self.last_minute {
            Some(0.7)
        } else if second != self.last_second {
            Some(0.3)
        } else {
            None
        };
        (self.last_hour, self.last_minute, self.last_second) = (hour, minute, second);
        intensity
    }

    /// Detect time changes and trigger flash effects with appropriate intensity.
    fn update_flash(&mut self, ctx: &mut RenderContext) {
        let now = Local::now();
        if let Some(intensity) = self.record_time(now.hour(), now.minute(), now.second()) {
            ctx.trigger_flash(intensity);
        }
    }

    /// Show a toast message for a brief duration.
    fn show_toast(&mut self, message: String) {
        self.toast_message = Some(message);
        self.toast_start = Some(Instant::now());
    }

    /// Returns the active toast text if still within display duration.
    fn active_toast(&self) -> Option<&str> {
        if let (Some(msg), Some(start)) = (&self.toast_message, self.toast_start)
            && start.elapsed().as_millis() < TOAST_DURATION_MS
        {
            return Some(msg.as_str());
        }
        None
    }
}

/// Fraction of the current day and of the current year that has elapsed. The year
/// counts the elapsed part of today, so it reaches 100% at midnight on New Year
/// rather than spending all of December 31 there.
fn day_and_year_progress(now: &NaiveDateTime) -> (f64, f64) {
    let day = now.num_seconds_from_midnight() as f64 / 86_400.0;
    let days_in_year = if now.date().leap_year() { 366.0 } else { 365.0 };
    let year = (now.ordinal0() as f64 + day) / days_in_year;
    (day, year)
}

/// Render a compact, polished progress bar directly to the buffer.
/// Format: `label ▮▮▮▮▮▮▯▯▯▯▯▯ pct%`
#[allow(clippy::too_many_arguments)]
fn render_mini_bar(
    buf: &mut ratatui::buffer::Buffer,
    x: u16,
    y: u16,
    max_x: u16,
    label: &str,
    progress: f64,
    accent: Color,
    dim: Color,
) -> u16 {
    let pct = (progress * 100.0) as u32;
    let pct_str = format!("{pct:>3}%");
    let bar_width: usize = 12;
    let filled = (progress * bar_width as f64).round() as usize;
    let empty = bar_width - filled;

    // Write label
    let mut cx = x;
    for ch in label.chars() {
        if cx >= max_x {
            break;
        }
        if let Some(cell) = buf.cell_mut(Position::new(cx, y)) {
            cell.set_char(ch);
            cell.set_fg(dim);
        }
        cx += 1;
    }

    // Space
    cx += 1;

    // Filled portion
    for _ in 0..filled {
        if cx >= max_x {
            break;
        }
        if let Some(cell) = buf.cell_mut(Position::new(cx, y)) {
            cell.set_char('▮');
            cell.set_fg(accent);
        }
        cx += 1;
    }

    // Empty portion
    for _ in 0..empty {
        if cx >= max_x {
            break;
        }
        if let Some(cell) = buf.cell_mut(Position::new(cx, y)) {
            cell.set_char('▯');
            cell.set_fg(Color::Rgb(60, 60, 60));
        }
        cx += 1;
    }

    // Space + percentage
    cx += 1;
    for ch in pct_str.chars() {
        if cx >= max_x {
            break;
        }
        if let Some(cell) = buf.cell_mut(Position::new(cx, y)) {
            cell.set_char(ch);
            cell.set_fg(dim);
        }
        cx += 1;
    }

    cx
}

/// Render a toast message centered in the given area with accent color.
fn render_toast(frame: &mut Frame, area: Rect, text: &str, accent: Color, elapsed_ms: u128) {
    // Fade out over the last 500ms
    let opacity = if elapsed_ms > TOAST_DURATION_MS.saturating_sub(500) {
        let fade_progress = (TOAST_DURATION_MS.saturating_sub(elapsed_ms)) as f32 / 500.0;
        fade_progress.clamp(0.0, 1.0)
    } else {
        1.0
    };

    let (r, g, b) = color_to_rgb(accent);

    let faded = Color::Rgb(
        (r as f32 * opacity) as u8,
        (g as f32 * opacity) as u8,
        (b as f32 * opacity) as u8,
    );

    // Render: ✓ Copied: <value>
    let display = format!("✓ {text}");
    let text_width = display.chars().count() as u16;
    let start_x = area.x + (area.width.saturating_sub(text_width)) / 2;
    let y = area.y;

    let buf = frame.buffer_mut();
    for (i, ch) in display.chars().enumerate() {
        let x_pos = start_x + i as u16;
        if x_pos >= area.x + area.width {
            break;
        }
        if ch == ' ' {
            continue;
        }
        if let Some(cell) = buf.cell_mut(Position::new(x_pos, y)) {
            cell.set_char(ch);
            cell.set_fg(faded);
        }
    }
}

impl Mode for ClockMode {
    fn display_mode(&self) -> DisplayMode {
        DisplayMode::Clock
    }

    fn update(&mut self, ctx: &mut RenderContext) {
        self.update_flash(ctx);
    }

    fn render(&self, frame: &mut Frame, ctx: &RenderContext) {
        let area = frame.area();
        let actions = self.all_footer_actions();
        let footer_height = render::footer_height(area.width, &actions);

        let font = ctx.font_registry.get_or_default(&ctx.current_font);
        let font_height = font.height as u16;

        let chunks = if ctx.config.minimal_mode {
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(font_height),
                Constraint::Fill(1),
            ])
            .split(area)
        } else {
            let sun_height = if ctx.sunrise_sunset.is_some() { 1 } else { 0 };
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(font_height),
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Length(sun_height),
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(footer_height),
            ])
            .split(area)
        };

        let now = Local::now();

        // Build the text to display as big ASCII art based on display_format
        let big_text = match self.display_format {
            // ISO 8601 keeps the normal big clock; the ISO string goes in the info line.
            ClockDisplayFormat::HumanReadable | ClockDisplayFormat::Iso8601 => {
                match ctx.time_format {
                    TimeFormat::TwelveHour => {
                        if ctx.show_seconds {
                            now.format("%I:%M:%S %p").to_string()
                        } else {
                            now.format("%I:%M %p").to_string()
                        }
                    }
                    TimeFormat::TwentyFourHour => {
                        if ctx.show_seconds {
                            now.format("%H:%M:%S").to_string()
                        } else {
                            now.format("%H:%M").to_string()
                        }
                    }
                }
            }
            ClockDisplayFormat::UnixTimestamp => now.timestamp().to_string(),
            ClockDisplayFormat::HexTime => {
                let h = now.hour();
                let m = now.minute();
                let s = now.second();
                format!("{h:02X}:{m:02X}:{s:02X}")
            }
        };

        let params = AsciiTextParams::from_ctx(ctx, ctx.color());

        // Render big ASCII time
        render::render_ascii_text(frame, chunks[1], font, &big_text, &params);

        if ctx.config.minimal_mode {
            return;
        }

        // Render date string
        let date_str = now.format("%A, %B %-d, %Y").to_string();
        render::render_centered_text(frame, chunks[3], &date_str, ctx.dim_color());

        // Render sunrise/sunset info if available
        if let Some((ref sunrise, ref sunset)) = ctx.sunrise_sunset {
            let sun_str = format!("Sunrise {}  Sunset {}", sunrise, sunset);
            render::render_centered_text(frame, chunks[4], &sun_str, ctx.dim_color());
        }

        // Render format info line
        match self.display_format {
            ClockDisplayFormat::HumanReadable => {}
            ClockDisplayFormat::UnixTimestamp => {
                render::render_centered_text(frame, chunks[5], "Unix Timestamp", ctx.dim_color());
            }
            ClockDisplayFormat::Iso8601 => {
                let iso = now.format("%Y-%m-%dT%H:%M:%S%:z").to_string();
                render::render_centered_text(frame, chunks[5], &iso, ctx.muted_color());
            }
            ClockDisplayFormat::HexTime => {
                render::render_centered_text(frame, chunks[5], "Hex Time", ctx.dim_color());
            }
        }

        // Render toast OR progress bars in the bottom info row
        let info_area = chunks[7];
        if let Some(toast_text) = self.active_toast() {
            let elapsed = self
                .toast_start
                .map(|s| s.elapsed().as_millis())
                .unwrap_or(0);
            render_toast(frame, info_area, toast_text, ctx.color(), elapsed);
        } else {
            // Render day/year progress bars
            let (day_progress, year_progress) = day_and_year_progress(&now.naive_local());

            // Center the two bars with a gap between them
            // Each bar: "Day " (4) + bar(12) + " " (1) + "xxx%" (4) = 21 chars
            // Gap: "   " (3)
            // Total: 21 + 3 + 22 = 46 chars
            let total_width: u16 = 46;
            let start_x = info_area.x + (info_area.width.saturating_sub(total_width)) / 2;
            let max_x = info_area.x + info_area.width;
            let y = info_area.y;
            let dim = ctx.dim_color();

            let buf = frame.buffer_mut();
            let after_day = render_mini_bar(
                buf,
                start_x,
                y,
                max_x,
                "Day",
                day_progress,
                ctx.color(),
                dim,
            );

            // 3-char gap
            render_mini_bar(
                buf,
                after_day + 3,
                y,
                max_x,
                "Year",
                year_progress,
                ctx.color(),
                dim,
            );
        }

        render::render_footer(frame, chunks[8], ctx, &actions);
    }

    fn handle_key(&mut self, key: KeyEvent, ctx: &mut RenderContext) -> bool {
        match key.code {
            KeyCode::Char('z') => {
                ctx.config.minimal_mode = !ctx.config.minimal_mode;
                if let Err(e) = ctx.save_config() {
                    eprintln!("Warning: Failed to save config: {e}");
                }
                true
            }
            KeyCode::Char('f') => {
                self.display_format = self.display_format.next();
                true
            }
            KeyCode::Char('u') => {
                let ts = Local::now().timestamp().to_string();
                if let Ok(mut clipboard) = arboard::Clipboard::new() {
                    let _ = clipboard.set_text(ts.clone());
                    self.show_toast(format!("Copied: {ts}"));
                }
                ctx.trigger_flash(0.5);
                true
            }
            KeyCode::Char('i') => {
                let iso = Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string();
                if let Ok(mut clipboard) = arboard::Clipboard::new() {
                    let _ = clipboard.set_text(iso.clone());
                    self.show_toast(format!("Copied: {iso}"));
                }
                ctx.trigger_flash(0.5);
                true
            }
            _ => false,
        }
    }

    fn footer_actions(&self) -> Vec<render::FooterAction> {
        vec![
            render::FooterAction::new(KeyCode::Char('z'), "z", "minimal"),
            render::FooterAction::new(KeyCode::Char('f'), "f", "format"),
            render::FooterAction::new(KeyCode::Char('u'), "u", "copy unix"),
            render::FooterAction::new(KeyCode::Char('i'), "i", "copy iso"),
            render::FooterAction::new(KeyCode::Char('t'), "t", "12/24h"),
            render::FooterAction::new(KeyCode::Char('c'), "c", "color"),
        ]
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::dialog::test_helpers::contains_text;

    /// Regression property for flashes cut short by the units below them: from
    /// several starting times to every second of the day, a change flashes at the
    /// strength of the largest unit that changed, and all three units are recorded
    /// so the same time on the next frame is no change at all.
    #[test]
    fn every_time_change_flashes_once_at_the_largest_changed_unit() {
        let mut mode = ClockMode::new();
        for previous in [(0, 0, 0), (9, 59, 59), (12, 30, 15), (23, 59, 59)] {
            for hour in 0..24 {
                for minute in 0..60 {
                    for second in 0..60 {
                        (mode.last_hour, mode.last_minute, mode.last_second) = previous;
                        let expected = if hour != previous.0 {
                            Some(1.0)
                        } else if minute != previous.1 {
                            Some(0.7)
                        } else if second != previous.2 {
                            Some(0.3)
                        } else {
                            None
                        };
                        assert_eq!(mode.record_time(hour, minute, second), expected);
                        assert_eq!(mode.record_time(hour, minute, second), None);
                    }
                }
            }
        }
    }

    /// Regression property for a year bar that stood still all day: through every
    /// hour of a common and a leap year, year progress strictly rises, stays in
    /// `0.0..1.0`, and the day bar is the fraction of the day gone.
    #[test]
    fn year_progress_rises_through_every_hour_of_the_year() {
        for year in [2026, 2028] {
            let mut previous = -1.0;
            let mut date = chrono::NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
            while date.year() == year {
                for hour in 0..24 {
                    let (day, year) = day_and_year_progress(&date.and_hms_opt(hour, 0, 0).unwrap());
                    assert_eq!(day, f64::from(hour) / 24.0);
                    assert!(
                        year > previous && (0.0..1.0).contains(&year),
                        "{date} {hour}h"
                    );
                    previous = year;
                }
                date = date.succ_opt().unwrap();
            }
            let last_second = date.pred_opt().unwrap().and_hms_opt(23, 59, 59).unwrap();
            let (day, year) = day_and_year_progress(&last_second);
            assert!(year > previous && year < 1.0 && day < 1.0);
        }

        let at = |y, m, d, h| {
            let date = chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
            day_and_year_progress(&date.and_hms_opt(h, 0, 0).unwrap())
        };
        assert_eq!(at(2026, 1, 1, 0), (0.0, 0.0));
        assert_eq!(at(2026, 12, 31, 12), (0.5, 364.5 / 365.0));
        assert_eq!(at(2028, 12, 31, 12).1, 365.5 / 366.0);
    }

    #[test]
    fn render_shows_settings_hint_by_default() {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mode = ClockMode::new();
        let ctx = RenderContext::for_test();

        terminal.draw(|frame| mode.render(frame, &ctx)).unwrap();

        assert!(contains_text(terminal.backend(), "[s] settings"));
    }

    #[test]
    fn render_hides_settings_hint_in_screensaver_mode() {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mode = ClockMode::new();
        let mut ctx = RenderContext::for_test();
        ctx.screensaver_mode = true;

        terminal.draw(|frame| mode.render(frame, &ctx)).unwrap();

        assert!(!contains_text(terminal.backend(), "[s] settings"));
    }

    #[test]
    fn render_minimal_view_shows_only_centered_clock() {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mode = ClockMode::new();
        let mut ctx = RenderContext::for_test();
        ctx.config.minimal_mode = true;
        ctx.sunrise_sunset = Some(("06:00".into(), "18:00".into()));
        let date = Local::now().format("%A, %B %-d, %Y").to_string();

        terminal.draw(|frame| mode.render(frame, &ctx)).unwrap();

        let backend = terminal.backend();
        assert!(!contains_text(backend, &date));
        assert!(!contains_text(backend, "Sunrise"));
        assert!(!contains_text(backend, "Day"));
        assert!(!contains_text(backend, "Year"));
        assert!(!contains_text(backend, "[s] settings"));

        let rows = occupied_rows(backend);
        assert!(!rows.is_empty());
        let top_padding = rows[0];
        let bottom_padding = 39 - rows[rows.len() - 1];
        assert!(top_padding.abs_diff(bottom_padding) <= 1);
    }

    fn occupied_rows(backend: &TestBackend) -> Vec<u16> {
        let buffer = backend.buffer();
        let area = buffer.area;
        (area.top()..area.bottom())
            .filter(|&y| {
                (area.left()..area.right())
                    .any(|x| buffer.cell((x, y)).is_some_and(|cell| cell.symbol() != " "))
            })
            .collect()
    }
}
