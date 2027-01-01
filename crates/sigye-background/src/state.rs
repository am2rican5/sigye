//! Background animation state management.

use ratatui::Frame;
use sigye_core::{AnimationSpeed, BackgroundStyle, SystemMetrics};

use crate::animations::{Cell, fill, matrix, reactive, sakura, stateless, weather};

/// Background animation state.
#[derive(Debug)]
pub struct BackgroundState {
    /// Matrix rain column states.
    matrix_columns: Vec<matrix::MatrixColumn>,
    /// Snowfall column states.
    snow_columns: Vec<weather::SnowColumn>,
    /// Rain column states (for Rainy background).
    rain_columns: Vec<weather::RainColumn>,
    /// Storm state (for Stormy background).
    storm_state: Option<weather::StormState>,
    /// Wind streak states (for Windy background).
    wind_streaks: Vec<weather::WindStreak>,
    /// Cherry blossom petal states.
    petals: Vec<sakura::Petal>,
    /// Last known terminal width.
    last_width: u16,
    /// Last known terminal height.
    last_height: u16,
    /// Last update time in milliseconds.
    last_update_ms: u64,
    /// Seed captured at initialization for randomness.
    init_seed: u64,
}

impl Default for BackgroundState {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundState {
    /// Create a new background state.
    pub fn new() -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};

