//! sigye - A terminal clock application with configurable fonts.

mod context;
mod countdown_dialog;
mod dialog;
mod mode;
mod mode_dialog;
mod modes;
mod render;
mod settings;
mod system_metrics;
mod weather;

use std::time::{Duration, Instant};

use clap::Parser;
#[cfg(not(unix))]
use crossterm::event::EnableMouseCapture;
use crossterm::event::{
    self, DisableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton,
    MouseEvent, MouseEventKind,
};
use ratatui::{
    DefaultTerminal, Frame,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
use sigye_config::Config;
use sigye_core::{BackgroundStyle, ColorTheme, DisplayMode};
use sigye_fonts::FontRegistry;

use context::RenderContext;
use countdown_dialog::{CountdownAction, CountdownDialog};
use mode::Mode;
use mode_dialog::{ModeAction, ModeDialog};
use modes::clock::ClockMode;
use modes::countdown::CountdownMode;
use modes::pomodoro::PomodoroMode;
use modes::stopwatch::StopwatchMode;
use modes::timer::{self, TimerMode};
use modes::world_clock::WorldClockMode;
use settings::{SettingsDialog, SettingsSnapshot};
use sigye_background::BackgroundState;
use system_metrics::SystemMonitor;
use weather::WeatherMonitor;

#[cfg(unix)]
fn enable_mouse_capture() -> std::io::Result<()> {
    // Crossterm's command also enables motion tracking, which floods the input queue.
    crossterm::execute!(
        std::io::stdout(),
        crossterm::style::Print("\x1b[?1000h\x1b[?1006h")
    )
}

#[cfg(not(unix))]
fn enable_mouse_capture() -> std::io::Result<()> {
    crossterm::execute!(std::io::stdout(), EnableMouseCapture)
}

fn footer_key_at(
    mode: &dyn Mode,
    area: ratatui::layout::Rect,
    column: u16,
    row: u16,
) -> Option<KeyCode> {
    let actions = mode.all_footer_actions();
    let height = render::footer_height(area.width, &actions);
    let footer_area = ratatui::layout::Rect::new(
        area.x,
        area.bottom().saturating_sub(height),
        area.width,
        height,
    );
    render::footer_action_at(&render::footer_layout(footer_area, &actions), column, row)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootMouseAction {
    None,
    Key(KeyCode),
    Quit,
}

fn root_mouse_action(
    mode: &dyn Mode,
    screensaver: bool,
    minimal_clock: bool,
    area: ratatui::layout::Rect,
    mouse: MouseEvent,
) -> RootMouseAction {
    if mouse.kind != MouseEventKind::Up(MouseButton::Left) {
        return RootMouseAction::None;
    }
    if screensaver {
        return RootMouseAction::Quit;
    }
    if minimal_clock && mode.display_mode() == DisplayMode::Clock {
        return RootMouseAction::Key(KeyCode::Char('z'));
    }
    footer_key_at(mode, area, mouse.column, mouse.row)
        .map(RootMouseAction::Key)
        .unwrap_or(RootMouseAction::None)
}

/// A beautiful terminal clock with ASCII art fonts, animations, and backgrounds.
#[derive(Parser)]
#[command(name = "sigye", bin_name = "sigye", version, about)]
struct Cli {
    /// Start in screensaver mode (fullscreen, no UI chrome)
    #[arg(long)]
    screensaver: bool,

    /// Start in demo mode (auto-cycle themes, backgrounds, and fonts)
    #[arg(long)]
    demo: bool,

    /// Set the font name
    #[arg(long)]
    font: Option<String>,

    /// Set the color theme
    #[arg(long)]
    theme: Option<String>,

    /// Set the background style
    #[arg(long = "bg", alias = "background")]
    background: Option<String>,

    /// Set the display mode (clock, pomodoro, timer, stopwatch, worldclock, countdown)
    #[arg(long)]
    mode: Option<String>,

    /// Add a world clock timezone (e.g., "Tokyo=Asia/Tokyo"). Can be repeated.
    #[arg(long = "tz", value_name = "LABEL=TIMEZONE")]
    timezones: Vec<String>,

    /// Shell command to execute on timer/pomodoro completion
    #[arg(long)]
    on_complete: Option<String>,

    /// Auto-start the active timer mode (pomodoro, timer, or stopwatch)
    #[arg(long)]
    start: bool,

    /// Start in pomodoro mode and auto-start
    #[arg(long)]
    pomo: bool,

    /// Start in stopwatch mode and auto-start
    #[arg(long)]
    sw: bool,

    /// Set timer duration in minutes (1-99) and auto-start timer mode
    #[arg(
        long = "timer",
        value_name = "MINS",
        value_parser = clap::value_parser!(u32)
            .range(i64::from(timer::MIN_MINS)..=i64::from(timer::MAX_MINS)),
    )]
    timer_mins: Option<u32>,

    /// Print time once and exit (no TUI)
    #[arg(long)]
    once: bool,

    /// Output format for --once mode (human, unix, iso, hex)
    #[arg(long, default_value = "human")]
    format: String,
}

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();

    // Handle --once mode: print and exit without TUI
    if cli.once {
        let now = chrono::Local::now();
        let output = match cli.format.as_str() {
            "unix" | "timestamp" | "epoch" => now.timestamp().to_string(),
            "iso" | "iso8601" => now.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "hex" => {
                use chrono::Timelike;
                let (h, m, s) = (now.hour(), now.minute(), now.second());
                format!("{h:02X}:{m:02X}:{s:02X}")
            }
            _ => {
                // Default human-readable
                now.format("%Y-%m-%d %H:%M:%S").to_string()
            }
        };
        println!("{output}");
        return Ok(());
    }

    // Load the config before the TUI takes over the screen, so a broken file is
    // reported where the user can read it. Starting on defaults instead would let
    // the next save overwrite their file.
    let config = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("sigye: {error}");
            eprintln!("Fix or remove the file; sigye did not start and left it untouched.");
            std::process::exit(1);
        }
    };
    let app = App::new_with_cli(cli, config);

    let terminal = ratatui::init();
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
        previous_hook(panic_info);
    }));
    if let Err(error) = enable_mouse_capture() {
        ratatui::restore();
        return Err(error.into());
    }

    let result = app.run(terminal);
    let mouse_restore = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result?;
    mouse_restore?;
    Ok(())
}

