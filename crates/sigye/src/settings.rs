//! Settings dialog widget for configuring the clock.

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
use sigye_core::{AnimationSpeed, AnimationStyle, BackgroundStyle, ColorTheme, TimeFormat};

use crate::dialog::{centered_rect, dialog_block};
use crate::modes::timer;
use crate::render::{FooterAction, FooterButton, footer_action_at, footer_layout};

/// The settings field currently being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsField {
    #[default]
    Font,
    Color,
    TimeFormat,
    ShowSeconds,
    Animation,
    Speed,
    Background,
    ColonBlink,
    PomodoroWork,
    PomodoroBreak,
    PomodoroLongBreak,
    PomodoroSound,
    DesktopNotifications,
    TimerDuration,
}

/// Common Pomodoro work durations cycled through in the settings dialog (minutes).
const POMODORO_WORK_MINS: &[u32] = &[15, 20, 25, 30, 45, 50, 60];
/// Common Pomodoro break durations cycled through in the settings dialog (minutes).
const POMODORO_BREAK_MINS: &[u32] = &[3, 5, 10, 15];
/// Common Pomodoro long break durations cycled through in the settings dialog (minutes).
const POMODORO_LONG_BREAK_MINS: &[u32] = &[10, 15, 20, 30];

/// Step to the next value in the ascending list `values` above `current` (or below
/// it when `forward` is false), wrapping around at either end. A `current` that is
/// not in the list, such as one set in the config file, steps to its neighbor.
fn step_value(values: &[u32], current: u32, forward: bool) -> u32 {
    if forward {
        values
            .iter()
            .copied()
            .find(|&v| v > current)
            .unwrap_or(values[0])
    } else {
        let below = values.iter().copied().rev().find(|&v| v < current);
        below.unwrap_or(values[values.len() - 1])
    }
}

/// A row in the settings dialog layout.
enum RowKind {
    Header(&'static str),
    Field(SettingsField),
    Spacer,
}

#[derive(Clone, Copy)]
struct DialogTextColors {
    dim: Color,
    muted: Color,
}

struct SettingsAreas {
    dialog_area: Rect,
    content_area: Rect,
    help_area: Rect,
}

fn settings_areas(area: Rect, total_content_rows: u16) -> SettingsAreas {
    let dialog_width = 50.min(area.width.saturating_sub(4));
    let dialog_height = (total_content_rows + 5).min(area.height.saturating_sub(2));
    let dialog_area = centered_rect(area, dialog_width, dialog_height);
    let inner_area = dialog_block(" Settings ", Color::Reset).inner(dialog_area);
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner_area);

    SettingsAreas {
        dialog_area,
        content_area: Rect::new(
            chunks[1].x + 2,
            chunks[1].y,
            chunks[1].width.saturating_sub(4),
            chunks[1].height,
        ),
        help_area: chunks[3],
    }
}

fn settings_footer_buttons(area: Rect) -> Vec<FooterButton> {
    footer_layout(
        area,
        &[
            FooterAction::new(KeyCode::Enter, "Enter", "save"),
            FooterAction::new(KeyCode::Esc, "Esc", "cancel"),
        ],
    )
}

/// The values the settings dialog edits.
#[derive(Debug, Clone, Copy)]
pub struct SettingsSnapshot {
    /// Index into the dialog's `available_fonts`.
    pub font_index: usize,
    pub color_theme: ColorTheme,
    pub time_format: TimeFormat,
    pub animation_style: AnimationStyle,
    pub animation_speed: AnimationSpeed,
    pub background_style: BackgroundStyle,
    pub colon_blink: bool,
    pub show_seconds: bool,
    pub pomodoro_work_mins: u32,
    pub pomodoro_break_mins: u32,
    pub pomodoro_long_break_mins: u32,
    pub pomodoro_sound: bool,
    pub desktop_notifications: bool,
    pub timer_duration_mins: u32,
}