        // Capture system time as seed for randomness
        let init_seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);

        Self {
            matrix_columns: Vec::new(),
            snow_columns: Vec::new(),
            rain_columns: Vec::new(),
            storm_state: None,
            wind_streaks: Vec::new(),
            petals: Vec::new(),
            last_width: 0,
            last_height: 0,
            last_update_ms: 0,
            init_seed,
        }
    }

    /// Render the background to the frame.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        style: BackgroundStyle,
        elapsed_ms: u64,
        speed: AnimationSpeed,
        metrics: Option<&SystemMetrics>,
    ) {
        if style == BackgroundStyle::None {
            return;
        }

        let area = frame.area();
        let width = area.width;
        let height = area.height;
        if area.is_empty() {
            // Nothing to draw, and the stateful animations take sizes modulo width/height.
            return;
        }

        // Handle reactive backgrounds separately
        if style.is_reactive() {
            if let Some(m) = metrics {
                self.render_reactive(frame, style, elapsed_ms, speed, m);
            }
            return;
        }

        // Animation state is sized to the terminal. On a resize drop all of it, not
        // just the current style's: a style that was hidden during the resize must
        // not come back with columns for the old size.
        if width != self.last_width || height != self.last_height {
            *self = Self {
                last_width: width,
                last_height: height,
                last_update_ms: self.last_update_ms,
                init_seed: self.init_seed,
                ..Self::new()
            };
        }

        match style {
            BackgroundStyle::MatrixRain if self.matrix_columns.is_empty() => {
                self.matrix_columns = matrix::init_columns(width, height);
            }
            BackgroundStyle::Snowfall if self.snow_columns.is_empty() => {
                self.snow_columns = weather::init_snow_columns(width, height, self.init_seed);
            }
            BackgroundStyle::Rainy if self.rain_columns.is_empty() => {
                self.rain_columns = weather::init_rain_columns(width, height, self.init_seed);
            }
            BackgroundStyle::Stormy if self.storm_state.is_none() => {
                self.storm_state = Some(weather::init_storm(width, height, self.init_seed));
            }
            BackgroundStyle::Windy if self.wind_streaks.is_empty() => {
                self.wind_streaks = weather::init_wind_streaks(width, height, self.init_seed);
            }
            BackgroundStyle::CherryBlossom if self.petals.is_empty() => {
                self.petals = sakura::init_petals(width, height, self.init_seed);
            }
            _ => {}
        }

        // Calculate delta time for stateful animations
        let delta_ms = elapsed_ms.saturating_sub(self.last_update_ms);
        self.last_update_ms = elapsed_ms;

        // Update animation states
        if style == BackgroundStyle::MatrixRain {
            matrix::update(&mut self.matrix_columns, delta_ms, height, speed);
        }
        if style == BackgroundStyle::Snowfall {
            weather::update_snow(&mut self.snow_columns, delta_ms, height, speed);
        }
        // Weather animation updates
        if style == BackgroundStyle::Rainy {
            weather::update_rain(&mut self.rain_columns, delta_ms, height, speed);
        }
        if style == BackgroundStyle::Stormy
            && let Some(ref mut storm) = self.storm_state
        {
            weather::update_storm(storm, elapsed_ms, delta_ms, height, speed);
        }
        if style == BackgroundStyle::Windy {
            weather::update_wind(&mut self.wind_streaks, delta_ms, width, height, speed);
        }
        if style == BackgroundStyle::CherryBlossom {
            sakura::update_petals(&mut self.petals, delta_ms, width, height, speed);
        }

        match style {
            // ponytail: plot each petal or streak rather than search them all for
            // every cell. Plotted last to first, so the first in the list still wins
            // a shared cell.
            BackgroundStyle::CherryBlossom => {
                fill(frame, |_, _| None);
                let buf = frame.buffer_mut();
                for (x, y, ch, color) in self.petals.iter().rev().filter_map(sakura::petal_cell) {
                    if x >= 0 && x < i32::from(width) && y < i32::from(height) {
                        buf[(area.x + x as u16, area.y + y as u16)]
                            .set_char(ch)
                            .set_fg(color);
                    }
                }
            }
            BackgroundStyle::Windy => {
                fill(frame, |_, _| None);
                let buf = frame.buffer_mut();
                for streak in self.wind_streaks.iter().rev().filter(|s| s.y < height) {
                    for x in 0..width {
                        if let Some((ch, color)) = weather::wind_cell(streak, x, elapsed_ms) {
                            buf[(area.x + x, area.y + streak.y)]
                                .set_char(ch)
                                .set_fg(color);
                        }
                    }
                }
            }
            _ => fill(frame, |x, y| {
                self.render_char(x, y, width, height, style, elapsed_ms, speed)
            }),
        }
    }

    /// Render a single background character at the given position.
    #[allow(clippy::too_many_arguments)]
    fn render_char(
        &self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        style: BackgroundStyle,
        elapsed_ms: u64,
        speed: AnimationSpeed,
    ) -> Cell {
        match style {
            BackgroundStyle::Starfield => stateless::render_starfield_char(x, y, elapsed_ms, speed),
            BackgroundStyle::MatrixRain => matrix::render_char(&self.matrix_columns, x, y),
            BackgroundStyle::GradientWave => {
                stateless::render_gradient_char(x, y, width, height, elapsed_ms, speed)
            }
            BackgroundStyle::Snowfall => {
                weather::render_snow_char(&self.snow_columns, x, y, elapsed_ms)
            }
            BackgroundStyle::Frost => {
                stateless::render_frost_char(x, y, width, height, elapsed_ms, speed)
            }
            BackgroundStyle::Aurora => {
                stateless::render_aurora_char(x, y, width, height, elapsed_ms, speed)
            }
            // Weather backgrounds
            BackgroundStyle::Sunny => {
                weather::render_sunny_char(x, y, width, height, elapsed_ms, speed)
            }
            BackgroundStyle::Rainy => weather::render_rain_char(&self.rain_columns, x, y),
            BackgroundStyle::Stormy => {
                let storm = self.storm_state.as_ref()?;
                weather::render_storm_char(storm, x, y)
            }
            BackgroundStyle::Cloudy => {
                weather::render_cloudy_char(x, y, width, height, elapsed_ms, speed)
            }
            BackgroundStyle::Foggy => {
                weather::render_foggy_char(x, y, width, height, elapsed_ms, speed)
            }
            // Weather style should be resolved by main app before rendering.
            // If it reaches here, fallback to Starfield.
            BackgroundStyle::Weather => stateless::render_starfield_char(x, y, elapsed_ms, speed),
            // Twilight backgrounds
            BackgroundStyle::TwilightDawn => {
                stateless::render_twilight_dawn_char(x, y, width, height, elapsed_ms, speed)
            }
            BackgroundStyle::TwilightDusk => {
                stateless::render_twilight_dusk_char(x, y, width, height, elapsed_ms, speed)
            }
            // Drawn by `render` itself: nothing, plotted, or reactive.
            BackgroundStyle::None
            | BackgroundStyle::Windy
            | BackgroundStyle::CherryBlossom
            | BackgroundStyle::SystemPulse
            | BackgroundStyle::ResourceWave
            | BackgroundStyle::DataFlow
            | BackgroundStyle::HeatMap => None,
        }
    }

    /// Render reactive backgrounds that respond to system metrics.
    fn render_reactive(
        &mut self,
        frame: &mut Frame,
        style: BackgroundStyle,
        elapsed_ms: u64,
        speed: AnimationSpeed,
        metrics: &SystemMetrics,
    ) {
        match style {
            BackgroundStyle::SystemPulse => {
                reactive::render_system_pulse(frame, elapsed_ms, speed, metrics)
            }
            BackgroundStyle::ResourceWave => {
                reactive::render_resource_wave(frame, elapsed_ms, speed, metrics)
            }
            BackgroundStyle::DataFlow => {
                reactive::render_data_flow(frame, elapsed_ms, speed, metrics)
            }
            BackgroundStyle::HeatMap => {
                reactive::render_heat_map(frame, elapsed_ms, speed, metrics)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, text::Span};

    use super::*;

    const STYLES: [BackgroundStyle; 21] = [
        BackgroundStyle::None,
        BackgroundStyle::Starfield,
        BackgroundStyle::MatrixRain,
        BackgroundStyle::GradientWave,
        BackgroundStyle::Snowfall,
        BackgroundStyle::Frost,
        BackgroundStyle::Aurora,
        BackgroundStyle::Sunny,
        BackgroundStyle::Rainy,
        BackgroundStyle::Stormy,
        BackgroundStyle::Windy,
        BackgroundStyle::Cloudy,
        BackgroundStyle::Foggy,
        BackgroundStyle::Weather,
        BackgroundStyle::TwilightDawn,
        BackgroundStyle::TwilightDusk,
        BackgroundStyle::CherryBlossom,
        BackgroundStyle::SystemPulse,
        BackgroundStyle::ResourceWave,
        BackgroundStyle::DataFlow,
        BackgroundStyle::HeatMap,
    ];

    fn seeded(seed: u64) -> BackgroundState {
        BackgroundState {
            init_seed: seed,
            ..BackgroundState::new()
        }
    }

    fn metrics(value: f32) -> SystemMetrics {
        SystemMetrics {
            cpu_usage: value,
            memory_usage: value,
            network_rx_rate: value,
            network_tx_rate: value,
        }
    }

    /// Draw one frame of `style` on a `width` x `height` terminal and return it.
    fn draw(
        state: &mut BackgroundState,
        style: BackgroundStyle,
        (width, height): (u16, u16),
        elapsed_ms: u64,
        load: f32,
    ) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                state.render(
                    frame,
                    style,
                    elapsed_ms,
                    AnimationSpeed::Medium,
                    Some(&metrics(load)),
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    /// Petals and wind streaks are plotted one by one, where they used to be looked
    /// up for each cell. The lookup is the specification: a cell shows the first petal
    /// or streak in the list that covers it, and is blanked (keeping its colour) where
    /// none does. Drawn over a frame that is already full, in a viewport away from
    /// the origin, with every cell covered more than once.
    #[test]
    fn plotted_petals_and_streaks_match_a_search_of_every_cell() {
        use ratatui::{TerminalOptions, Viewport, layout::Rect, style::Color};

        let area = Rect::new(3, 2, 9, 5);
        let cells = usize::from(area.width * area.height);
        let petals: Vec<sakura::Petal> = (0..cells * 2)
            .map(|i| sakura::Petal {
                x: 0.0,
                y: (i % 5) as f32,
                base_x: (i % 9) as f32,
                sway_phase: 0.0,
                char_idx: i,
                color_idx: i / 3,
            })
            .collect();
        let wind_streaks: Vec<weather::WindStreak> = (0..20)
            .map(|i| weather::WindStreak {
                x: (i * 2 % 13) as f32 + 0.5,
                y: (i % 5) as u16,
                speed: 1.0,
                length: 3 + (i % 4) as u8,
                char_seed: i,
            })
            .collect();

        for style in [BackgroundStyle::CherryBlossom, BackgroundStyle::Windy] {
            let mut state = BackgroundState {
                petals: petals.clone(),
                wind_streaks: wind_streaks.clone(),
                last_width: area.width,
                last_height: area.height,
                ..seeded(7)
            };
            let options = TerminalOptions {
                viewport: Viewport::Fixed(area),
            };
            let mut terminal = Terminal::with_options(TestBackend::new(20, 10), options).unwrap();
            terminal
                .draw(|frame| {
                    let buffer = frame.buffer_mut();
                    for cell in &mut buffer.content {
                        cell.set_char('X').set_fg(Color::Red);
                    }
                    state.render(frame, style, 0, AnimationSpeed::Medium, None);
                })
                .unwrap();

            let mut contested = 0;
            for y in 0..area.height {
                for x in 0..area.width {
                    // Everything the old per-cell search would have found here, in
                    // list order.
                    let found: Vec<(char, Color)> = if style == BackgroundStyle::Windy {
                        let on_row = state.wind_streaks.iter().filter(|s| s.y == y);
                        on_row.filter_map(|s| weather::wind_cell(s, x, 0)).collect()
                    } else {
                        let here = state.petals.iter().filter_map(sakura::petal_cell);
                        here.filter(|&(px, py, ..)| (px, py) == (i32::from(x), i32::from(y)))
                            .map(|(_, _, ch, color)| (ch, color))
                            .collect()
                    };
                    contested += usize::from(found.iter().any(|other| *other != found[0]));

                    let (ch, color) = found.first().copied().unwrap_or((' ', Color::Red));
                    let cell = &terminal.backend().buffer()[(area.x + x, area.y + y)];
                    assert_eq!(
                        (cell.symbol(), cell.fg),
                        (ch.to_string().as_str(), color),
                        "{style:?} at ({x}, {y})"
                    );
                }
            }
            // The order only shows where two different things want the same cell.
            assert!(contested > 0, "{style:?}: no cell was contested");
        }
    }

    /// Regression property for the empty-terminal panic, widened from the stateful
    /// styles at three sizes to every style at every size up to 12 x 12 (plus a few
    /// extreme shapes), at several times and system loads, in every order.
    #[test]
    fn every_background_renders_at_every_terminal_size() {
        let sizes = (0..=12).flat_map(|w| (0..=12).map(move |h| (w, h))).chain([
            (80, 24),
            (200, 60),
            (1, 200),
            (300, 1),
        ]);
        let mut state = seeded(42);
        for size in sizes {
            for style in STYLES {
                for (elapsed_ms, load) in [(0, 0.0), (1_000, 0.5), (86_400_000, 1.0)] {
                    draw(&mut state, style, size, elapsed_ms, load);
                }
            }
        }
        for load in [-1.0, 2.0, f32::INFINITY, f32::NAN] {
            for style in STYLES {
                draw(&mut state, style, (40, 12), 5_000, load);
            }
        }
    }

    /// Regression property for the full-width matrix katakana, checked on what is
    /// actually drawn rather than on the glyph tables: every cell of every
    /// background holds a glyph exactly one cell wide.
    #[test]
    fn every_drawn_background_cell_is_one_cell_wide() {
        for style in STYLES {
            let mut state = seeded(7);
            for elapsed_ms in (0..20_000).step_by(700) {
                let buffer = draw(&mut state, style, (97, 31), elapsed_ms, 0.8);
                for cell in &buffer.content {
                    let width = Span::raw(cell.symbol()).width();
                    assert_eq!(width, 1, "{style:?} drew {:?}", cell.symbol());
                }
            }
        }
    }

    /// Regression property for the vanishing snowfall: the falling animations move
    /// by the time since the previous frame, so where a column ends up does not
    /// depend on how many frames were drawn on the way there.
    #[test]
    fn falling_animations_advance_by_frame_time_not_total_time() {
        let size = (20, 2000);
        for style in [
            BackgroundStyle::MatrixRain,
            BackgroundStyle::Snowfall,
            BackgroundStyle::Rainy,
        ] {
            let positions = |state: &BackgroundState| -> Vec<f32> {
                match style {
                    BackgroundStyle::MatrixRain => {
                        state.matrix_columns.iter().map(|c| c.y).collect()
                    }
                    BackgroundStyle::Snowfall => state.snow_columns.iter().map(|c| c.y).collect(),
                    _ => state.rain_columns.iter().map(|c| c.y).collect(),
                }
            };
            let mut many = seeded(3);
            let mut one = seeded(3);
            draw(&mut many, style, size, 0, 0.0);
            draw(&mut one, style, size, 0, 0.0);
            for elapsed_ms in (100..=3_000).step_by(100) {
                draw(&mut many, style, size, elapsed_ms, 0.0);
            }
            draw(&mut one, style, size, 3_000, 0.0);

            for (a, b) in positions(&many).iter().zip(positions(&one)) {
                assert!(
                    (a - b).abs() < 0.5,
                    "{style:?}: {a} after 30 frames, {b} after 1"
                );
            }
        }
    }

    /// Invariant: animation state always fits the terminal it is drawn on, even
    /// when the terminal was resized while another background was showing.
    #[test]
    fn stateful_backgrounds_fill_a_terminal_resized_while_they_were_hidden() {
        for style in [
            BackgroundStyle::MatrixRain,
            BackgroundStyle::Snowfall,
            BackgroundStyle::Rainy,
            BackgroundStyle::Stormy,
        ] {
            let mut state = seeded(11);
            draw(&mut state, style, (20, 10), 0, 0.0);
            draw(&mut state, BackgroundStyle::Starfield, (60, 10), 100, 0.0);

            let mut drawn = [false; 60];
            for elapsed_ms in (200..120_000).step_by(100) {
                let buffer = draw(&mut state, style, (60, 10), elapsed_ms, 0.0);
                for (i, cell) in buffer.content.iter().enumerate() {
                    drawn[i % 60] |= cell.symbol() != " ";
                }
            }
            let empty: Vec<usize> = (0..60).filter(|&x| !drawn[x]).collect();
            assert!(
                empty.is_empty(),
                "{style:?} never drew in columns {empty:?}"
            );
        }
    }
}
