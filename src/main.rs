//! ratl — declarative terminal dialogs powered by ratatui.

mod app;
mod graphs;
mod markup;
mod model;
mod ratml;
mod ui;

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use crossterm::event::{self, Event, KeyEventKind, MouseButton, MouseEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use serde_json::json;

use app::{App, KeyAction, Outcome, OutcomeAction};
use model::{Dialog, control_count};

const DEFAULT_FILE: &str = "ratl.ratml";

#[derive(Debug, Parser)]
#[command(
    name = "ratl",
    version,
    about = "Declarative terminal dialogs powered by ratatui",
    long_about = "Read a .ratml dialog description, display it in the terminal, and print the result as JSON.\n\nIf FILE is omitted, ratl looks for ./ratl.ratml, then reads a .ratml or JSON object from stdin when stdin is not a terminal."
)]
struct Cli {
    /// .ratml dialog file to load ("-" reads stdin)
    file: Option<PathBuf>,

    /// JSON dialog file to load
    #[arg(long, value_name = "FILE", conflicts_with = "file")]
    json: Option<PathBuf>,

    /// Validate the document and report a summary without opening the TUI
    #[arg(long)]
    validate: bool,

    /// Open the scrollable .ratml reference page
    #[arg(long)]
    schema: bool,

    /// Output format for submitted values
    #[arg(long, value_enum, default_value_t = OutputFormat::Json)]
    output_format: OutputFormat,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Json,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ratl: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();

    if cli.schema {
        let reference = load_schema_reference()?;
        let mut dialog = parse_dialog(&reference)?;
        dialog.base_dir = std::env::current_dir().ok();
        let _ = run_tui(dialog)?;
        return Ok(ExitCode::SUCCESS);
    }

    let dialog = load_dialog(&cli)?;
    dialog.validate().map_err(anyhow::Error::msg)?;

    if cli.validate {
        let summary = json!({
            "valid": true,
            "title": dialog.title,
            "schema": dialog.schema,
            "controls": control_count(&dialog.children),
            "buttons": dialog.buttons.len(),
        });
        println!("{summary}");
        return Ok(ExitCode::SUCCESS);
    }

    let outcome = run_tui(dialog)?;
    match cli.output_format {
        OutputFormat::Json => println!("{}", serde_json::to_string(&outcome.to_json())?),
    }
    Ok(match outcome.action {
        OutcomeAction::Submit => ExitCode::SUCCESS,
        OutcomeAction::Cancel => ExitCode::from(1),
    })
}

fn load_dialog(cli: &Cli) -> Result<Dialog> {
    if let Some(path) = &cli.json {
        let raw = read_dialog_file(path)?;
        let mut dialog = serde_json::from_str::<Dialog>(&raw).context("invalid JSON dialog")?;
        dialog.hoist_layout_buttons();
        dialog.base_dir = dialog_base_dir(path);
        return Ok(dialog);
    }

    if let Some(file) = &cli.file {
        if file
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            bail!("JSON dialog files need the --json FILE option");
        }
        let raw = read_dialog_file(file)?;
        let mut dialog = parse_dialog(&raw)?;
        dialog.base_dir = dialog_base_dir(file);
        return Ok(dialog);
    }

    let default_file = Path::new(DEFAULT_FILE);
    if default_file.is_file() {
        let raw = read_dialog_file(default_file)?;
        let mut dialog = parse_dialog(&raw)?;
        dialog.base_dir = dialog_base_dir(default_file);
        return Ok(dialog);
    }

    if !io::stdin().is_terminal() {
        let mut buffer = String::new();
        io::stdin()
            .read_to_string(&mut buffer)
            .context("failed to read .ratml dialog from stdin")?;
        let mut dialog = parse_dialog(&buffer)?;
        dialog.base_dir = std::env::current_dir().ok();
        return Ok(dialog);
    }

    bail!("no dialog file given; pass a .ratml file, use --json FILE, or create {DEFAULT_FILE}");
}

fn dialog_base_dir(path: &Path) -> Option<PathBuf> {
    if path == Path::new("-") {
        return std::env::current_dir().ok();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    Some(if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    })
}