/// Settings dialog state.
#[derive(Debug)]
pub struct SettingsDialog {
    /// Whether the dialog is visible.
    pub visible: bool,
    /// Currently selected field.
    pub selected_field: SettingsField,
    /// Scroll offset for vertical scrolling.
    scroll_offset: u16,
    /// List of available font names.
    pub available_fonts: Vec<String>,
    /// The values being edited.
    pub values: SettingsSnapshot,
    /// The values when the dialog opened (for cancel/revert).
    original: SettingsSnapshot,
}

impl SettingsDialog {
    /// Create a new settings dialog.
    pub fn new(available_fonts: Vec<String>) -> Self {
        let values = SettingsSnapshot {
            font_index: 0,
            color_theme: ColorTheme::default(),
            time_format: TimeFormat::default(),
            animation_style: AnimationStyle::default(),
            animation_speed: AnimationSpeed::default(),
            background_style: BackgroundStyle::default(),
            colon_blink: false,
            show_seconds: true,
            pomodoro_work_mins: 25,
            pomodoro_break_mins: 5,
            pomodoro_long_break_mins: 15,
            pomodoro_sound: true,
            desktop_notifications: true,
            timer_duration_mins: 5,
        };
        Self {
            visible: false,
            selected_field: SettingsField::default(),
            scroll_offset: 0,
            available_fonts,
            values,
            original: values,
        }
    }

    /// Open the dialog on `values`, showing the font called `font_name`.
    pub fn open(&mut self, font_name: &str, values: SettingsSnapshot) {
        self.visible = true;
        self.selected_field = SettingsField::default();
        self.scroll_offset = 0;
        let font_index = self
            .available_fonts
            .iter()
            .position(|f| f == font_name)
            .unwrap_or(0);
        self.values = SettingsSnapshot {
            font_index,
            ..values
        };
        self.original = self.values;
    }

    /// Close without saving.
    pub fn close(&mut self) {
        self.visible = false;
    }

    /// Get the snapshot of values taken when the dialog opened (for reverting on cancel).
    pub fn original(&self) -> &SettingsSnapshot {
        &self.original
    }

    /// Get original font name (for reverting on cancel).
    pub fn original_font(&self) -> &str {
        self.available_fonts
            .get(self.original.font_index)
            .map(String::as_str)
            .unwrap_or("Standard")
    }

    /// Get settings fields in their visible section layout order.
    fn field_order() -> Vec<SettingsField> {
        Self::section_layout()
            .into_iter()
            .filter_map(|row| match row {
                RowKind::Field(field) => Some(field),
                RowKind::Header(_) | RowKind::Spacer => None,
            })
            .collect()
    }

    /// Move to next field and ensure it's visible.
    pub fn next_field(&mut self) {
        let fields = Self::field_order();
        let idx = fields
            .iter()
            .position(|field| *field == self.selected_field)
            .unwrap_or(0);
        self.selected_field = fields[(idx + 1) % fields.len()];
    }

    /// Move to previous field and ensure it's visible.
    pub fn prev_field(&mut self) {
        let fields = Self::field_order();
        let idx = fields
            .iter()
            .position(|field| *field == self.selected_field)
            .unwrap_or(0);
        self.selected_field = fields[(idx + fields.len() - 1) % fields.len()];
    }

    /// Get the section layout: ordered list of rows (headers, fields, spacers).
    fn section_layout() -> Vec<RowKind> {
        vec![
            RowKind::Header("Clock"),
            RowKind::Field(SettingsField::Font),
            RowKind::Field(SettingsField::Color),
            RowKind::Field(SettingsField::TimeFormat),
            RowKind::Field(SettingsField::ShowSeconds),
            RowKind::Field(SettingsField::ColonBlink),
            RowKind::Spacer,
            RowKind::Header("Animation"),
            RowKind::Field(SettingsField::Animation),
            RowKind::Field(SettingsField::Speed),
            RowKind::Field(SettingsField::Background),
            RowKind::Spacer,
            RowKind::Header("Pomodoro"),
            RowKind::Field(SettingsField::PomodoroWork),
            RowKind::Field(SettingsField::PomodoroBreak),
            RowKind::Field(SettingsField::PomodoroLongBreak),
            RowKind::Field(SettingsField::PomodoroSound),
            RowKind::Field(SettingsField::DesktopNotifications),
            RowKind::Spacer,
            RowKind::Header("Timer"),
            RowKind::Field(SettingsField::TimerDuration),
        ]
    }

