//! Interactive terminal UI: pick a domain and problem, tune the solver, run it and view the plan.
//!
//! The UI is a plain draw/poll/tick loop:
//!
//! ```mermaid
//! flowchart LR
//!     draw[view::render] --> poll[events::poll_event]
//!     poll --> handle[handle_event]
//!     handle -->|quit| exit([restore terminal])
//!     handle --> tick[App::tick]
//!     tick --> draw
//! ```
//!
//! Grounding and searches run on a background thread ([`solver`]); [`App::tick`] picks up
//! their result.

use std::ops::ControlFlow;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use crossterm::event::{MouseEvent, MouseEventKind};

use miniplan::pddl_io::load_pddl_bundle;

mod app;
mod events;
mod solver;
#[cfg(test)]
mod test_support;
mod view;

use app::{App, AppFocus, SolvingState};
use events::AppEvent;

/// How long one poll waits for input before the loop ticks and redraws anyway.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Loads `files`, takes over the terminal and runs the TUI until the user quits.
///
/// The terminal is restored even when the loop fails.
///
/// # Errors
///
/// Returns an error when the files cannot be loaded, contain no domain or no problem, or
/// drawing to the terminal fails.
pub fn run(files: &[impl AsRef<Path>]) -> Result<()> {
    let bundle = load_pddl_bundle(files).context("Failed to load PDDL files")?;

    if bundle.domains.is_empty() {
        bail!("no domain definition found in provided files");
    }

    if bundle.problems.is_empty() {
        bail!("no problem definition found in provided files");
    }

    let mut terminal = ratatui::init();
    crossterm::execute!(std::io::stderr(), crossterm::event::EnableMouseCapture).ok();
    let mut app = App::new(bundle);

    let res = run_app(&mut terminal, &mut app);

    crossterm::execute!(std::io::stderr(), crossterm::event::DisableMouseCapture).ok();
    ratatui::restore();
    res
}

/// Runs the draw, poll and tick loop until an event asks to quit.
///
/// # Errors
///
/// Returns an error when drawing to the terminal fails.
fn run_app(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| view::render(f, app))?;

        if let Some(event) = events::poll_event(POLL_INTERVAL)
            && handle_event(app, event).is_break()
        {
            return Ok(());
        }

        app.tick();
    }
}

/// Applies one event to `app`; global shortcuts first, everything else goes to [`App::on_key`].
///
/// Returns [`ControlFlow::Break`] when the TUI should exit.
fn handle_event(app: &mut App, event: AppEvent) -> ControlFlow<()> {
    match event {
        AppEvent::Quit => return ControlFlow::Break(()),
        AppEvent::Mouse(mouse) => handle_mouse(app, mouse),
        AppEvent::Escape if app.solving_state == SolvingState::Running => cancel_solving(app),
        AppEvent::Char('r') if is_shortcut_free(app) => app.reset_to_start(),
        AppEvent::Char('w') if is_shortcut_free(app) => write_solved_plan(app),
        _ => {
            app.on_key(event);
            if app
                .outcome
                .as_ref()
                .is_some_and(|r| matches!(r, Err(e) if e == "quit"))
            {
                return ControlFlow::Break(());
            }
        }
    }

    ControlFlow::Continue(())
}

/// Whether letter shortcuts apply: no modal is open and the focused text field, if any, is
/// not being edited.
///
/// Tab and clicks move the focus without leaving edit mode, so edit mode only counts while
/// its field still has the focus.
fn is_shortcut_free(app: &App) -> bool {
    app.modal.is_none()
        && !app
            .editing_input
            .is_some_and(|field| app.focus == AppFocus::InputField(field))
}

/// Forwards clicks and wheel scrolling to [`App::on_mouse`]; other mouse events are dropped.
fn handle_mouse(app: &mut App, mouse: MouseEvent) {
    if let MouseEventKind::Down(_) | MouseEventKind::ScrollDown | MouseEventKind::ScrollUp =
        mouse.kind
    {
        app.on_mouse(mouse.kind, mouse.column, mouse.row);
    }
}

