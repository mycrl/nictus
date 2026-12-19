use std::{io, sync::Arc, time::Duration};

use anyhow::Result;
use nictus_core::receiver::{
    AudioPlaybackState, VideoEnhancementQuality, VideoEnhancementState, stats::ReceiverStats,
};
use nictus_gateway::VideoCodec;
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    crossterm::{
        cursor::{Hide, Show},
        event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    controller::UserAction,
    model::{BrokerStatus, Model, ModelSnapshot},
};

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    }
}

/// Runs the terminal UI until the user quits.
pub fn run(model: Arc<Model>, actions: UnboundedSender<UserAction>) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;
    let _guard = TerminalGuard;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    terminal.clear()?;

    loop {
        let snapshot = model.snapshot();
        terminal.draw(|frame| render(frame, &snapshot))?;

        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && handle_key(&model, &actions, key)
        {
            break;
        }
    }

    Ok(())
}

fn handle_key(model: &Arc<Model>, actions: &UnboundedSender<UserAction>, key: KeyEvent) -> bool {
    if matches!(key.kind, KeyEventKind::Release) {
        return false;
    }

    if (key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')))
        || matches!(key.code, KeyCode::Char('q'))
    {
        let _ = actions.send(UserAction::Quit);

        return true;
    }

    let snapshot = model.snapshot();
    let has_session = snapshot.opening_agent.is_some() || snapshot.active.is_some();

    match key.code {
        KeyCode::Up | KeyCode::Char('k') if !has_session => model.select_previous_agent(),
        KeyCode::Down | KeyCode::Char('j') if !has_session => model.select_next_agent(),
        KeyCode::Enter if !has_session => {
            if let Some((agent, settings)) = snapshot.selected_settings()
                && !snapshot.agent_busy(&agent.id)
            {
                let _ = actions.send(UserAction::Connect {
                    agent_id: agent.id,
                    settings,
                });
            }
        }
        KeyCode::Char('c') if !has_session => model.cycle_codec(),
        KeyCode::Char('v') if !has_session => model.cycle_resolution(),
        KeyCode::Char('f') if !has_session => model.cycle_fps(),
        KeyCode::Char('+') | KeyCode::Char('=') if !has_session => model.adjust_bitrate(1000),
        KeyCode::Char('-') | KeyCode::Char('_') if !has_session => {
            model.adjust_bitrate(-1000);
        }
        KeyCode::Char('r') if !has_session => {
            let _ = actions.send(UserAction::Reconnect);
        }
        KeyCode::Char('a') => {
            let _ = actions.send(UserAction::ToggleAudio);
        }
        KeyCode::Char('m') => {
            let _ = actions.send(UserAction::ToggleControl);
        }
        KeyCode::Char('e') => {
            let _ = actions.send(UserAction::CycleEnhancement);
        }
        KeyCode::Char('d') | KeyCode::Esc if snapshot.active.is_some() => {
            let _ = actions.send(UserAction::Disconnect);
        }
        _ => {}
    }

    false
}

fn render(frame: &mut Frame, snapshot: &ModelSnapshot) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(12),
        ])
        .split(area);

    render_header(frame, chunks[0], snapshot);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(chunks[1]);
    render_nodes(frame, body[0], snapshot);
    render_details(frame, body[1], snapshot);
    render_session(frame, chunks[2], snapshot);
}

fn render_header(frame: &mut Frame, area: Rect, snapshot: &ModelSnapshot) {
    let status_color = match snapshot.broker_status {
        BrokerStatus::Connecting => Color::Yellow,
        BrokerStatus::Connected => Color::Green,
        BrokerStatus::Disconnected(_) => Color::Red,
    };
    let status = match &snapshot.broker_status {
        BrokerStatus::Connecting => "connecting".to_owned(),
        BrokerStatus::Connected => "connected".to_owned(),
        BrokerStatus::Disconnected(reason) => format!("disconnected: {reason}"),
    };
    let line = Line::from(vec![
        Span::styled(
            " Nictus Console ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  broker: {}  |  ", snapshot.broker_url)),
        Span::styled(status, Style::default().fg(status_color)),
        Span::raw("  |  q: quit"),
    ]);
    let block = Block::default().borders(Borders::ALL);
    frame.render_widget(Paragraph::new(line).block(block), area);
}

