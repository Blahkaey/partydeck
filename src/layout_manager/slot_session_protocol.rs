mod generated {
    use wayland_client;

    pub mod __interfaces {
        wayland_scanner::generate_interfaces!(
            "./deps/cosmic-comp/resources/protocols/slot_session.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!(
        "./deps/cosmic-comp/resources/protocols/slot_session.xml"
    );
}

pub use generated::slot_session::{self, SlotSession as ProtocolSession};