/// The main application which holds the state and logic of the application.
pub struct App {
    /// Is the application running?
    running: bool,
    /// Shared rendering context for all modes.
    ctx: RenderContext,
    /// All display mode implementations.
    modes: Vec<Box<dyn Mode>>,
    /// Index of the currently active mode.
    active_mode_index: usize,
    /// Settings dialog state.
    settings_dialog: SettingsDialog,
    /// Mode picker dialog state.
    mode_dialog: ModeDialog,
    /// Countdown event management dialog state.
    countdown_dialog: CountdownDialog,
    /// Background animation state.
    background_state: BackgroundState,
    /// System monitor for reactive backgrounds (lazy initialized).
    system_monitor: Option<SystemMonitor>,
    /// Weather monitor for dynamic weather background (lazy initialized).
    weather_monitor: Option<WeatherMonitor>,
    /// Whether help overlay is visible.
    show_help: bool,
    /// Whether demo mode is active (auto-cycle).
    demo_mode: bool,
    /// Timer for demo mode theme cycling.
    demo_theme_cycle: Instant,
    /// Timer for demo mode background cycling.
    demo_bg_cycle: Instant,
    /// Timer for demo mode font cycling.
    demo_font_cycle: Instant,
    /// Terminal area from the latest frame, used to resolve mouse hit targets.
    frame_area: ratatui::layout::Rect,
}

impl App {
    /// Construct a new instance of [`App`] from the given configuration.
    fn new(mut config: Config) -> Self {
        // Keep an out-of-range duration from the config file out of the settings dialog.
        config.timer_duration_mins = timer::clamp_mins(config.timer_duration_mins);

        // Initialize font registry with bundled fonts
        let mut font_registry = FontRegistry::new();

        // Load custom fonts from config directory
        font_registry.load_custom_fonts(&Config::fonts_dir());

        // Get list of available fonts for settings dialog
        let available_fonts: Vec<String> = font_registry
            .list_fonts()
            .into_iter()
            .map(String::from)
            .collect();

        // Create settings dialog
        let settings_dialog = SettingsDialog::new(available_fonts);

        // Initialize system monitor if reactive background is selected
        let system_monitor = if config.background_style.is_reactive() {
            let monitor = SystemMonitor::new();
            monitor.start();
            Some(monitor)
        } else {
            None
        };

        // Initialize weather monitor if weather background is selected
        let weather_monitor = if config.background_style.requires_weather() {
            let monitor = WeatherMonitor::new(config.weather_location.clone());
            monitor.start();
            Some(monitor)
        } else {
            None
        };

        let on_complete_command = config.on_complete.clone();

        // Build RenderContext from config
        let ctx = RenderContext {
            time_format: config.time_format,
            color_theme: config.color_theme,
            animation_style: config.animation_style,
            animation_speed: config.animation_speed,
            colon_blink: config.colon_blink,
            show_seconds: config.show_seconds,
            background_style: config.background_style,
            current_font: config.font_name.clone(),
            font_registry,
            config,
            config_path: Config::config_file_path(),
            animation_start: Instant::now(),
            flash_intensity: 0.0,
            flash_start: None,
            screensaver_mode: false,
            on_complete_command,
            sunrise_sunset: None,
        };

        // Create all mode structs
        let modes: Vec<Box<dyn Mode>> = vec![
            Box::new(ClockMode::new()),
            Box::new(PomodoroMode::new(
                ctx.config.pomodoro_work_mins,
                ctx.config.pomodoro_sessions_completed,
                ctx.config.pomodoro_total_focus_mins,
            )),
            Box::new(TimerMode::new(ctx.config.timer_duration_mins)),
            Box::new(StopwatchMode::new()),
            Box::new(WorldClockMode::new(&ctx.config.world_clock_zones)),
            Box::new(CountdownMode::new()),
        ];

        Self {
            running: false,
            ctx,
            modes,
            active_mode_index: 0,
            settings_dialog,
            mode_dialog: ModeDialog::new(),
            countdown_dialog: CountdownDialog::new(),
            background_state: BackgroundState::new(),
            system_monitor,
            weather_monitor,
            show_help: false,
            demo_mode: false,
            demo_theme_cycle: Instant::now(),
            demo_bg_cycle: Instant::now(),
            demo_font_cycle: Instant::now(),
            frame_area: ratatui::layout::Rect::default(),
        }
    }

    /// Construct a new instance with CLI overrides applied.
    fn new_with_cli(cli: Cli, config: Config) -> Self {
        let mut app = Self::new(config);

        if let Some(font_name) = cli.font {
            let fonts = app.ctx.font_registry.list_fonts();
            if let Some(matched) = fonts.iter().find(|f| f.eq_ignore_ascii_case(&font_name)) {
                app.ctx.current_font = matched.to_string();
            } else {
                app.ctx.current_font = font_name;
            }
        }

        if let Some(theme_str) = cli.theme
            && let Some(theme) = parse_color_theme(&theme_str)
        {
            app.ctx.color_theme = theme;
        }

        if let Some(bg_str) = cli.background
            && let Some(bg) = parse_background_style(&bg_str)
        {
            app.ctx.background_style = bg;
            app.update_background_monitors();
        }

        if let Some(mode_str) = cli.mode
            && let Some(mode) = parse_display_mode(&mode_str)
        {
            // Find the matching mode index
            if let Some(idx) = app.modes.iter().position(|m| m.display_mode() == mode) {
                app.active_mode_index = idx;
            }
        }

        if !cli.timezones.is_empty() {
            app.ctx.config.world_clock_zones = cli.timezones;
            // Update the WorldClockMode entries via downcast
            for m in app.modes.iter_mut() {
                if let Some(wc) = m.as_any_mut().downcast_mut::<WorldClockMode>() {
                    wc.update_entries(&app.ctx.config.world_clock_zones);
                    break;
                }
            }
        }

        if cli.on_complete.is_some() {
            app.ctx.on_complete_command = cli.on_complete;
        }

        app.ctx.screensaver_mode = cli.screensaver;
        app.demo_mode = cli.demo;

        // In screensaver mode with no background, default to Aurora
        if app.ctx.screensaver_mode && app.ctx.background_style == BackgroundStyle::None {
            app.ctx.background_style = BackgroundStyle::Aurora;
            app.update_background_monitors();
        }

        // Quick-start shortcuts
        if cli.pomo
            && let Some(idx) = app
                .modes
                .iter()
                .position(|m| m.display_mode() == DisplayMode::Pomodoro)
        {
            app.active_mode_index = idx;
        }
        if cli.sw
            && let Some(idx) = app
                .modes
                .iter()
                .position(|m| m.display_mode() == DisplayMode::Stopwatch)
        {
            app.active_mode_index = idx;
        }
        if let Some(mins) = cli.timer_mins
            && let Some(idx) = app
                .modes
                .iter()
                .position(|m| m.display_mode() == DisplayMode::Timer)
        {
            app.active_mode_index = idx;
            if let Some(tm) = app.modes[idx].as_any_mut().downcast_mut::<TimerMode>() {
                tm.sync_duration(mins);
            }
        }

        // Auto-start if any quick-start flag is set
        let auto_start = cli.start || cli.pomo || cli.sw || cli.timer_mins.is_some();
        if auto_start {
            let idx = app.active_mode_index;
            let mode = &mut app.modes[idx];
            if let Some(pm) = mode.as_any_mut().downcast_mut::<PomodoroMode>() {
                pm.toggle(&app.ctx);
            } else if let Some(tm) = mode.as_any_mut().downcast_mut::<TimerMode>() {
                tm.toggle();
            } else if let Some(sw) = mode.as_any_mut().downcast_mut::<StopwatchMode>() {
                sw.toggle();
            }
        }

        app
    }