fn load_schema_reference() -> Result<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("reference.ratml"));
        candidates.push(dir.join("../share/ratl/reference.ratml"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".local/share/ratl/reference.ratml"));
    }
    candidates.push(PathBuf::from("/usr/share/ratl/reference.ratml"));
    candidates.push(PathBuf::from("/usr/local/share/ratl/reference.ratml"));
    candidates.push(PathBuf::from("/usr/share/doc/ratl/reference.ratml"));
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("reference.ratml"));
    for path in candidates {
        if path.is_file() {
            return std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()));
        }
    }
    bail!("reference.ratml not found; install the ratl package schema file")
}

fn parse_dialog(raw: &str) -> Result<Dialog> {
    let raw = raw.trim_start_matches('\u{feff}').trim_start();
    if raw.starts_with('<') {
        ratml::parse_dialog(raw)
    } else if raw.starts_with('{') {
        let mut dialog: Dialog = serde_json::from_str(raw).context("invalid dialog JSON")?;
        dialog.hoist_layout_buttons();
        Ok(dialog)
    } else {
        bail!("expected a .ratml XML document or a JSON dialog object")
    }
}

fn read_dialog_file(path: &Path) -> Result<String> {
    if path == Path::new("-") {
        let mut buffer = String::new();
        io::stdin()
            .read_to_string(&mut buffer)
            .context("failed to read .ratml dialog from stdin")?;
        return Ok(buffer);
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn run_tui(dialog: Dialog) -> Result<Outcome> {
    // Dialog source may arrive on stdin (`cat dialog.ratml | ratl`), so stdin
    // does not have to be the terminal. Key events and raw mode come from the
    // controlling terminal (/dev/tty), which crossterm opens itself. Only fail
    // when there is no terminal at all (cron, a bare SSH command, CI).
    if !has_controlling_terminal() {
        bail!(
            "ratl needs a controlling terminal to show the dialog \
             (use --validate for non-interactive checks)"
        );
    }

    let mut app = App::new(dialog).map_err(anyhow::Error::msg)?;
    let mut session = TerminalSession::new()?;
    let mut pending_scrolls: VecDeque<(u16, u16, i32)> = VecDeque::new();
    let mut next_scroll_frame = Instant::now();
    let mut redraw = true;

    loop {
        if redraw {
            session.terminal.draw(|frame| ui::draw(frame, &mut app))?;
            redraw = false;
        }

        let scroll_ready = !pending_scrolls.is_empty() && Instant::now() >= next_scroll_frame;
        if !scroll_ready {
            if pending_scrolls.is_empty() {
                let event = event::read().context("failed to read terminal input")?;
                match process_terminal_event(event, &mut app, &mut pending_scrolls)? {
                    InputOutcome::NoRedraw => {}
                    InputOutcome::Redraw => redraw = true,
                    InputOutcome::Finish(outcome) => return Ok(outcome),
                }
            } else {
                // Wait for more input or the next animation frame, whichever
                // arrives first.
                let wait = next_scroll_frame.saturating_duration_since(Instant::now());
                if event::poll(wait).context("failed to poll terminal input")? {
                    let event = event::read().context("failed to read terminal input")?;
                    match process_terminal_event(event, &mut app, &mut pending_scrolls)? {
                        InputOutcome::NoRedraw => {}
                        InputOutcome::Redraw => redraw = true,
                        InputOutcome::Finish(outcome) => return Ok(outcome),
                    }
                }
            }
            // Drain already-queued input once per frame so fast key repeat and
            // wheel bursts don't make the UI paint every intermediate event.
            while event::poll(Duration::ZERO).context("failed to poll terminal input")? {
                let event = event::read().context("failed to read terminal input")?;
                match process_terminal_event(event, &mut app, &mut pending_scrolls)? {
                    InputOutcome::NoRedraw => {}
                    InputOutcome::Redraw => redraw = true,
                    InputOutcome::Finish(outcome) => return Ok(outcome),
                }
            }
        }

        if !pending_scrolls.is_empty() && Instant::now() >= next_scroll_frame {
            // One wheel input per rendered frame. App::handle_scroll caps that
            // frame to SCROLL_FRAME_MAX_LINES rows, so a queued swipe plays out
            // as a smooth animation instead of jumping several screens.
            while let Some((column, row, direction)) = pending_scrolls.pop_front() {
                if app.handle_scroll(column, row, direction) {
                    redraw = true;
                    next_scroll_frame = Instant::now() + SCROLL_FRAME_INTERVAL;
                    break;
                }
            }
        }
    }
}

/// Minimum time between animated scroll frames, about 60 frames per second.
const SCROLL_FRAME_INTERVAL: Duration = Duration::from_millis(16);

enum InputOutcome {
    NoRedraw,
    Redraw,
    Finish(Outcome),
}

fn process_terminal_event(
    event: Event,
    app: &mut App,
    pending_scrolls: &mut VecDeque<(u16, u16, i32)>,
) -> Result<InputOutcome> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => match app.handle_key(key) {
            KeyAction::Continue => Ok(InputOutcome::Redraw),
            KeyAction::Finish(outcome) => Ok(InputOutcome::Finish(outcome)),
        },
        Event::Key(_) => Ok(InputOutcome::NoRedraw),
        Event::Mouse(mouse) => {
            let click_button = match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => Some(MouseButton::Left),
                MouseEventKind::Down(MouseButton::Right) => Some(MouseButton::Right),
                MouseEventKind::ScrollUp => {
                    pending_scrolls.push_back((mouse.column, mouse.row, -1));
                    return Ok(InputOutcome::NoRedraw);
                }
                MouseEventKind::ScrollDown => {
                    pending_scrolls.push_back((mouse.column, mouse.row, 1));
                    return Ok(InputOutcome::NoRedraw);
                }
                _ => None,
            };
            if let Some(button) = click_button
                && let KeyAction::Finish(outcome) =
                    app.handle_mouse(mouse.column, mouse.row, button)
            {
                return Ok(InputOutcome::Finish(outcome));
            }
            Ok(InputOutcome::Redraw)
        }
        Event::Resize(_, _) => Ok(InputOutcome::Redraw),
        _ => Ok(InputOutcome::NoRedraw),
    }
}

