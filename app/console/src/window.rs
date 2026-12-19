use std::{collections::HashMap, sync::Arc};

use tokio::sync::{mpsc::UnboundedSender, oneshot};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, WindowEvent},
    event_loop::ActiveEventLoop,
    window::{Window, WindowId},
};

use crate::command::SessionCommand;

/// Events sent from controller threads into the winit event loop.
pub enum UserEvent {
    /// Creates one resizable native video window.
    CreateWindow {
        /// Session token used to correlate window lifecycle events.
        token: u64,
        /// Window title.
        title: String,
        /// Initial client width in logical pixels.
        width: u32,
        /// Initial client height in logical pixels.
        height: u32,
        /// Session command sender receiving events from this window.
        commands: UnboundedSender<SessionCommand>,
        /// Delivers the created window, or a creation error, back to the
        /// controller.
        reply: oneshot::Sender<Result<Arc<Window>, String>>,
    },
    /// Detaches a session window from the event loop.
    CloseWindow {
        /// Session token of the window to close.
        token: u64,
    },
    /// Stops the winit event loop.
    Exit,
}

struct WindowContext {
    commands: UnboundedSender<SessionCommand>,
}

/// Winit application handler that owns native session windows.
pub struct WindowApplication {
    windows: HashMap<WindowId, WindowContext>,
    tokens: HashMap<u64, WindowId>,
}

impl WindowApplication {
    /// Creates an empty window application.
    pub fn new() -> Self {
        Self {
            windows: HashMap::new(),
            tokens: HashMap::new(),
        }
    }
}

impl ApplicationHandler<UserEvent> for WindowApplication {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::CreateWindow {
                token,
                title,
                width,
                height,
                commands,
                reply,
            } => {
                let attributes = Window::default_attributes()
                    .with_title(title)
                    .with_inner_size(LogicalSize::new(f64::from(width), f64::from(height)))
                    .with_min_inner_size(LogicalSize::new(320.0, 180.0))
                    .with_resizable(true);

                let window = match event_loop.create_window(attributes) {
                    Ok(window) => Arc::new(window),
                    Err(error) => {
                        let _ = reply.send(Err(error.to_string()));

                        return;
                    }
                };
                let window_id = window.id();
                self.windows.insert(window_id, WindowContext { commands });
                self.tokens.insert(token, window_id);
                window.request_redraw();
                window.focus_window();
                let _ = reply.send(Ok(window));
            }
            UserEvent::CloseWindow { token } => {
                if let Some(window_id) = self.tokens.remove(&token) {
                    self.windows.remove(&window_id);
                }
            }
            UserEvent::Exit => event_loop.exit(),
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(context) = self.windows.get(&window_id) else {
            return;
        };

        let _ = context.commands.send(SessionCommand::WindowEvent(event));
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        for context in self.windows.values() {
            let _ = context
                .commands
                .send(SessionCommand::DeviceEvent(event.clone()));
        }
    }
}