/// Abandons the running search: its channel is dropped and the outcome becomes "cancelled".
///
/// The solver thread keeps running in the background until it finishes on its own; until
/// then [`App::abandoned`] keeps a new search from starting.
fn cancel_solving(app: &mut App) {
    app.abandon_search();
    app.solving_state = SolvingState::Failed;
    app.outcome = Some(Err("cancelled".to_string()));
}

/// Writes the solved plan to the configured output file and flashes the result.
///
/// Stdout is refused: the UI draws there, so the plan would be lost when the UI closes.
fn write_solved_plan(app: &mut App) {
    let Some(plan) = &app.solved_plan else {
        app.set_flash_error("No plan to write".to_string());
        return;
    };

    if matches!(app.output_path.as_str(), "" | "-") {
        app.set_flash_error("Set Output to a file path first".to_string());
        return;
    }

    let message = match crate::plan_writer::write_plan(plan, &app.output_format, &app.output_path) {
        Ok(()) => "Plan written successfully".to_string(),
        Err(e) => format!("Failed to write plan: {e}"),
    };
    app.set_flash_error(message);
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyModifiers, MouseButton};
    use miniplan::plan::{Plan, PlanStep};
    use miniplan::task::OpId;

    use super::*;
    use crate::plan_writer::OutputFormat;
    use crate::tui::app::{InputField, ModalKind};
    use crate::tui::test_support::{draw, gripper_app, temp_path, wait_for_solve};

    /// A mouse event of `kind` at `column`, `row` without modifiers.
    const fn mouse(kind: MouseEventKind, column: u16, row: u16) -> AppEvent {
        AppEvent::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    /// An app over gripper-2 whose search has already finished with a plan.
    fn solved_app() -> App {
        let mut app = gripper_app();
        app.on_key(AppEvent::Char('s'));
        wait_for_solve(&mut app);
        app
    }

    /// Ctrl+C and `q` end the loop; ordinary keys keep it running.
    #[test]
    fn quit_events_break() {
        let mut app = gripper_app();

        assert!(handle_event(&mut app, AppEvent::Tick).is_continue());
        assert!(handle_event(&mut app, AppEvent::Down).is_continue());
        assert!(handle_event(&mut app, AppEvent::Quit).is_break());
        assert!(handle_event(&mut app, AppEvent::Char('q')).is_break());
    }

    /// Escape during a search cancels it: the channel is dropped and the outcome says so.
    #[test]
    fn escape_cancels_running_search() {
        let mut app = gripper_app();
        app.on_key(AppEvent::Char('s'));
        assert_eq!(app.solving_state, SolvingState::Running);

        let flow = handle_event(&mut app, AppEvent::Escape);

        assert!(flow.is_continue());
        assert!(app.rx.is_none());
        assert_eq!(app.solving_state, SolvingState::Failed);
        assert!(matches!(app.outcome, Some(Err(ref e)) if e == "cancelled"));
    }

    /// `r` resets to the domain list, but not while a modal is open.
    #[test]
    fn r_resets_outside_modal() {
        let mut app = solved_app();
        app.focus = AppFocus::CommandBar;

        assert!(handle_event(&mut app, AppEvent::Char('r')).is_continue());
        assert_eq!(app.focus, AppFocus::DomainList);
        assert!(app.solved_plan.is_none());

        app.modal = Some(ModalKind::Heuristic);
        app.focus = AppFocus::CommandBar;
        assert!(handle_event(&mut app, AppEvent::Char('r')).is_continue());
        assert_eq!(app.focus, AppFocus::CommandBar);
        assert_eq!(app.modal, Some(ModalKind::Heuristic));
    }

    /// While a text field is edited, `r` and `w` are typed into it instead of acting as shortcuts.
    #[test]
    fn r_and_w_are_text_while_editing() {
        let mut app = solved_app();
        app.focus = AppFocus::InputField(InputField::OutputPath);
        app.output_path.clear();
        app.editing_input = Some(InputField::OutputPath);
        let plan = app.solved_plan.clone();

        for c in "rw/tmp/rw.txt".chars() {
            assert!(handle_event(&mut app, AppEvent::Char(c)).is_continue());
        }

        assert_eq!(app.output_path, "rw/tmp/rw.txt");
        assert_eq!(app.focus, AppFocus::InputField(InputField::OutputPath));
        assert_eq!(app.solved_plan, plan);
        assert!(app.flash_error.is_none());
    }

    /// Leaving an edited field with Tab gives `w` back its shortcut meaning.
    #[test]
    fn w_writes_after_tabbing_out_of_field() {
        let mut app = solved_app();
        let path = temp_path("tab-out.txt");
        app.focus = AppFocus::InputField(InputField::OutputPath);
        app.output_path.clear();
        for c in path.to_string_lossy().chars() {
            assert!(handle_event(&mut app, AppEvent::Char(c)).is_continue());
        }

        assert!(handle_event(&mut app, AppEvent::Tab).is_continue());
        assert!(handle_event(&mut app, AppEvent::Char('w')).is_continue());

        let written = std::fs::read_to_string(&path);
        let _ = std::fs::remove_file(&path);
        assert!(written.is_ok(), "plan not written: {:?}", app.flash_error);
    }

    /// `w` without a plan flashes a notice instead of writing.
    #[test]
    fn w_without_plan_flashes() {
        let mut app = gripper_app();

        assert!(handle_event(&mut app, AppEvent::Char('w')).is_continue());

        assert_eq!(app.flash_error.as_deref(), Some("No plan to write"));
    }

    /// `w` writes the solved plan to the output path in the chosen format.
    #[test]
    fn w_writes_plan_to_file() {
        let mut app = solved_app();
        let path = temp_path("w-writes.json");
        app.output_path = path.to_string_lossy().into_owned();
        app.output_format = OutputFormat::Json;

        assert!(handle_event(&mut app, AppEvent::Char('w')).is_continue());

        let written = std::fs::read_to_string(&path).expect("plan file written");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            app.flash_error.as_deref(),
            Some("Plan written successfully")
        );
        assert!(written.contains("\"length\": 7"), "{written}");
    }

    /// Regression: `-` printed the plan into the UI and claimed success.
    #[test]
    fn w_refuses_stdout() {
        let mut app = solved_app();
        app.output_path = "-".to_owned();

        assert!(handle_event(&mut app, AppEvent::Char('w')).is_continue());

        assert_eq!(
            app.flash_error.as_deref(),
            Some("Set Output to a file path first")
        );
    }

    /// A failing write is reported in the flash line.
    #[test]
    fn w_reports_write_failure() {
        let mut app = solved_app();
        app.output_path = temp_path("no-such-dir")
            .join("plan.txt")
            .to_string_lossy()
            .into_owned();

        assert!(handle_event(&mut app, AppEvent::Char('w')).is_continue());

        let flash = app.flash_error.expect("flash is set");
        assert!(flash.starts_with("Failed to write plan: "), "{flash}");
    }

    /// Clicks and wheel events reach the app; pointer moves are dropped.
    #[test]
    fn mouse_events_are_forwarded() {
        let mut app = gripper_app();
        app.solved_plan = Some(Plan {
            steps: vec![PlanStep {
                op_id: Some(OpId(0)),
                op_name: "only".to_owned(),
            }],
            cost: 1.0,
            partial_order: None,
        });
        draw(&mut app, 120, 40);
        let plan = app.areas.plan.expect("plan area");
        let (col, row) = (plan.x + 1, plan.y + 1);

        assert!(handle_event(&mut app, mouse(MouseEventKind::Moved, col, row)).is_continue());
        assert_eq!(app.focus, AppFocus::DomainList);

        let flow = handle_event(
            &mut app,
            mouse(MouseEventKind::Down(MouseButton::Left), col, row),
        );
        assert!(flow.is_continue());
        assert_eq!(app.focus, AppFocus::PlanScroll);

        assert!(handle_event(&mut app, mouse(MouseEventKind::ScrollDown, col, row)).is_continue());
        assert_eq!(app.plan_scroll_offset, 1);
        assert!(handle_event(&mut app, mouse(MouseEventKind::ScrollUp, col, row)).is_continue());
        assert_eq!(app.plan_scroll_offset, 0);
    }
}
