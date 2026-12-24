//! A window with a text field like those of clipt9n: the same egui, driven
//! by winit and the X server. It only isn't painted, so no graphics driver
//! is needed.

use std::sync::{Arc, Mutex};

use egui_winit::winit;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

pub struct FieldWindow {
    /// As the X server knows it.
    pub id: u32,
    text: Arc<Mutex<String>>,
    stop: EventLoopProxy<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FieldWindow {
    /// A window on the screen. Its only field takes the keys as soon as the
    /// window has the focus. There can be one per process.
    pub fn start() -> Self {
        let text = Arc::<Mutex<String>>::default();
        let (started, has_started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn({
            let text = Arc::clone(&text);
            move || {
                let event_loop = EventLoop::builder()
                    .with_x11()
                    .with_any_thread(true)
                    .build()
                    .unwrap();
                let stop = event_loop.create_proxy();
                let mut field = Field {
                    context: egui::Context::default(),
                    text,
                    window: None,
                    started: Box::new(move |id| started.send((id, stop.clone())).unwrap()),
                };
                event_loop.run_app(&mut field).unwrap();
            }
        });
        let (id, stop) = has_started
            .recv_timeout(super::app::PATIENCE)
            .expect("the window opens");
        Self {
            id,
            text,
            stop,
            thread: Some(thread),
        }
    }

    pub fn text(&self) -> String {
        self.text.lock().unwrap().clone()
    }
}

impl Drop for FieldWindow {
    fn drop(&mut self) {
        let _ = self.stop.send_event(());
        let ended = self.thread.take().unwrap().join();
        if !std::thread::panicking() {
            ended.unwrap();
        }
    }
}

struct Field {
    context: egui::Context,
    text: Arc<Mutex<String>>,
    window: Option<(Window, egui_winit::State)>,
    started: Box<dyn Fn(u32)>,
}

impl ApplicationHandler<()> for Field {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // No window manager has to agree to anything.
        let attributes = Window::default_attributes().with_override_redirect(true);
        let window = event_loop.create_window(attributes).unwrap();
        let id = match window.window_handle().unwrap().as_raw() {
            RawWindowHandle::Xlib(handle) => handle.window.try_into().unwrap(),
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            other => panic!("not an X11 window: {other:?}"),
        };
        let viewport = egui::ViewportId::ROOT;
        let state =
            egui_winit::State::new(self.context.clone(), viewport, &window, None, None, None);
        self.window = Some((window, state));
        (self.started)(id);
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some((window, state)) = &mut self.window else {
            return;
        };
        let _ = state.on_window_event(window, &event);
        let input = state.take_egui_input(window);
        let mut shown = self.context.run_ui(input, |ui| {
            ui.text_edit_singleline(&mut *self.text.lock().unwrap())
                .request_focus();
        });
        // Nothing is painted.
        shown.textures_delta.clear();
        state.handle_platform_output(window, shown.platform_output);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, (): ()) {
        event_loop.exit();
    }
}