    /// Run the application's main loop.
    pub fn run(mut self, mut terminal: DefaultTerminal) -> color_eyre::Result<()> {
        self.running = true;
        while self.running {
            terminal.draw(|frame| self.render(frame))?;
            self.handle_crossterm_events()?;
        }
        Ok(())
    }

    /// Renders the user interface.
    fn render(&mut self, frame: &mut Frame) {
        self.frame_area = frame.area();
        // Demo mode auto-cycling
        if self.demo_mode {
            if self.demo_theme_cycle.elapsed() >= Duration::from_secs(5) {
                self.ctx.color_theme = self.ctx.color_theme.next();
                self.demo_theme_cycle = Instant::now();
            }
            if self.demo_bg_cycle.elapsed() >= Duration::from_secs(15) {
                self.ctx.background_style = self.ctx.background_style.next();
                self.update_background_monitors();
                self.demo_bg_cycle = Instant::now();
            }
            if self.demo_font_cycle.elapsed() >= Duration::from_secs(30) {
                let fonts = self.ctx.font_registry.list_fonts();
                let current_idx = fonts
                    .iter()
                    .position(|f| f == &self.ctx.current_font)
                    .unwrap_or(0);
                let next_idx = (current_idx + 1) % fonts.len();
                self.ctx.current_font = fonts[next_idx].to_string();
                self.demo_font_cycle = Instant::now();
            }
        }

        // Get metrics for reactive backgrounds
        let elapsed_ms = self.ctx.elapsed_ms();
        let metrics = self.system_monitor.as_ref().map(|m| m.get_metrics());

        // Resolve weather background to actual style
        let effective_background = if self.ctx.background_style == BackgroundStyle::Weather {
            self.weather_monitor
                .as_ref()
                .map(|m| m.get_background())
                .unwrap_or(BackgroundStyle::Starfield)
        } else {
            self.ctx.background_style
        };

        // Render background first (behind everything else)
        self.background_state.render(
            frame,
            effective_background,
            elapsed_ms,
            self.ctx.animation_speed,
            metrics.as_ref(),
        );

        // Update sunrise/sunset from weather monitor
        self.ctx.sunrise_sunset = self
            .weather_monitor
            .as_ref()
            .and_then(|m| m.get_sunrise_sunset());

        self.update_modes();
        self.modes[self.active_mode_index].render(frame, &self.ctx);

        // Render dialogs (last visible wins) — settings, then mode picker, then countdown editor.
        let color = self.ctx.color();
        let dim = self.ctx.dim_color();
        let muted = self.ctx.muted_color();
        let area = frame.area();
        self.settings_dialog.render(frame, area, color, dim, muted);
        self.mode_dialog.render(
            frame,
            area,
            color,
            muted,
            self.modes[self.active_mode_index].display_mode(),
        );
        self.countdown_dialog.render(frame, area, color, dim, muted);

        // Render help overlay
        self.render_help_overlay(frame);
    }

    /// Advance every mode's clock, then the active mode's on-screen state, then the
    /// shared flash effect, so that decays at one rate whichever mode is shown.
    fn update_modes(&mut self) {
        for mode in &mut self.modes {
            mode.tick(&mut self.ctx);
        }
        self.modes[self.active_mode_index].update(&mut self.ctx);
        self.ctx.decay_flash();
    }

