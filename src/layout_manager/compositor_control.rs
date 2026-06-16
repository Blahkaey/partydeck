use std::error::Error;
use std::os::fd::BorrowedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, EventQueue, delegate_noop};
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_v1::WpSecurityContextV1;

use crate::layout_manager::slot_session_protocol::ProtocolSession;

struct ControlState;

impl Dispatch<WlRegistry, GlobalListContents> for ControlState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &wayland_client::QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(ControlState: ignore WpSecurityContextManagerV1);
delegate_noop!(ControlState: ignore WpSecurityContextV1);
delegate_noop!(ControlState: ignore ProtocolSession);

pub(super) struct Control {
    connection: Connection,
    queue: EventQueue<ControlState>,
    state: ControlState,
}

impl Control {
    pub(super) fn connect(
        control_socket: &Path,
        process: &mut Child,
    ) -> Result<(Self, ProtocolSession, WpSecurityContextManagerV1), Box<dyn Error>> {
        let connect_start = Instant::now();

        let stream = loop {
            match UnixStream::connect(control_socket) {
                Ok(stream) => break stream,
                Err(err) => {
                    if let Some(status) = process.try_wait()? {
                        return Err(format!(
                            "cosmic-comp exited before accepting connection: {status}"
                        )
                        .into());
                    }
                    if connect_start.elapsed() > Duration::from_secs(5) {
                        return Err(format!(
                            "cosmic-comp did not accept connection: {err}"
                        )
                        .into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };

        let connection = Connection::from_socket(stream)?;
        let (globals, queue) = registry_queue_init::<ControlState>(&connection)?;
        let qh = queue.handle();
        let protocol_session: ProtocolSession = globals.bind(&qh, 1..=1, ())?;
        let security_context_manager: WpSecurityContextManagerV1 = globals.bind(&qh, 1..=1, ())?;

        let control = Self {
            connection,
            queue,
            state: ControlState,
        };
        Ok((control, protocol_session, security_context_manager))
    }

    pub(super) fn commit(&mut self, session: &ProtocolSession) -> Result<(), Box<dyn Error>> {
        session.commit();
        self.queue.roundtrip(&mut self.state)?;
        Ok(())
    }

    pub(super) fn create_security_listener(
        &self,
        manager: &WpSecurityContextManagerV1,
        listener_fd: BorrowedFd,
        close_fd: BorrowedFd,
    ) -> WpSecurityContextV1 {
        manager.create_listener(listener_fd, close_fd, &self.queue.handle(), ())
    }

    pub(super) fn flush(&self) -> Result<(), Box<dyn Error>> {
        self.connection.flush()?;
        Ok(())
    }
}
