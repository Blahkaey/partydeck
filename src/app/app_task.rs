use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use eframe::egui;

#[derive(Debug)]
pub enum AppTaskEvent {
    Message(String),
    Error(String),
    /// The nested compositor windows are mapped and rendering; the GUI reacts by minimizing the
    /// launcher so the host re-evaluates pointer focus over the nested surface.
    CompositorReady,
}

#[derive(Default)]
pub struct AppTaskState {
    active: Option<AppTask>,
    message: Option<String>,
    error: Option<String>,
    compositor_ready: bool,
    stop_requested: Arc<AtomicBool>,
}

struct AppTask {
    handle: JoinHandle<()>,
    receiver: Receiver<AppTaskEvent>,
}

impl AppTaskState {
    pub fn is_running(&self) -> bool {
        self.active.is_some()
    }

    pub fn compositor_ready(&self) -> bool {
        self.compositor_ready
    }

    pub fn spawn<F>(&mut self, message: &str, f: F)
    where
        F: FnOnce(Sender<AppTaskEvent>, Arc<AtomicBool>) + Send + 'static,
    {
        if self.active.is_some() {
            return;
        }

        let (sender, receiver) = mpsc::channel();
        let stop_requested = Arc::clone(&self.stop_requested);
        self.message = Some(message.to_string());
        self.error = None;
        self.compositor_ready = false;
        self.stop_requested.store(false, Ordering::Relaxed);
        self.active = Some(AppTask {
            handle: std::thread::spawn(move || f(sender, stop_requested)),
            receiver,
        });
    }

    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let Some(active) = self.active.take() else {
            return None;
        };

        while let Ok(event) = active.receiver.try_recv() {
            self.apply_event(event);
        }

        if active.handle.is_finished() {
            let AppTask { handle, receiver } = active;
            let _ = handle.join();

            while let Ok(event) = receiver.try_recv() {
                self.apply_event(event);
            }

            self.message = None;

            let result = match self.error.take() {
                Some(err) => Err(err),
                None => Ok(()),
            };

            return Some(result);
        }

        self.active = Some(active);
        None
    }

    pub fn display_overlay(&self, ctx: &egui::Context) {
        let Some(message) = &self.message else {
            return;
        };

        egui::Area::new("loading".into())
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgba_premultiplied(0, 0, 0, 192))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add(egui::widgets::Spinner::new().size(40.0));
                            ui.add_space(8.0);
                            ui.label(message);

                            if self.compositor_ready {
                                ui.add_space(8.0);

                                if ui.add(egui::Button::new("Stop").min_size(egui::vec2(120.0, 0.0))).clicked()
                                {
                                    self.stop_requested.store(true, Ordering::Relaxed);
                                }
                            }
                        });
                    });
            });
    }

    fn apply_event(&mut self, event: AppTaskEvent) {
        match event {
            AppTaskEvent::Message(message) => self.message = Some(message),
            AppTaskEvent::Error(message) => self.error = Some(message),
            AppTaskEvent::CompositorReady => self.compositor_ready = true,
        }
    }
}
