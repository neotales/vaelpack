//! Terminal-independent representation of a release plan.

/// Checks display availability from explicit environment values without starting a toolkit.
/// On Windows a display is assumed available; elsewhere either non-empty value suffices.
#[must_use]
pub fn display_available(
    display: Option<&std::ffi::OsStr>,
    wayland: Option<&std::ffi::OsStr>,
) -> bool {
    cfg!(windows)
        || [display, wayland]
            .into_iter()
            .flatten()
            .any(|value| !value.is_empty())
}

/// Formats a build failure for GUI and TUI status without sensitive diagnostics.
#[must_use]
pub fn build_error_status(error: &vaelpack_plan::Error) -> String {
    error.to_string()
}

/// Returns the lines displayed for a release plan.
#[must_use]
pub fn plan_lines(plan: &vaelpack_plan::Plan) -> Vec<String> {
    let mut lines = vec![format!("{} {}", plan.project.name, plan.project.version)];
    for artifact in &plan.artifacts {
        lines.push(format!("{}: {}", artifact.id, artifact.path.display()));
    }
    for package in &plan.packages {
        let implemented = vaelpack_plan::FORMATS
            .iter()
            .any(|(name, supported)| *name == package.format && *supported);
        lines.push(format!(
            "{}: {}",
            package.format,
            if implemented {
                "implemented"
            } else {
                "not implemented"
            }
        ));
    }
    lines
}

/// Renders the scrollable plan and the fixed controls and status footer.
///
/// The plan scroll offset is clamped to the currently visible plan area.
pub fn render_plan(
    frame: &mut ratatui::Frame<'_>,
    plan: &vaelpack_plan::Plan,
    status: &str,
    scroll: &mut usize,
    footer_scroll: u16,
) {
    use ratatui::{
        layout::{Constraint, Layout},
        widgets::{Paragraph, Wrap},
    };

    let [body, footer] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(2)]).areas(frame.area());
    let lines = plan_lines(plan);
    *scroll = (*scroll).min(lines.len().saturating_sub(usize::from(body.height)));
    let visible = lines
        .iter()
        .skip(*scroll)
        .take(usize::from(body.height))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    frame.render_widget(Paragraph::new(visible), body);
    frame.render_widget(
        Paragraph::new(format!("PgDn footer  q: quit  p: package  r: reload  up/down: scroll\n{status}\nPgUp/PgDn: footer"))
            .wrap(Wrap { trim: false })
            .scroll((footer_scroll, 0)),
        footer,
    );
}