    /// Reads the crossterm events and updates the state of [`App`].
    /// Uses polling with timeout for real-time clock updates.
    fn handle_crossterm_events(&mut self) -> color_eyre::Result<()> {
        // Poll for events with 100ms timeout for smooth clock updates
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key_event(key),
                Event::Mouse(mouse) => self.on_mouse_event(mouse),
                _ => {}
            }
        }
        Ok(())
    }

    /// Handles the key events and updates the state of [`App`].
    fn on_key_event(&mut self, key: KeyEvent) {
        // Ctrl+C quits from anywhere, including dialogs and the help overlay.
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c' | 'C'))
        {
            self.quit();
            return;
        }

        // Dialogs are modal: route to whichever is visible.
        if self.settings_dialog.visible {
            self.handle_settings_key(key);
            return;
        }
        if self.countdown_dialog.visible {
            self.handle_countdown_dialog_key(key);
            return;
        }
        if self.mode_dialog.visible {
            self.handle_mode_dialog_key(key);
            return;
        }

        // Toggle help overlay
        if key.code == KeyCode::Char('?') {
            self.show_help = !self.show_help;
            return;
        }
        // Dismiss help on any key if visible
        if self.show_help {
            self.show_help = false;
            return;
        }

        // Let the active mode handle the key first
        if self.modes[self.active_mode_index].handle_key(key, &mut self.ctx) {
            return;
        }

        // Mode-conditional global keys.
        if let KeyCode::Char('e') = key.code
            && self.modes[self.active_mode_index].display_mode() == DisplayMode::Countdown
        {
            self.open_countdown_dialog();
            return;
        }

        // Global keybindings
        match (key.modifiers, key.code) {
            (_, KeyCode::Esc | KeyCode::Char('q')) => self.quit(),
            (_, KeyCode::Char('m')) => self.toggle_display_mode(),
            (_, KeyCode::Char('M')) => self.open_mode_dialog(),
            (_, KeyCode::Char('t')) => {
                self.ctx.time_format = self.ctx.time_format.toggle();
            }
            (_, KeyCode::Char('c')) => {
                self.ctx.color_theme = self.ctx.color_theme.next();
            }
            (_, KeyCode::Char('a')) => {
                self.ctx.animation_style = self.ctx.animation_style.next();
            }
            (_, KeyCode::Char('b')) => {
                self.ctx.background_style = self.ctx.background_style.next();
                self.update_background_monitors();
            }
            (_, KeyCode::Char('s')) => self.open_settings(),
            _ => {}
        }
    }

    fn on_mouse_event(&mut self, mouse: MouseEvent) {
        if self.show_help {
            if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
                self.show_help = false;
            }
            return;
        }
        if self.countdown_dialog.visible {
            let action = self.countdown_dialog.handle_mouse(mouse, self.frame_area);
            self.apply_countdown_action(action);
            return;
        }
        if self.mode_dialog.visible {
            let action = self.mode_dialog.handle_mouse(mouse, self.frame_area);
            self.apply_mode_action(action);
            return;
        }
        if self.settings_dialog.visible {
            if let Some(code) = self.settings_dialog.handle_mouse(mouse, self.frame_area) {
                self.handle_settings_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            return;
        }

        let mode = &*self.modes[self.active_mode_index];
        match root_mouse_action(
            mode,
            self.ctx.screensaver_mode,
            self.ctx.config.minimal_mode,
            self.frame_area,
            mouse,
        ) {
            RootMouseAction::None => {}
            RootMouseAction::Key(code) => {
                self.on_key_event(KeyEvent::new(code, KeyModifiers::NONE));
            }
            RootMouseAction::Quit => self.quit(),
        }
    }

    /// Open the mode picker dialog with the cursor on the active mode.
    fn open_mode_dialog(&mut self) {
        let current = self.modes[self.active_mode_index].display_mode();
        self.mode_dialog.open(current);
    }

    /// Route key events to the mode picker and act on the result.
    fn handle_mode_dialog_key(&mut self, key: KeyEvent) {
        let action = self.mode_dialog.handle_key(key);
        self.apply_mode_action(action);
    }

    fn apply_mode_action(&mut self, action: ModeAction) {
        match action {
            ModeAction::Continue => {}
            ModeAction::Cancel => {}
            ModeAction::Select(mode) => {
                if let Some(idx) = self.modes.iter().position(|m| m.display_mode() == mode) {
                    self.active_mode_index = idx;
                }
            }
        }
    }

    /// Open the countdown event management dialog with a snapshot of current events.
    fn open_countdown_dialog(&mut self) {
        let events = self.ctx.config.countdown_events.clone();
        self.countdown_dialog.open(events);
    }

    /// Route key events to the countdown editor and persist on commit.
    fn handle_countdown_dialog_key(&mut self, key: KeyEvent) {
        let action = self.countdown_dialog.handle_key(key);
        self.apply_countdown_action(action);
    }

    fn apply_countdown_action(&mut self, action: CountdownAction) {
        match action {
            CountdownAction::Continue => {}
            CountdownAction::Cancel => {}
            CountdownAction::Commit(events) => {
                self.ctx.config.countdown_events = events;
                if let Err(e) = self.ctx.save_config() {
                    eprintln!("Warning: Failed to save config: {e}");
                }
            }
        }
    }

    /// Handle key events when settings dialog is open.
    fn handle_settings_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.cancel_settings();
            }
            KeyCode::Enter => {
                self.save_settings();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.settings_dialog.prev_field();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.settings_dialog.next_field();
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.settings_dialog.prev_value();
                self.apply_preview();
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.settings_dialog.next_value();
                self.apply_preview();
            }
            _ => {}
        }
    }

    /// Apply current dialog values as live preview.
    fn apply_preview(&mut self) {
        let font = self.settings_dialog.selected_font().to_string();
        self.apply_settings(font, self.settings_dialog.values);
    }

    /// Make `font` and `values` the settings the app runs with.
    fn apply_settings(&mut self, font: String, values: SettingsSnapshot) {
        self.ctx.current_font = font;
        self.ctx.color_theme = values.color_theme;
        self.ctx.time_format = values.time_format;
        self.ctx.animation_style = values.animation_style;
        self.ctx.animation_speed = values.animation_speed;
        self.ctx.colon_blink = values.colon_blink;
        self.ctx.show_seconds = values.show_seconds;
        self.ctx.background_style = values.background_style;
        self.ctx.config.pomodoro_work_mins = values.pomodoro_work_mins;
        self.ctx.config.pomodoro_break_mins = values.pomodoro_break_mins;
        self.ctx.config.pomodoro_long_break_mins = values.pomodoro_long_break_mins;
        self.ctx.config.pomodoro_sound = values.pomodoro_sound;
        self.ctx.config.desktop_notifications = values.desktop_notifications;
        self.ctx.config.timer_duration_mins = values.timer_duration_mins;
        self.sync_mode_durations();
        self.update_background_monitors();
    }

    /// Resize idle Timer and Pomodoro countdowns to the configured durations.
    fn sync_mode_durations(&mut self) {
        for mode in &mut self.modes {
            let mode = mode.as_any_mut();
            if let Some(timer) = mode.downcast_mut::<TimerMode>() {
                timer.sync_duration(self.ctx.config.timer_duration_mins);
            } else if let Some(pomodoro) = mode.downcast_mut::<PomodoroMode>() {
                pomodoro.sync_duration(&self.ctx);
            }
        }
    }

    /// Open settings dialog with current settings.
    fn open_settings(&mut self) {
        let (ctx, config) = (&self.ctx, &self.ctx.config);
        self.settings_dialog.open(
            &ctx.current_font,
            SettingsSnapshot {
                font_index: 0, // `open` finds it from the font name
                color_theme: ctx.color_theme,
                time_format: ctx.time_format,
                animation_style: ctx.animation_style,
                animation_speed: ctx.animation_speed,
                background_style: ctx.background_style,
                colon_blink: ctx.colon_blink,
                show_seconds: ctx.show_seconds,
                pomodoro_work_mins: config.pomodoro_work_mins,
                pomodoro_break_mins: config.pomodoro_break_mins,
                pomodoro_long_break_mins: config.pomodoro_long_break_mins,
                pomodoro_sound: config.pomodoro_sound,
                desktop_notifications: config.desktop_notifications,
                timer_duration_mins: config.timer_duration_mins,
            },
        );
    }

    /// Save current settings to config file and close dialog.
    fn save_settings(&mut self) {
        // Update and save config (values already applied via preview)
        self.ctx.config.font_name = self.ctx.current_font.clone();
        self.ctx.config.color_theme = self.ctx.color_theme;
        self.ctx.config.time_format = self.ctx.time_format;
        self.ctx.config.animation_style = self.ctx.animation_style;
        self.ctx.config.animation_speed = self.ctx.animation_speed;
        self.ctx.config.colon_blink = self.ctx.colon_blink;
        self.ctx.config.show_seconds = self.ctx.show_seconds;
        self.ctx.config.background_style = self.ctx.background_style;
        self.ctx.config.desktop_notifications = self.settings_dialog.values.desktop_notifications;
        self.ctx.config.timer_duration_mins = self.settings_dialog.values.timer_duration_mins;

        if let Err(e) = self.ctx.save_config() {
            eprintln!("Warning: Failed to save config: {e}");
        }

        self.settings_dialog.close();
    }

    /// Cancel settings and revert to original values.
    fn cancel_settings(&mut self) {
        let font = self.settings_dialog.original_font().to_string();
        self.apply_settings(font, *self.settings_dialog.original());
        self.settings_dialog.close();
    }

    /// Start or stop background monitors based on current background style.
    fn update_background_monitors(&mut self) {
        // System monitor for reactive backgrounds
        if self.ctx.background_style.is_reactive() && self.system_monitor.is_none() {
            let monitor = SystemMonitor::new();
            monitor.start();
            self.system_monitor = Some(monitor);
        } else if !self.ctx.background_style.is_reactive() && self.system_monitor.is_some() {
            self.system_monitor = None;
        }

        // Weather monitor for weather background
        if self.ctx.background_style.requires_weather() && self.weather_monitor.is_none() {
            let monitor = WeatherMonitor::new(self.ctx.config.weather_location.clone());
            monitor.start();
            self.weather_monitor = Some(monitor);
        } else if !self.ctx.background_style.requires_weather() && self.weather_monitor.is_some() {
            self.weather_monitor = None;
        }
    }

    /// Set running to false to quit the application.
    fn quit(&mut self) {
        self.running = false;
    }

    /// Cycle through display modes by advancing active_mode_index.
    fn toggle_display_mode(&mut self) {
        self.active_mode_index = (self.active_mode_index + 1) % self.modes.len();
    }

    /// Render the help overlay showing all keybindings.
    fn render_help_overlay(&self, frame: &mut Frame) {
        if !self.show_help {
            return;
        }

        let accent = self.ctx.color();
        let fg = Color::White;
        let dim = self.ctx.muted_color();

        let key_line = |key: &'static str, desc: &'static str| -> Line<'static> {
            Line::from(vec![
                Span::styled(key, Style::default().fg(fg).bold()),
                Span::styled(desc, Style::default().fg(dim)),
            ])
        };

        let help_lines = vec![
            Line::from(Span::styled("Controls", Style::default().fg(accent).bold())).centered(),
            Line::from(""),
            Line::from(Span::styled("  Global", Style::default().fg(accent).bold())),
            key_line("    q / Esc     ", "Quit"),
            key_line("    m           ", "Cycle mode"),
            key_line("    M           ", "Pick mode (dialog)"),
            key_line("    t           ", "Toggle 12/24 hour"),
            key_line("    c           ", "Cycle color theme"),
            key_line("    a           ", "Cycle animation style"),
            key_line("    b           ", "Cycle background"),
            key_line("    s           ", "Open settings"),
            key_line("    ?           ", "Toggle this help"),
            Line::from(""),
            Line::from(Span::styled(
                "  Pomodoro",
                Style::default().fg(accent).bold(),
            )),
            key_line("    Space       ", "Start / Pause"),
            key_line("    r           ", "Reset current phase"),
            key_line("    n           ", "Skip to next phase"),
            Line::from(""),
            Line::from(Span::styled("  Timer", Style::default().fg(accent).bold())),
            key_line("    Space       ", "Start / Pause"),
            key_line("    r           ", "Reset"),
            key_line("    + / -       ", "Adjust duration"),
            Line::from(""),
            Line::from(Span::styled(
                "  Stopwatch",
                Style::default().fg(accent).bold(),
            )),
            key_line("    Space       ", "Start / Pause"),
            key_line("    r           ", "Reset"),
            key_line("    l           ", "Lap"),
            Line::from(""),
            Line::from(Span::styled(
                "  Countdown",
                Style::default().fg(accent).bold(),
            )),
            key_line("    n / →       ", "Next event"),
            key_line("    p / ←       ", "Previous event"),
            key_line("    e           ", "Manage events (dialog)"),
            Line::from(""),
            Line::from(Span::styled(
                "Press any key or click to close",
                Style::default().fg(dim),
            ))
            .centered(),
        ];

        // Size the overlay to its content (plus borders) so the closing hint is not cut off.
        let area = frame.area();
        let width = 56u16.min(area.width.saturating_sub(4));
        let height = (help_lines.len() as u16 + 2).min(area.height.saturating_sub(2));
        let overlay_area = dialog::centered_rect(area, width, height);
        frame.render_widget(Clear, overlay_area);

        let help_widget = Paragraph::new(help_lines).block(dialog::dialog_block(" Help ", accent));

        frame.render_widget(help_widget, overlay_area);
    }
}