    /// Get the row index of the currently selected field in the section layout.
    fn selected_field_row_index(&self) -> usize {
        Self::section_layout()
            .iter()
            .position(|row| matches!(row, RowKind::Field(f) if *f == self.selected_field))
            .unwrap_or(0)
    }

    /// Adjust scroll_offset so the selected field is within the visible window.
    fn ensure_visible(&mut self, visible_rows: u16) {
        let row_idx = self.selected_field_row_index() as u16;
        // Scroll up if selected field is above the visible window
        if row_idx < self.scroll_offset {
            self.scroll_offset = row_idx;
        }
        // Scroll down if selected field is below the visible window
        if row_idx >= self.scroll_offset + visible_rows {
            self.scroll_offset = row_idx.saturating_sub(visible_rows.saturating_sub(1));
        }
    }

    fn move_selection_clamped(&mut self, delta: i32) {
        let fields = Self::field_order();
        let index = fields
            .iter()
            .position(|field| *field == self.selected_field)
            .unwrap_or(0) as i32;
        let next = (index + delta).clamp(0, fields.len() as i32 - 1) as usize;
        self.selected_field = fields[next];
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> Option<KeyCode> {
        let rows = Self::section_layout();
        let areas = settings_areas(area, rows.len() as u16);
        match mouse.kind {
            MouseEventKind::ScrollUp => self.move_selection_clamped(-1),
            MouseEventKind::ScrollDown => self.move_selection_clamped(1),
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(key) = footer_action_at(
                    &settings_footer_buttons(areas.help_area),
                    mouse.column,
                    mouse.row,
                ) {
                    return Some(key);
                }
                if areas
                    .content_area
                    .contains((mouse.column, mouse.row).into())
                {
                    let row_index =
                        self.scroll_offset + mouse.row.saturating_sub(areas.content_area.y);
                    if let Some(RowKind::Field(field)) = rows.get(row_index as usize) {
                        self.selected_field = *field;
                        let row_area =
                            Rect::new(areas.content_area.x, mouse.row, areas.content_area.width, 1);
                        let (_, _, enabled) = self.field_label_value(*field);
                        let (left, right) = self.field_arrow_areas(*field, row_area);
                        if enabled && left.contains((mouse.column, mouse.row).into()) {
                            return Some(KeyCode::Left);
                        }
                        if enabled && right.contains((mouse.column, mouse.row).into()) {
                            return Some(KeyCode::Right);
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }

    /// Select next value for current field.
    pub fn next_value(&mut self) {
        match self.selected_field {
            SettingsField::Font => {
                if !self.available_fonts.is_empty() {
                    self.values.font_index =
                        (self.values.font_index + 1) % self.available_fonts.len();
                }
            }
            SettingsField::Color => {
                self.values.color_theme = self.values.color_theme.next();
            }
            SettingsField::TimeFormat => {
                self.values.time_format = self.values.time_format.toggle();
            }
            SettingsField::ShowSeconds => {
                self.values.show_seconds = !self.values.show_seconds;
            }
            SettingsField::Animation => {
                self.values.animation_style = self.values.animation_style.next();
            }
            SettingsField::Speed => {
                self.values.animation_speed = self.values.animation_speed.next();
            }
            SettingsField::Background => {
                self.values.background_style = self.values.background_style.next();
            }
            SettingsField::ColonBlink => {
                self.values.colon_blink = !self.values.colon_blink;
            }
            SettingsField::PomodoroWork => {
                self.values.pomodoro_work_mins =
                    step_value(POMODORO_WORK_MINS, self.values.pomodoro_work_mins, true);
            }
            SettingsField::PomodoroBreak => {
                self.values.pomodoro_break_mins =
                    step_value(POMODORO_BREAK_MINS, self.values.pomodoro_break_mins, true);
            }
            SettingsField::PomodoroLongBreak => {
                self.values.pomodoro_long_break_mins = step_value(
                    POMODORO_LONG_BREAK_MINS,
                    self.values.pomodoro_long_break_mins,
                    true,
                );
            }
            SettingsField::PomodoroSound => {
                self.values.pomodoro_sound = !self.values.pomodoro_sound;
            }
            SettingsField::DesktopNotifications => {
                self.values.desktop_notifications = !self.values.desktop_notifications;
            }
            SettingsField::TimerDuration => {
                self.values.timer_duration_mins =
                    timer::clamp_mins(self.values.timer_duration_mins + 1);
            }
        }
    }

    /// Select previous value for current field.
    pub fn prev_value(&mut self) {
        match self.selected_field {
            SettingsField::Font => {
                if !self.available_fonts.is_empty() {
                    self.values.font_index = if self.values.font_index == 0 {
                        self.available_fonts.len() - 1
                    } else {
                        self.values.font_index - 1
                    };
                }
            }
            SettingsField::Color => {
                self.values.color_theme = self.values.color_theme.prev();
            }
            SettingsField::TimeFormat => {
                self.values.time_format = self.values.time_format.toggle();
            }
            SettingsField::ShowSeconds => {
                self.values.show_seconds = !self.values.show_seconds;
            }
            SettingsField::Animation => {
                self.values.animation_style = self.values.animation_style.prev();
            }
            SettingsField::Speed => {
                self.values.animation_speed = self.values.animation_speed.prev();
            }
            SettingsField::Background => {
                self.values.background_style = self.values.background_style.prev();
            }
            SettingsField::ColonBlink => {
                self.values.colon_blink = !self.values.colon_blink;
            }
            SettingsField::PomodoroWork => {
                self.values.pomodoro_work_mins =
                    step_value(POMODORO_WORK_MINS, self.values.pomodoro_work_mins, false);
            }
            SettingsField::PomodoroBreak => {
                self.values.pomodoro_break_mins =
                    step_value(POMODORO_BREAK_MINS, self.values.pomodoro_break_mins, false);
            }
            SettingsField::PomodoroLongBreak => {
                self.values.pomodoro_long_break_mins = step_value(
                    POMODORO_LONG_BREAK_MINS,
                    self.values.pomodoro_long_break_mins,
                    false,
                );
            }
            SettingsField::PomodoroSound => {
                self.values.pomodoro_sound = !self.values.pomodoro_sound;
            }
            SettingsField::DesktopNotifications => {
                self.values.desktop_notifications = !self.values.desktop_notifications;
            }
            SettingsField::TimerDuration => {
                self.values.timer_duration_mins =
                    timer::clamp_mins(self.values.timer_duration_mins.saturating_sub(1));
            }
        }
    }

    /// Get currently selected font name.
    pub fn selected_font(&self) -> &str {
        self.available_fonts
            .get(self.values.font_index)
            .map(String::as_str)
            .unwrap_or("Standard")
    }

    /// Render the settings dialog.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        accent_color: Color,
        dim: Color,
        muted: Color,
    ) {
        if !self.visible {
            return;
        }
        let text_colors = DialogTextColors { dim, muted };

        let layout = Self::section_layout();
        let total_content_rows = layout.len() as u16;
        let areas = settings_areas(area, total_content_rows);
        let dialog_area = areas.dialog_area;

        // Clear the area behind the dialog
        frame.render_widget(Clear, dialog_area);

        // Create block with border and explicit colors for light theme support
        let block = dialog_block(" Settings ", accent_color);
        frame.render_widget(block, dialog_area);
        let content_area = areas.content_area;
        let visible_rows = content_area.height;

        // Ensure selected field is visible (adjust scroll)
        self.ensure_visible(visible_rows);

        // Determine if we need scroll indicators
        let can_scroll_up = self.scroll_offset > 0;
        let can_scroll_down = total_content_rows > self.scroll_offset + visible_rows;

        // Render content rows within the visible scroll window
        for (row_idx, row) in layout.iter().enumerate() {
            let row_idx = row_idx as u16;
            if row_idx < self.scroll_offset {
                continue;
            }
            let visible_y = row_idx - self.scroll_offset;
            if visible_y >= visible_rows {
                break;
            }

            let row_area = Rect::new(
                content_area.x,
                content_area.y + visible_y,
                content_area.width,
                1,
            );

            match row {
                RowKind::Header(name) => {
                    let header = self.render_section_header(name, accent_color);
                    frame.render_widget(
                        Paragraph::new(header).alignment(Alignment::Center),
                        row_area,
                    );
                }
                RowKind::Field(field) => {
                    let line = self.render_field_for(*field, accent_color, text_colors);
                    frame
                        .render_widget(Paragraph::new(line).alignment(Alignment::Center), row_area);
                }
                RowKind::Spacer => {} // Empty row
            }
        }

        // Render scroll indicators over first/last content rows
        if can_scroll_up {
            let indicator = Line::from(Span::styled("  ▲  ", Style::default().fg(accent_color)));
            let indicator_area = Rect::new(
                content_area.x + content_area.width.saturating_sub(6),
                content_area.y,
                6,
                1,
            );
            frame.render_widget(
                Paragraph::new(indicator).alignment(Alignment::Right),
                indicator_area,
            );
        }
        if can_scroll_down {
            let indicator = Line::from(Span::styled("  ▼  ", Style::default().fg(accent_color)));
            let indicator_area = Rect::new(
                content_area.x + content_area.width.saturating_sub(6),
                content_area.y + visible_rows.saturating_sub(1),
                6,
                1,
            );
            frame.render_widget(
                Paragraph::new(indicator).alignment(Alignment::Right),
                indicator_area,
            );
        }

        for button in settings_footer_buttons(areas.help_area) {
            let help = Line::from(vec![
                Span::styled(
                    format!("[{}]", button.action.key_label),
                    Style::default().fg(accent_color).bold(),
                ),
                Span::styled(
                    format!(" {}", button.action.label),
                    Style::default().fg(muted),
                ),
            ]);
            frame.render_widget(Paragraph::new(help), button.area);
        }
    }

    /// Render a section header line.
    fn render_section_header(&self, name: &str, accent_color: Color) -> Line<'static> {
        Line::from(Span::styled(
            format!("── {name} ──"),
            Style::default().fg(accent_color).bold(),
        ))
    }

    /// Render the appropriate field line for a given SettingsField.
    fn render_field_for(
        &self,
        field: SettingsField,
        accent_color: Color,
        text_colors: DialogTextColors,
    ) -> Line<'static> {
        let selected = self.selected_field == field;
        let (label, value, enabled) = self.field_label_value(field);
        self.render_field_with_style(label, &value, selected, accent_color, enabled, text_colors)
    }

    fn field_label_value(&self, field: SettingsField) -> (&'static str, String, bool) {
        match field {
            SettingsField::Font => ("Font", self.selected_font().to_string(), true),
            SettingsField::Color => (
                "Color",
                self.values.color_theme.display_name().to_string(),
                true,
            ),
            SettingsField::TimeFormat => (
                "Format",
                match self.values.time_format {
                    TimeFormat::TwentyFourHour => "24-hour",
                    TimeFormat::TwelveHour => "12-hour",
                }
                .to_string(),
                true,
            ),
            SettingsField::ShowSeconds => (
                "Seconds",
                if self.values.show_seconds {
                    "On"
                } else {
                    "Off"
                }
                .to_string(),
                true,
            ),
            SettingsField::ColonBlink => (
                "Colon Blink",
                if self.values.colon_blink { "On" } else { "Off" }.to_string(),
                true,
            ),
            SettingsField::Animation => (
                "Animation",
                self.values.animation_style.display_name().to_string(),
                true,
            ),
            SettingsField::Speed => (
                "Speed",
                self.values.animation_speed.display_name().to_string(),
                self.values.animation_style != AnimationStyle::None,
            ),
            SettingsField::Background => (
                "Background",
                self.values.background_style.display_name().to_string(),
                true,
            ),
            SettingsField::PomodoroWork => (
                "Work",
                format!("{} min", self.values.pomodoro_work_mins),
                true,
            ),
            SettingsField::PomodoroBreak => (
                "Break",
                format!("{} min", self.values.pomodoro_break_mins),
                true,
            ),
            SettingsField::PomodoroLongBreak => (
                "Long Break",
                format!("{} min", self.values.pomodoro_long_break_mins),
                true,
            ),
            SettingsField::PomodoroSound => (
                "Sound",
                if self.values.pomodoro_sound {
                    "On"
                } else {
                    "Off"
                }
                .to_string(),
                true,
            ),
            SettingsField::DesktopNotifications => (
                "Notifications",
                if self.values.desktop_notifications {
                    "On"
                } else {
                    "Off"
                }
                .to_string(),
                true,
            ),
            SettingsField::TimerDuration => (
                "Duration",
                format!("{} min", self.values.timer_duration_mins),
                true,
            ),
        }
    }

    fn field_arrow_areas(&self, field: SettingsField, row_area: Rect) -> (Rect, Rect) {
        let (label, value, _) = self.field_label_value(field);
        let text_width = (label.chars().count() + value.chars().count() + 8) as u16;
        let start_x = row_area.x + row_area.width.saturating_sub(text_width) / 2;
        (
            Rect::new(start_x + label.chars().count() as u16 + 4, row_area.y, 1, 1),
            Rect::new(start_x + text_width.saturating_sub(1), row_area.y, 1, 1),
        )
    }

    /// Render a single settings field line.
    fn render_field(
        &self,
        label: &str,
        value: &str,
        selected: bool,
        accent_color: Color,
        muted: Color,
    ) -> Line<'static> {
        if selected {
            let arrow_style = Style::default().fg(accent_color).bold();
            let value_style = Style::default().fg(accent_color).bold();
            let label_style = Style::default().fg(accent_color);
            Line::from(vec![
                Span::styled(String::from("► "), arrow_style),
                Span::styled(format!("{label}: "), label_style),
                Span::styled(String::from("◀ "), arrow_style),
                Span::styled(value.to_string(), value_style),
                Span::styled(String::from(" ▶"), arrow_style),
            ])
        } else {
            let label_style = Style::default().fg(muted);
            let value_style = Style::default().fg(Color::White);
            let arrow_style = Style::default().fg(muted);
            Line::from(vec![
                Span::styled(String::from("  "), Style::default()),
                Span::styled(format!("{label}: "), label_style),
                Span::styled(String::from("◀ "), arrow_style),
                Span::styled(value.to_string(), value_style),
                Span::styled(String::from(" ▶"), arrow_style),
            ])
        }
    }

    /// Render a single settings field line with enabled/disabled state.
    fn render_field_with_style(
        &self,
        label: &str,
        value: &str,
        selected: bool,
        accent_color: Color,
        enabled: bool,
        text_colors: DialogTextColors,
    ) -> Line<'static> {
        if !enabled {
            // Grayed out when disabled - no arrows
            let gray = Style::default().fg(text_colors.dim);
            return Line::from(vec![
                Span::styled(String::from("  "), Style::default()),
                Span::styled(format!("{label}: "), gray),
                Span::styled(value.to_string(), gray),
            ]);
        }

        self.render_field(label, value, selected, accent_color, text_colors.muted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::test_helpers::color_of_text;
    use ratatui::{Terminal, backend::TestBackend};

    fn click(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }
    }

    fn scroll_down() -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }
    }

    #[test]
    fn render_uses_dim_and_muted_for_secondary_text() {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        let mut dialog = SettingsDialog::new(vec!["Standard".into()]);
        let values = SettingsSnapshot {
            color_theme: ColorTheme::Cyan,
            time_format: TimeFormat::TwentyFourHour,
            animation_style: AnimationStyle::None,
            animation_speed: AnimationSpeed::Medium,
            background_style: BackgroundStyle::None,
            colon_blink: true,
            ..dialog.values
        };
        dialog.open("Standard", values);
        let accent = Color::Red;
        let dim = Color::Rgb(10, 20, 30);
        let muted = Color::Rgb(40, 50, 60);

        terminal
            .draw(|frame| dialog.render(frame, frame.area(), accent, dim, muted))
            .unwrap();

        let backend = terminal.backend();
        assert_eq!(color_of_text(backend, "Color: "), Some(muted));
        assert_eq!(color_of_text(backend, "Speed: "), Some(dim));
        assert_eq!(color_of_text(backend, " save"), Some(muted));
        assert_eq!(color_of_text(backend, "Cyan"), Some(Color::White));
    }

    #[test]
    fn render_survives_a_terminal_too_short_for_any_settings_row() {
        let mut terminal = Terminal::new(TestBackend::new(80, 6)).unwrap();
        let mut dialog = dialog_at(SettingsField::TimerDuration);
        dialog.visible = true;

        terminal
            .draw(|frame| dialog.render(frame, frame.area(), Color::Red, Color::Gray, Color::Gray))
            .unwrap();
    }

    /// Regression property for presets that jumped to a fixed default: from every
    /// current value, in or out of the list, stepping lands on the nearest preset
    /// in that direction and wraps at the ends, so repeated steps visit them all.
    #[test]
    fn stepping_moves_to_the_neighboring_preset_and_wraps() {
        for presets in [
            POMODORO_WORK_MINS,
            POMODORO_BREAK_MINS,
            POMODORO_LONG_BREAK_MINS,
        ] {
            assert!(
                presets.is_sorted_by(|a, b| a < b),
                "{presets:?} must ascend"
            );
            let (first, last) = (presets[0], presets[presets.len() - 1]);
            for current in (0..=200).chain([u32::MAX]) {
                let above = presets.iter().copied().find(|&v| v > current);
                let below = presets.iter().copied().rfind(|&v| v < current);
                assert_eq!(step_value(presets, current, true), above.unwrap_or(first));
                assert_eq!(step_value(presets, current, false), below.unwrap_or(last));

                let mut up = current;
                let mut down = current;
                let mut seen_up = Vec::new();
                let mut seen_down = Vec::new();
                for _ in presets {
                    up = step_value(presets, up, true);
                    down = step_value(presets, down, false);
                    seen_up.push(up);
                    seen_down.push(down);
                }
                seen_up.sort_unstable();
                seen_down.sort_unstable();
                assert_eq!(seen_up, presets);
                assert_eq!(seen_down, presets);
            }
        }
    }

    fn dialog_at(field: SettingsField) -> SettingsDialog {
        let mut dialog = SettingsDialog::new(vec![String::from("Standard")]);
        dialog.selected_field = field;
        dialog
    }

    /// Regression property for navigation that followed the declaration order
    /// rather than the screen: Down moves the selection marker to the next row
    /// drawn below it for every field, wraps from the last to the first, and Up
    /// retraces exactly the same rows.
    #[test]
    fn navigation_moves_through_the_fields_in_the_order_they_are_drawn() {
        let fields = SettingsDialog::field_order();
        let _every_field_is_listed = |field: SettingsField| match field {
            SettingsField::Font
            | SettingsField::Color
            | SettingsField::TimeFormat
            | SettingsField::ShowSeconds
            | SettingsField::Animation
            | SettingsField::Speed
            | SettingsField::Background
            | SettingsField::ColonBlink
            | SettingsField::PomodoroWork
            | SettingsField::PomodoroBreak
            | SettingsField::PomodoroLongBreak
            | SettingsField::PomodoroSound
            | SettingsField::DesktopNotifications
            | SettingsField::TimerDuration => (),
        };
        assert_eq!(fields.len(), 14);
        for (i, field) in fields.iter().enumerate() {
            assert!(!fields[..i].contains(field), "{field:?} is laid out twice");
        }

        let mut terminal = Terminal::new(TestBackend::new(80, 40)).unwrap();
        let mut dialog = dialog_at(SettingsField::Font);
        dialog.visible = true;
        dialog.values.animation_style = AnimationStyle::Wave;
        let mut marker_row = |dialog: &mut SettingsDialog| {
            terminal
                .draw(|frame| {
                    dialog.render(frame, frame.area(), Color::Red, Color::Gray, Color::Gray)
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let rows: Vec<u16> = (0..40)
                .filter(|&y| (0..80).any(|x| buffer[(x, y)].symbol() == "\u{25ba}"))
                .collect();
            assert_eq!(rows.len(), 1, "one row is marked as selected");
            rows[0]
        };

        let mut rows = vec![marker_row(&mut dialog)];
        for _ in 1..fields.len() {
            dialog.next_field();
            rows.push(marker_row(&mut dialog));
        }
        assert!(rows.is_sorted_by(|above, below| above < below), "{rows:?}");
        dialog.next_field();
        assert_eq!(marker_row(&mut dialog), rows[0]);

        for &row in rows.iter().rev() {
            dialog.prev_field();
            assert_eq!(marker_row(&mut dialog), row);
        }
    }

    #[test]
    fn clicking_a_settings_arrow_selects_and_changes_that_field() {
        let mut dialog = dialog_at(SettingsField::Font);
        dialog.visible = true;
        let area = Rect::new(0, 0, 80, 30);
        let areas = settings_areas(area, SettingsDialog::section_layout().len() as u16);
        let row_index = SettingsDialog::section_layout()
            .iter()
            .position(|row| matches!(row, RowKind::Field(SettingsField::Color)))
            .unwrap() as u16;
        let row_area = Rect::new(
            areas.content_area.x,
            areas.content_area.y + row_index,
            areas.content_area.width,
            1,
        );
        let (_, right) = dialog.field_arrow_areas(SettingsField::Color, row_area);

        let key = dialog.handle_mouse(click(right.x, right.y), area);

        assert_eq!(dialog.selected_field, SettingsField::Color);
        assert_eq!(key, Some(KeyCode::Right));
    }

    #[test]
    fn clicking_save_returns_enter() {
        let mut dialog = dialog_at(SettingsField::Font);
        dialog.visible = true;
        let area = Rect::new(0, 0, 80, 30);
        let areas = settings_areas(area, SettingsDialog::section_layout().len() as u16);
        let buttons = settings_footer_buttons(areas.help_area);

        let key = dialog.handle_mouse(click(buttons[0].area.x, buttons[0].area.y), area);

        assert_eq!(key, Some(KeyCode::Enter));
    }

    /// The wheel moves one field per step and stops at either end, from every field.
    #[test]
    fn settings_wheel_moves_selection_without_wrapping() {
        let fields = SettingsDialog::field_order();
        let area = Rect::new(0, 0, 80, 30);
        let scroll_up = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            ..scroll_down()
        };
        for (index, &field) in fields.iter().enumerate() {
            let mut dialog = dialog_at(field);
            dialog.handle_mouse(scroll_down(), area);
            assert_eq!(
                dialog.selected_field,
                fields[(index + 1).min(fields.len() - 1)]
            );

            let mut dialog = dialog_at(field);
            dialog.handle_mouse(scroll_up, area);
            assert_eq!(dialog.selected_field, fields[index.saturating_sub(1)]);
        }
    }
}