fn render_nodes(frame: &mut Frame, area: Rect, snapshot: &ModelSnapshot) {
    let mut lines = Vec::new();

    for (index, agent) in snapshot.agents.iter().enumerate() {
        let selected = index == snapshot.selected_agent;
        let marker = if selected { "▶ " } else { "  " };
        let busy = if snapshot.agent_busy(&agent.id) {
            " [busy]"
        } else {
            ""
        };
        let title = format!("{marker}{} ({}){busy}", agent.name, short_id(&agent.id));
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(title, style)));
        lines.push(Line::from(Span::styled(
            format!(
                "    {} | {} resolutions | {} frame rates",
                agent
                    .capabilities
                    .codecs
                    .iter()
                    .map(|codec| codec_label(*codec))
                    .collect::<Vec<_>>()
                    .join(", "),
                agent.capabilities.resolutions.len(),
                agent.capabilities.frame_rates.len(),
            ),
            Style::default().fg(Color::DarkGray),
        )));
    }

    if lines.is_empty() {
        lines.push(Line::from("No nodes connected"));
        lines.push(Line::from(Span::styled(
            "Waiting for the broker; press r to reconnect.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    let block = Block::default().borders(Borders::ALL).title(" Nodes ");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_details(frame: &mut Frame, area: Rect, snapshot: &ModelSnapshot) {
    let mut lines = Vec::new();

    if let Some(agent) = snapshot.selected_agent() {
        lines.push(Line::from(format!("Node: {}", agent.name)));
        lines.push(Line::from(format!("ID: {}", agent.id)));
        lines.push(Line::from(format!(
            "Codecs: {}",
            marked_values(
                &agent.capabilities.codecs,
                snapshot.selected_codec,
                |codec| codec_label(codec).to_owned(),
            )
        )));
        lines.push(Line::from(format!(
            "Resolutions: {}",
            marked_values(
                &agent.capabilities.resolutions,
                snapshot.selected_resolution,
                |resolution| format!("{}x{}", resolution.width, resolution.height),
            )
        )));
        lines.push(Line::from(format!(
            "Frame rates: {}",
            marked_values(
                &agent.capabilities.frame_rates,
                snapshot.selected_fps,
                |fps| format!("{fps}"),
            )
        )));
        lines.push(Line::from(format!(
            "Bitrate: {} kbps  (+ / -)",
            snapshot.bitrate_kbps
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(
            "Enter: connect   c: codec   v: resolution   f: frame rate",
        ));
        lines.push(Line::from("+/-: bitrate   r: reconnect broker   q: quit"));

        if snapshot.active.is_some() || snapshot.opening_agent.is_some() {
            lines.push(Line::from(Span::styled(
                "Disconnect the active session before changing nodes or settings.",
                Style::default().fg(Color::Yellow),
            )));
        }
    } else {
        lines.push(Line::from("No node selected"));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Node Settings ");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_session(frame: &mut Frame, area: Rect, snapshot: &ModelSnapshot) {
    let mut lines = Vec::new();

    if let Some(agent_id) = &snapshot.opening_agent {
        lines.push(Line::from(Span::styled(
            format!("Opening session for {}...", short_id(agent_id)),
            Style::default().fg(Color::Yellow),
        )));
    }

    if let Some(active) = &snapshot.active {
        lines.push(Line::from(format!(
            "Session {} | {} | State: {:?}",
            short_id(&active.session_id),
            active.agent_name,
            active.state
        )));
        lines.push(Line::from(format!(
            "Video: {} {}x{} @ {} fps, {} kbps",
            codec_label(active.settings.codec),
            active.settings.resolution.width,
            active.settings.resolution.height,
            active.settings.fps,
            active.settings.bitrate_kbps
        )));

        if let Some(stats) = active.stats {
            lines.extend(render_stats(stats));
        } else {
            lines.push(Line::from("Waiting for media statistics..."));
            lines.push(Line::from(""));
        }

        lines.push(Line::from(vec![
            audio_span(snapshot),
            Span::raw("  "),
            toggle_span("Control", snapshot.control_enabled, "m"),
            Span::raw("  "),
            enhancement_span(snapshot),
            Span::raw(format!(
                "  Host cursor: {}",
                if snapshot.host_cursor_visible {
                    "visible"
                } else {
                    "hidden"
                }
            )),
        ]));
        lines.push(Line::from(
            "Focus the video window for input while Control is ON. d/Esc: disconnect.",
        ));
    } else if snapshot.opening_agent.is_none() {
        lines.push(Line::from(
            "Not connected. Select a node and press Enter to open a session.",
        ));
        lines.push(Line::from(vec![
            audio_span(snapshot),
            Span::raw("  "),
            toggle_span("Control", snapshot.control_enabled, "m"),
            Span::raw("  "),
            enhancement_span(snapshot),
        ]));
        lines.push(Line::from(
            "a: audio   m: control   e: RTX enhancement   q: quit",
        ));
    }

    for message in snapshot.messages.iter().rev().take(2).rev() {
        let style = if message.starts_with("error:") {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        lines.push(Line::from(Span::styled(message.clone(), style)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Session & Statistics ");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_stats(stats: ReceiverStats) -> [Line<'static>; 2] {
    [
        Line::from(format!(
            "FPS {:.1} | Bitrate {:.2} Mbps | Latency {:.1} ms | RTT {:.1} ms | Loss {:.1}%",
            stats.frames_per_second,
            stats.bitrate_kbps / 1000.0,
            stats.latency_ms,
            stats.round_trip_ms,
            stats.packet_loss_percent
        )),
        Line::from(format!(
            "Jitter {:.1} ms | Decode {:.2} ms | Jitter buffer {:.1} ms | Dropped {} | Decoded {}",
            stats.jitter_ms,
            stats.decode_ms,
            stats.jitter_buffer_ms,
            stats.frames_dropped,
            stats.frames_decoded
        )),
    ]
}

fn toggle_span(label: &str, enabled: bool, key: &str) -> Span<'static> {
    if enabled {
        Span::styled(
            format!("{label}: ON ({key})"),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!("{label}: off ({key})"),
            Style::default().fg(Color::DarkGray),
        )
    }
}

fn audio_span(snapshot: &ModelSnapshot) -> Span<'static> {
    if snapshot.audio_state == AudioPlaybackState::Unavailable {
        return Span::styled("Audio: unavailable (a)", Style::default().fg(Color::Red));
    }

    toggle_span("Audio", snapshot.audio_enabled, "a")
}

fn enhancement_label(snapshot: &ModelSnapshot) -> String {
    if !snapshot.enhancement_config.enabled {
        return "off".to_owned();
    }

    let quality = match snapshot.enhancement_config.quality {
        VideoEnhancementQuality::Low => "low",
        VideoEnhancementQuality::Medium => "medium",
        VideoEnhancementQuality::High => "high",
        VideoEnhancementQuality::Ultra => "ultra",
    };

    match snapshot.enhancement_state {
        VideoEnhancementState::Active => format!("{quality} active"),
        VideoEnhancementState::Unavailable => format!("{quality} unavailable"),
        VideoEnhancementState::Disabled => format!("{quality} pending"),
    }
}

fn enhancement_span(snapshot: &ModelSnapshot) -> Span<'static> {
    Span::styled(
        format!("Enhancement: {} (e)", enhancement_label(snapshot)),
        if snapshot.enhancement_state == VideoEnhancementState::Unavailable {
            Style::default().fg(Color::Red)
        } else if snapshot.enhancement_config.enabled {
            Style::default().fg(Color::Green)
        } else {
            Style::default().fg(Color::DarkGray)
        },
    )
}

fn marked_values<T: Copy>(values: &[T], selected: usize, format: impl Fn(T) -> String) -> String {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let text = format(*value);

            if index == selected {
                format!("[{text}]")
            } else {
                text
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::AVC => "H.264",
        VideoCodec::HEVC => "HEVC",
        VideoCodec::AV1 => "AV1",
    }
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
