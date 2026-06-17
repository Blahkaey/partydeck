use std::env;
use std::error::Error;
use std::fs;
use std::io::ErrorKind;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use nix::unistd::pipe;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1;

use super::compositor_control::Control;
use crate::layout_manager::WindowPosition;
use crate::logging::spawn_logged;
use crate::layout_manager::slot_session_protocol::{ProtocolSession, slot_session};
use crate::monitor::Monitor;
use crate::paths::BIN_COSMIC_COMP;
use crate::util::command_to_bash_script;

pub struct CompositorSession {
    control_display: String,
    width: u32,
    height: u32,
    resize_support: bool,
    process: Child,
    control: Control,
    security_context_manager: WpSecurityContextManagerV1,
    protocol_session: ProtocolSession,
    slot_sockets: Vec<SlotWaylandSocket>,
}

impl CompositorSession {
    pub fn start(
        monitor: &Monitor,
        refresh_rate: u32,
        control_display: String,
        rects: &[WindowPosition],
        interactive_pointer: bool,
        resize_support: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let control_socket = display_socket_path(&control_display)?;
        let _ = fs::remove_file(&control_socket);
        let mut process = spawn_cosmic_comp(monitor, refresh_rate, &control_display)?;
        let (control, protocol_session, security_context_manager) =
            match Control::connect(&control_socket, &mut process) {
                Ok(parts) => parts,
                Err(err) => {
                    let _ = process.kill();
                    let _ = process.wait();
                    return Err(err);
                }
            };

        let mut session = Self {
            control_display,
            width: monitor.width(),
            height: monitor.height(),
            resize_support,
            process,
            control,
            security_context_manager,
            protocol_session,
            slot_sockets: Vec::new(),
        };
        session.protocol_session.set_option(
            slot_session::SessionOption::PointerMode,
            interactive_pointer as u32,
        );
        let layout: Vec<(u32, WindowPosition)> = rects
            .iter()
            .copied()
            .enumerate()
            .map(|(slot, rect)| (slot as u32, rect))
            .collect();
        session.apply_layout(&layout)?;
        session.create_slot_sockets(rects.len())?;

        Ok(session)
    }

    pub fn output_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn resize_support(&self) -> bool {
        self.resize_support
    }

    pub fn slot_display_name(&self, slot: usize) -> String {
        format!("{}-{slot}", self.control_display)
    }

    pub fn apply_layout(&mut self, layout: &[(u32, WindowPosition)]) -> Result<(), Box<dyn Error>> {
        for (slot, rect) in layout {
            self.protocol_session
                .set_slot(*slot, rect.x as i32, rect.y as i32, rect.w, rect.h);
        }
        self.commit_layout()
    }

    pub fn close_slot_socket(&mut self, slot: usize) {
        self.slot_sockets[slot].close();
    }

    pub fn is_running(&mut self) -> Result<bool, Box<dyn Error>> {
        Ok(self.process.try_wait()?.is_none())
    }

    fn commit_layout(&mut self) -> Result<(), Box<dyn Error>> {
        self.control.commit(&self.protocol_session)
    }

    fn create_slot_sockets(&mut self, slot_count: usize) -> Result<(), Box<dyn Error>> {
        for slot in 0..slot_count {
            let socket = self.create_slot_socket(slot)?;
            self.slot_sockets.push(socket);
        }

        Ok(())
    }

    fn create_slot_socket(&mut self, slot: usize) -> Result<SlotWaylandSocket, Box<dyn Error>> {
        let display_name = self.slot_display_name(slot);
        let socket_path = display_socket_path(&display_name)?;
        let _ = fs::remove_file(&socket_path);

        let listener = UnixListener::bind(&socket_path).map_err(|err| {
            format!(
                "Failed to create slot wayland listener {}: {}",
                socket_path.display(),
                err
            )
        })?;
        let (close_read_fd, close_write_fd) = pipe()?;
        let instance_id = slot.to_string();
        let context = self.control.create_security_listener(
            &self.security_context_manager,
            listener.as_fd(),
            close_read_fd.as_fd(),
        );
        context.set_sandbox_engine("dev.partydeck".to_string());
        context.set_app_id("partydeck.gamescope".to_string());
        context.set_instance_id(instance_id.clone());
        context.commit();
        context.destroy();
        self.control.flush()?;

        Ok(SlotWaylandSocket {
            socket_path,
            close_write_fd: Some(close_write_fd),
        })
    }
}

impl Drop for CompositorSession {
    fn drop(&mut self) {
        for socket in &mut self.slot_sockets {
            socket.close();
        }

        self.protocol_session.end();
        let _ = self.control.flush();

        let shutdown_start = Instant::now();
        while shutdown_start.elapsed() < Duration::from_millis(250) {
            match self.process.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }

        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct SlotWaylandSocket {
    socket_path: PathBuf,
    close_write_fd: Option<OwnedFd>,
}

impl SlotWaylandSocket {
    fn close(&mut self) {
        self.close_write_fd.take();
        if let Err(err) = fs::remove_file(&self.socket_path)
            && err.kind() != ErrorKind::NotFound
        {
            err!("Failed to remove slot wayland socket {}: {}",
                self.socket_path.display(),
                err
            );
        }
    }
}

impl Drop for SlotWaylandSocket {
    fn drop(&mut self) {
        self.close();
    }
}
fn spawn_cosmic_comp(monitor: &Monitor, refresh_rate: u32, control_display: &str) -> Result<Child, Box<dyn Error>> {
    let mut cmd = Command::new(BIN_COSMIC_COMP.as_path());
    cmd.arg("--wayland-display").arg(control_display);
    cmd.arg("--output-mode").arg(format!(
        "{}x{}@{}",
        monitor.width(),
        monitor.height(),
        refresh_rate
    ));
    cmd.arg("--output-position")
        .arg(format!("{},{}", monitor.x(), monitor.y()));
    cmd.env("COSMIC_BACKEND", "x11");

    log!("Starting compositor: {}",
        command_to_bash_script(&cmd)
    );

    let child = spawn_logged(&mut cmd, "[cosmic-comp]".to_string()).map_err(|err| {
        format!(
            "Failed to start cosmic-comp ({}): {}",
            BIN_COSMIC_COMP.display(),
            err
        )
    })?;

    Ok(child)
}

fn display_socket_path(display_name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(runtime_dir).join(display_name))
}