/// Lower-case a name given on the command line and drop spaces, hyphens and
/// underscores, so "Heat Map", "heat-map" and "HeatMap" all name the same thing.
fn normalized(name: &str) -> String {
    name.chars()
        .filter(|ch| !matches!(ch, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Parse a color theme name.
fn parse_color_theme(s: &str) -> Option<ColorTheme> {
    Some(match normalized(s).as_str() {
        "cyan" => ColorTheme::Cyan,
        "green" => ColorTheme::Green,
        "white" => ColorTheme::White,
        "magenta" => ColorTheme::Magenta,
        "yellow" => ColorTheme::Yellow,
        "red" => ColorTheme::Red,
        "blue" => ColorTheme::Blue,
        "rainbow" => ColorTheme::Rainbow,
        "rainbowvertical" | "rainbowv" => ColorTheme::RainbowVertical,
        "gradientwarm" | "warm" => ColorTheme::GradientWarm,
        "gradientcool" | "cool" => ColorTheme::GradientCool,
        "gradientocean" | "ocean" => ColorTheme::GradientOcean,
        "gradientneon" | "neon" => ColorTheme::GradientNeon,
        "gradientfire" | "fire" => ColorTheme::GradientFire,
        "gradientfrost" | "frost" => ColorTheme::GradientFrost,
        "gradientaurora" | "aurora" => ColorTheme::GradientAurora,
        "gradientwinter" | "winter" => ColorTheme::GradientWinter,
        "gradientsakura" | "sakura" => ColorTheme::GradientSakura,
        _ => return None,
    })
}

/// Parse a background style name.
fn parse_background_style(s: &str) -> Option<BackgroundStyle> {
    Some(match normalized(s).as_str() {
        "none" => BackgroundStyle::None,
        "starfield" | "stars" => BackgroundStyle::Starfield,
        "matrix" | "matrixrain" => BackgroundStyle::MatrixRain,
        "gradient" | "gradientwave" => BackgroundStyle::GradientWave,
        "snowfall" | "snow" => BackgroundStyle::Snowfall,
        "frost" => BackgroundStyle::Frost,
        "aurora" => BackgroundStyle::Aurora,
        "sunny" | "sun" => BackgroundStyle::Sunny,
        "rainy" | "rain" => BackgroundStyle::Rainy,
        "stormy" | "storm" => BackgroundStyle::Stormy,
        "windy" | "wind" => BackgroundStyle::Windy,
        "cloudy" | "clouds" => BackgroundStyle::Cloudy,
        "foggy" | "fog" => BackgroundStyle::Foggy,
        "weather" => BackgroundStyle::Weather,
        "dawn" | "twilightdawn" => BackgroundStyle::TwilightDawn,
        "dusk" | "twilightdusk" => BackgroundStyle::TwilightDusk,
        "cherryblossom" | "sakura" => BackgroundStyle::CherryBlossom,
        "systempulse" | "syspulse" | "pulse" => BackgroundStyle::SystemPulse,
        "resourcewave" | "resource" => BackgroundStyle::ResourceWave,
        "dataflow" => BackgroundStyle::DataFlow,
        "heatmap" | "heat" => BackgroundStyle::HeatMap,
        _ => return None,
    })
}

/// Parse a display mode name.
fn parse_display_mode(s: &str) -> Option<DisplayMode> {
    Some(match normalized(s).as_str() {
        "clock" => DisplayMode::Clock,
        "pomodoro" => DisplayMode::Pomodoro,
        "timer" => DisplayMode::Timer,
        "stopwatch" => DisplayMode::Stopwatch,
        "worldclock" | "world" => DisplayMode::WorldClock,
        "countdown" | "life" => DisplayMode::Countdown,
        _ => return None,
    })
}

#[cfg(test)]
mod mouse_tests {
    use super::*;

    fn click(button: MouseButton) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(button),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn release(button: MouseButton) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Up(button),
            ..click(button)
        }
    }

    #[test]
    fn footer_click_resolves_to_the_existing_key_action() {
        let mode = TimerMode::new(5);
        let area = ratatui::layout::Rect::new(0, 0, 80, 20);

        assert_eq!(footer_key_at(&mode, area, 41, 19), Some(KeyCode::Char('q')));
        assert_eq!(footer_key_at(&mode, area, 0, 19), None);
    }

    #[test]
    fn root_mouse_behavior_handles_chrome_free_views() {
        let mode = ClockMode::new();
        let area = ratatui::layout::Rect::new(0, 0, 80, 20);

        assert_eq!(
            root_mouse_action(&mode, true, false, area, release(MouseButton::Left)),
            RootMouseAction::Quit
        );
        assert_eq!(
            root_mouse_action(&mode, false, true, area, release(MouseButton::Left)),
            RootMouseAction::Key(KeyCode::Char('z'))
        );
        assert_eq!(
            root_mouse_action(&mode, true, false, area, release(MouseButton::Right)),
            RootMouseAction::None
        );
    }

    #[test]
    fn root_clicks_trigger_on_button_release() {
        let mode = ClockMode::new();
        let area = ratatui::layout::Rect::new(0, 0, 80, 20);
        let mut mouse = click(MouseButton::Left);

        assert_eq!(
            root_mouse_action(&mode, true, false, area, mouse),
            RootMouseAction::None
        );

        mouse.kind = MouseEventKind::Up(MouseButton::Left);
        assert_eq!(
            root_mouse_action(&mode, true, false, area, mouse),
            RootMouseAction::Quit
        );
    }

    /// Every footer button, at every terminal width it wraps at, resolves a click
    /// anywhere on it to its own key, and a click between buttons to nothing.
    #[test]
    fn every_footer_cell_resolves_to_the_button_drawn_there() {
        let mode = TimerMode::new(5);
        let actions = mode.all_footer_actions();
        for width in 1..=120 {
            let area = ratatui::layout::Rect::new(0, 0, width, 30);
            let height = render::footer_height(width, &actions);
            let footer = ratatui::layout::Rect::new(0, 30 - height, width, height);
            let buttons = render::footer_layout(footer, &actions);
            assert_eq!(buttons.len(), actions.len());
            for row in 0..30 {
                for column in 0..width {
                    let under: Vec<_> = buttons
                        .iter()
                        .filter(|button| button.area.contains((column, row).into()))
                        .collect();
                    // Buttons only overlap when the terminal is narrower than one of them.
                    assert!(under.len() <= 1 || width < 19, "{width}: ({column}, {row})");
                    assert_eq!(
                        footer_key_at(&mode, area, column, row),
                        under.first().map(|button| button.action.key_code)
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ratatui::{Terminal, backend::TestBackend};
    use sigye_config::CountdownEvent;

    use super::*;
    use crate::dialog::test_helpers::contains_text;

    fn quiet_app() -> App {
        let mut app = App::new(Config {
            pomodoro_sound: false,
            desktop_notifications: false,
            ..Config::default()
        });
        app.ctx.config_path = context::test_config_path();
        app
    }

    fn mode_mut<T: 'static>(app: &mut App) -> &mut T {
        app.modes
            .iter_mut()
            .find_map(|mode| mode.as_any_mut().downcast_mut::<T>())
            .expect("mode is registered")
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    const MODES: usize = 6;
    const OVERLAYS: [&str; 6] = [
        "none",
        "settings",
        "modes",
        "countdowns",
        "countdown form",
        "help",
    ];

    /// The app showing mode `mode` with overlay `overlay` (an index into `OVERLAYS`).
    fn app_showing(mode: usize, overlay: usize, with_events: bool) -> App {
        let mut app = quiet_app();
        assert_eq!(app.modes.len(), MODES);
        if with_events {
            let event = |name: &str, target: &str, since| CountdownEvent {
                name: name.into(),
                target: target.into(),
                since,
            };
            app.ctx.config.countdown_events = vec![
                event("Launch", "2999-01-01", false),
                event("Sober", "2023-02-14T08:00:00", true),
                event("Broken", "not a date", false),
            ];
            app.ctx.sunrise_sunset = Some(("06:00 AM".into(), "06:00 PM".into()));
            mode_mut::<StopwatchMode>(&mut app).laps = vec![1_000, 2_500, 61_000];
        }
        app.active_mode_index = mode;
        match overlay {
            0 => {}
            1 => app.open_settings(),
            2 => app.open_mode_dialog(),
            3 => app.open_countdown_dialog(),
            4 => {
                app.open_countdown_dialog();
                app.handle_countdown_dialog_key(key(KeyCode::Char('a')));
            }
            _ => app.show_help = true,
        }
        app
    }

    fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        terminal
    }

    /// Regression property for the settings dialog underflowing in a short
    /// terminal, widened to the whole app: every mode under every overlay draws at
    /// every terminal size up to 9 x 9, every height of an 80-column terminal, and
    /// some extreme shapes, without panicking. Selections are moved between sizes
    /// so scrolling is exercised.
    #[test]
    fn every_screen_renders_at_every_terminal_size() {
        let sizes: Vec<(u16, u16)> = (0..=9)
            .flat_map(|w| (0..=9).map(move |h| (w, h)))
            .chain((10..=45).map(|h| (80, h)))
            .chain([(120, 40), (300, 100), (1, 100), (400, 1), (30, 30)])
            .collect();
        // One thread per mode: each size is a fresh layout to solve, which is slow
        // in a debug build.
        std::thread::scope(|scope| {
            for mode in 0..MODES {
                let sizes = &sizes;
                scope.spawn(move || {
                    for overlay in 0..OVERLAYS.len() {
                        // The plain app differs only where a mode has an empty state.
                        for with_events in [true, false] {
                            if !with_events && overlay != 0 {
                                continue;
                            }
                            let mut app = app_showing(mode, overlay, with_events);
                            for (step, &(width, height)) in sizes.iter().enumerate() {
                                draw(&mut app, width, height);
                                if step % 3 == 0 {
                                    app.on_key_event(key(KeyCode::Down));
                                }
                            }
                        }
                    }
                });
            }
        });
    }

    /// The same for the clock's other faces: every font, tall or wide, in every
    /// display format, with the colon blinking, on small and ordinary terminals.
    #[test]
    fn the_clock_renders_in_every_font_and_format_at_any_size() {
        let mut app = quiet_app();
        app.ctx.colon_blink = true;
        app.ctx.time_format = sigye_core::TimeFormat::TwelveHour;
        app.ctx.color_theme = ColorTheme::GradientFire;
        app.ctx.animation_style = sigye_core::AnimationStyle::Wave;
        let fonts: Vec<String> = app
            .ctx
            .font_registry
            .list_fonts()
            .iter()
            .map(|f| f.to_string())
            .collect();
        for font in fonts {
            app.ctx.current_font = font;
            for _format in 0..4 {
                app.on_key_event(key(KeyCode::Char('f')));
                for (width, height) in [(0, 0), (1, 1), (7, 3), (20, 10), (80, 24), (500, 60)] {
                    draw(&mut app, width, height);
                }
            }
        }
    }

    /// Regression property for the help overlay cut one row short: on any terminal
    /// tall enough to hold it, the closing hint is on screen.
    #[test]
    fn the_help_overlay_shows_its_closing_hint_on_any_terminal_that_fits_it() {
        let mut app = app_showing(0, 5, false);
        let mut shortest = None;
        for height in 30..=60 {
            for width in [60, 61, 200] {
                let terminal = draw(&mut app, width, height);
                let shown = contains_text(terminal.backend(), "Press any key or click to close");
                if shown {
                    shortest.get_or_insert(height);
                }
                assert_eq!(shown, shortest.is_some(), "{width}x{height}");
            }
        }
        assert!(shortest.is_some_and(|height| height <= 45), "{shortest:?}");
    }

    /// Regression property for Ctrl+C being swallowed by dialogs: it quits from
    /// every mode under every overlay, in either letter case.
    #[test]
    fn ctrl_c_quits_from_every_screen() {
        for mode in 0..MODES {
            for (overlay, overlay_name) in OVERLAYS.iter().enumerate() {
                for letter in ['c', 'C'] {
                    let mut app = app_showing(mode, overlay, true);
                    app.running = true;

                    app.on_key_event(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL));

                    assert!(!app.running, "mode {mode} under {overlay_name}");
                }
            }
        }
    }

    /// Regression property for timers frozen while another mode was shown: a
    /// running Timer or Pomodoro finishes whichever mode is on screen.
    #[test]
    fn running_timers_finish_whichever_mode_is_shown() {
        for shown in 0..MODES {
            let mut app = quiet_app();
            // Back-date by seconds only: on Windows `Instant` counts from boot.
            let due = Instant::now() - Duration::from_millis(1500);
            let timer = mode_mut::<TimerMode>(&mut app);
            timer.toggle();
            (timer.remaining_secs, timer.last_tick) = (1, due);
            let ctx = RenderContext::for_test();
            let pomodoro = mode_mut::<PomodoroMode>(&mut app);
            pomodoro.toggle(&ctx);
            (pomodoro.remaining_secs, pomodoro.last_tick) = (1, due);
            app.active_mode_index = shown;

            app.update_modes();

            assert!(mode_mut::<TimerMode>(&mut app).completed, "shown: {shown}");
            let pomodoro = mode_mut::<PomodoroMode>(&mut app);
            assert_eq!(pomodoro.sessions_completed, 1, "shown: {shown}");
            assert!(pomodoro.phase.is_break());
            assert!(app.ctx.flash_intensity > 0.0);
        }
    }

    /// Regression property for a flash that never faded in some modes: it has
    /// decayed to nothing after its decay time whichever mode is shown. (The clock
    /// is left out: it starts a flash of its own whenever the second changes.)
    #[test]
    fn the_flash_decays_in_every_mode() {
        for shown in 1..MODES {
            let mut app = quiet_app();
            app.active_mode_index = shown;
            app.ctx.trigger_flash(1.0);
            app.ctx.flash_start = Some(Instant::now() - Duration::from_secs(2));

            app.update_modes();

            assert_eq!(app.ctx.flash_intensity, 0.0, "shown: {shown}");
        }
    }

    /// Everything the settings dialog can change, as the running app sees it.
    fn live_settings(app: &App) -> Vec<String> {
        let (ctx, config) = (&app.ctx, &app.ctx.config);
        vec![
            ctx.current_font.clone(),
            format!("{:?}", ctx.color_theme),
            format!("{:?}", ctx.time_format),
            ctx.show_seconds.to_string(),
            format!("{:?}", ctx.animation_style),
            format!("{:?}", ctx.animation_speed),
            format!("{:?}", ctx.background_style),
            ctx.colon_blink.to_string(),
            config.pomodoro_work_mins.to_string(),
            config.pomodoro_break_mins.to_string(),
            config.pomodoro_long_break_mins.to_string(),
            config.pomodoro_sound.to_string(),
            config.desktop_notifications.to_string(),
            config.timer_duration_mins.to_string(),
        ]
    }

    /// The same settings as they would be written to the config file.
    fn saved_settings(app: &App) -> Vec<String> {
        let config = &app.ctx.config;
        vec![
            config.font_name.clone(),
            format!("{:?}", config.color_theme),
            format!("{:?}", config.time_format),
            config.show_seconds.to_string(),
            format!("{:?}", config.animation_style),
            format!("{:?}", config.animation_speed),
            format!("{:?}", config.background_style),
            config.colon_blink.to_string(),
            config.pomodoro_work_mins.to_string(),
            config.pomodoro_break_mins.to_string(),
            config.pomodoro_long_break_mins.to_string(),
            config.pomodoro_sound.to_string(),
            config.desktop_notifications.to_string(),
            config.timer_duration_mins.to_string(),
        ]
    }

    /// Regression property for the notification toggle that needed a restart,
    /// for all fourteen settings: changing one in the dialog changes exactly that
    /// setting in the running app at once, Esc puts it back, and Enter saves it.
    #[test]
    fn every_setting_previews_live_reverts_on_cancel_and_saves_on_enter() {
        for field in 0..14 {
            for confirm in [KeyCode::Esc, KeyCode::Enter] {
                let mut app = quiet_app();
                let before = live_settings(&app);
                assert_eq!(saved_settings(&app), before);

                app.on_key_event(key(KeyCode::Char('s')));
                for _ in 0..field {
                    app.on_key_event(key(KeyCode::Down));
                }
                app.on_key_event(key(KeyCode::Right));

                let previewed = live_settings(&app);
                let changed: Vec<usize> = (0..14).filter(|&i| previewed[i] != before[i]).collect();
                assert_eq!(changed.len(), 1, "field {field} changed {changed:?}");

                app.on_key_event(key(confirm));
                assert!(!app.settings_dialog.visible);
                let expected = if confirm == KeyCode::Enter {
                    previewed
                } else {
                    before
                };
                assert_eq!(live_settings(&app), expected, "field {field}");
                assert_eq!(saved_settings(&app), expected, "field {field}");
            }
        }
    }

    /// Regression property for hints left on screen in screensaver mode: no mode
    /// draws any of its footer actions there, and every mode draws all of them
    /// otherwise.
    #[test]
    fn screensaver_mode_hides_every_footer_hint_in_every_mode() {
        for mode in 0..MODES {
            for with_events in [false, true] {
                for screensaver in [false, true] {
                    let mut app = app_showing(mode, 0, with_events);
                    app.ctx.screensaver_mode = screensaver;
                    let terminal = draw(&mut app, 160, 50);
                    for action in app.modes[mode].all_footer_actions() {
                        let hint = format!("[{}] {}", action.key_label, action.label);
                        let shown = contains_text(terminal.backend(), &hint);
                        assert_eq!(shown, !screensaver, "mode {mode}: {hint}");
                    }
                }
            }
        }
    }

    /// A snapshot of everything a stray mouse event could disturb.
    fn ui_state(app: &App) -> String {
        format!(
            "{} {} {} {:?} {:?} {:?} {:?}",
            app.running,
            app.active_mode_index,
            app.show_help,
            app.settings_dialog,
            app.mode_dialog,
            app.countdown_dialog,
            live_settings(app),
        )
    }

    /// Regression property for mouse-event flooding and for clicks that fired on
    /// press: nothing but a left-button release or a wheel step changes anything,
    /// in any mode, under any overlay. A left press is tried on every cell; the
    /// other events on every third.
    #[test]
    fn only_a_left_release_or_the_wheel_does_anything() {
        use MouseButton::{Left, Middle, Right};
        let inert = [
            MouseEventKind::Down(Left),
            MouseEventKind::Down(Right),
            MouseEventKind::Down(Middle),
            MouseEventKind::Up(Right),
            MouseEventKind::Up(Middle),
            MouseEventKind::Drag(Left),
            MouseEventKind::Drag(Right),
            MouseEventKind::Drag(Middle),
            MouseEventKind::Moved,
            MouseEventKind::ScrollLeft,
            MouseEventKind::ScrollRight,
        ];
        for mode in 0..MODES {
            for (overlay, overlay_name) in OVERLAYS.iter().enumerate() {
                let mut app = app_showing(mode, overlay, true);
                app.running = true;
                draw(&mut app, 80, 24);
                let before = ui_state(&app);
                for (i, kind) in inert.into_iter().enumerate() {
                    for cell in (0..80 * 24).step_by(if i == 0 { 1 } else { 3 }) {
                        app.on_mouse_event(MouseEvent {
                            kind,
                            column: cell % 80,
                            row: cell / 80,
                            modifiers: KeyModifiers::NONE,
                        });
                    }
                    assert_eq!(ui_state(&app), before, "{kind:?} under {overlay_name}");
                }
            }
        }
    }

    /// Regression property for `--bg` being registered as `--background`, widened
    /// to the values: both spellings of the flag parse, and every background,
    /// theme and mode can be selected by the name the app itself shows for it.
    #[test]
    fn every_name_the_app_shows_is_accepted_on_the_command_line() {
        for flag in ["--bg", "--background"] {
            let cli = Cli::try_parse_from(["sigye", flag, "matrix"]).unwrap();
            assert_eq!(cli.background.as_deref(), Some("matrix"));
        }

        let mut background = BackgroundStyle::default();
        let mut theme = ColorTheme::default();
        let mut mode = DisplayMode::default();
        for _ in 0..32 {
            for name in [background.display_name(), &format!("{background:?}")] {
                assert_eq!(parse_background_style(name), Some(background), "{name}");
                assert_eq!(
                    parse_background_style(&name.to_uppercase()),
                    Some(background)
                );
            }
            for name in [theme.display_name(), &format!("{theme:?}")] {
                assert_eq!(parse_color_theme(name), Some(theme), "{name}");
            }
            for name in [mode.display_name(), &format!("{mode:?}")] {
                assert_eq!(parse_display_mode(name), Some(mode), "{name}");
            }
            (background, theme, mode) = (background.next(), theme.next(), mode.next());
        }
        assert_eq!(parse_background_style("no such background"), None);
    }

    /// Invariant: the config file is user input, so no value in it may crash the
    /// app. Every number at its extremes, with every timer started and run to
    /// completion and every mode drawn.
    #[test]
    fn no_number_in_the_config_can_crash_the_app() {
        for value in [0, 1, u32::MAX / 60, u32::MAX / 60 + 1, u32::MAX] {
            let mut app = App::new(Config {
                pomodoro_work_mins: value,
                pomodoro_break_mins: value,
                pomodoro_long_break_mins: value,
                pomodoro_sessions_until_long: value,
                pomodoro_sessions_completed: value,
                pomodoro_total_focus_mins: value,
                timer_duration_mins: value,
                pomodoro_sound: false,
                desktop_notifications: false,
                ..Config::default()
            });
            app.ctx.config_path = context::test_config_path();
            for mode in 0..MODES {
                app.active_mode_index = mode;
                draw(&mut app, 80, 24);
                app.on_key_event(key(KeyCode::Char(' ')));
                for _phase in 0..3 {
                    let due = Instant::now() - Duration::from_secs(2);
                    let pomodoro = mode_mut::<PomodoroMode>(&mut app);
                    (pomodoro.remaining_secs, pomodoro.last_tick) = (1, due);
                    draw(&mut app, 80, 24);
                    app.on_key_event(key(KeyCode::Char(' ')));
                    app.on_key_event(key(KeyCode::Char('n')));
                    app.on_key_event(key(KeyCode::Char('r')));
                    app.on_key_event(key(KeyCode::Char('+')));
                }
            }
            app.open_settings();
            for _ in 0..14 {
                app.on_key_event(key(KeyCode::Right));
                app.on_key_event(key(KeyCode::Left));
                app.on_key_event(key(KeyCode::Left));
                app.on_key_event(key(KeyCode::Down));
                draw(&mut app, 80, 24);
            }
        }
    }

    /// Not a test: prints startup and per-frame timings for the shipped profile.
    /// `cargo test --release -p sigye --bin sigye bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark; prints timings"]
    fn bench() {
        use ratatui::{Terminal, backend::TestBackend};
        fn time(label: &str, runs: u32, mut run: impl FnMut()) {
            let start = Instant::now();
            for _ in 0..runs {
                run();
            }
            let micros = start.elapsed().as_secs_f64() * 1e6 / f64::from(runs);
            println!("{label:<34} {micros:>10.1} us");
        }

        time("startup FontRegistry::new", 50, || {
            std::hint::black_box(FontRegistry::new());
        });
        time("startup App::new", 50, || {
            std::hint::black_box(quiet_app());
        });
        // Fonts are parsed when first drawn, so startup is not over until a frame is.
        time("startup App::new + first frame", 50, || {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            let mut app = quiet_app();
            terminal.draw(|frame| app.render(frame)).unwrap();
        });
        for (width, height) in [(80, 24), (200, 60)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            time(
                &format!("frame {width}x{height} (empty draw)"),
                1000,
                || {
                    terminal.draw(|_| {}).unwrap();
                },
            );
            let mut style = BackgroundStyle::None;
            loop {
                if style != BackgroundStyle::Weather {
                    let mut app = quiet_app();
                    app.ctx.background_style = style;
                    app.update_background_monitors();
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    time(&format!("frame {width}x{height} {style:?}"), 1000, || {
                        terminal.draw(|frame| app.render(frame)).unwrap();
                    });
                }
                style = style.next();
                if style == BackgroundStyle::None {
                    break;
                }
            }
        }
    }
}