/// Whether the process can open the controlling terminal for both input and
/// output. `stdin` being a pipe is fine: the JSON came from it, and crossterm
/// reads key events from `/dev/tty`.
fn has_controlling_terminal() -> bool {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .is_ok()
}

// The UI normally goes to stdout. When stdout is redirected or captured (for
// example `result=$(ratl ...)`), draw on the controlling terminal instead so
// the JSON result can still be written to stdout. stdin may be a pipe (the
// dialog source); key events come from the controlling terminal.
fn terminal_output() -> Result<Box<dyn Write>> {
    if io::stdout().is_terminal() {
        return Ok(Box::new(io::stdout()));
    }
    let tty = OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .context("ratl needs an interactive terminal (stdout is not a terminal and /dev/tty cannot be opened)")?;
    Ok(Box::new(tty))
}

fn leave_alternate_screen() {
    if let Ok(mut output) = terminal_output() {
        let _ = execute!(
            output,
            crossterm::event::DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = output.flush();
    }
}

struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Box<dyn Write>>>,
}

impl TerminalSession {
    fn new() -> Result<Self> {
        let mut output = terminal_output()?;
        enable_raw_mode().context("failed to enable raw terminal mode")?;
        if let Err(error) = execute!(
            output,
            EnterAlternateScreen,
            crossterm::event::EnableMouseCapture
        ) {
            let _ = disable_raw_mode();
            return Err(error).context("failed to enter the alternate screen");
        }
        match Terminal::new(CrosstermBackend::new(output)) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(error) => {
                let _ = disable_raw_mode();
                leave_alternate_screen();
                Err(error).context("failed to initialize terminal")
            }
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = self.terminal.show_cursor();
        let _ = execute!(
            self.terminal.backend_mut(),
            crossterm::event::DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = self.terminal.flush();
    }
}
