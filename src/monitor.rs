use std::collections::HashMap;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection as WaylandConnection, Dispatch, Proxy, QueueHandle, WEnum};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::randr::ModeFlag;

#[derive(Clone)]
pub struct Monitor {
    name: String,
    width: u32,
    height: u32,
    native_width: u32,
    native_height: u32,
    refresh_rate: u32,
    x: i32,
    y: i32,
}

impl Monitor {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn native_width(&self) -> u32 {
        self.native_width
    }

    pub fn native_height(&self) -> u32 {
        self.native_height
    }

    pub fn refresh_rate(&self) -> u32 {
        self.refresh_rate
    }

    pub fn x(&self) -> i32 {
        self.x
    }

    pub fn y(&self) -> i32 {
        self.y
    }
}

#[derive(Default)]
struct HostOutputs {
    by_id: HashMap<u32, (Option<String>, u32, u32)>,
}

impl Dispatch<WlRegistry, GlobalListContents> for HostOutputs {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, ()> for HostOutputs {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        let entry = state
            .by_id
            .entry(output.id().protocol_id())
            .or_insert((None, 0, 0));
        match event {
            wl_output::Event::Name { name } => entry.0 = Some(name),
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(flags) = flags
                    && flags.contains(wl_output::Mode::Current)
                {
                    entry.1 = width as u32;
                    entry.2 = height as u32;
                }
            }
            _ => {}
        }
    }
}

fn native_output_modes() -> HashMap<String, (u32, u32)> {
    let mut modes = HashMap::new();

    let Ok(conn) = WaylandConnection::connect_to_env() else {
        return modes;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<HostOutputs>(&conn) else {
        return modes;
    };
    let qh = queue.handle();
    let registry = globals.registry();
    globals.contents().with_list(|list| {
        for global in list {
            if global.interface == "wl_output" {
                let version = global.version.min(4);
                let _ = registry.bind::<WlOutput, (), HostOutputs>(global.name, version, &qh, ());
            }
        }
    });

    let mut state = HostOutputs::default();
    let _ = queue.roundtrip(&mut state);

    for (name, width, height) in state.by_id.into_values() {
        if let Some(name) = name {
            modes.insert(name, (width, height));
        }
    }

    modes
}

// This should mimic the SDL monitor retrival used by gamescope, while avoiding all of SDL. (IGNORES SDL_HINT_VIDEO_DISPLAY_PRIORITY, and if display dosnt have "visual info" because all modern one will)
// https://github.com/libsdl-org/SDL/blob/225fb12ae13b70689bcb8c0b42bf061120fefcc4/src/video/x11/SDL_x11modes.c#L868
fn get_monitors_x11() -> Result<Vec<Monitor>, Box<dyn std::error::Error>> {
    let (con, screen_num) = x11rb::connect(None)?;
    let screen = &con.setup().roots[screen_num];

    // Get primary output (sorted first in sdl, but as sdl comments say, this should be done already.)
    let primary = con.randr_get_output_primary(screen.root)?.reply()?.output;

    let res = con.randr_get_screen_resources(screen.root)?.reply()?;

    let mut monitors = Vec::new();

    for output in &res.outputs {
        let info = con
            .randr_get_output_info(*output, res.config_timestamp)?
            .reply()?;

        if info.connection != x11rb::protocol::randr::Connection::CONNECTED || info.crtc == 0 {
            continue;
        }

        let crtc = con
            .randr_get_crtc_info(info.crtc, res.config_timestamp)?
            .reply()?;

        let name = String::from_utf8_lossy(&info.name).to_string();
        let mode_info = res.modes.iter().find(|mode| mode.id == crtc.mode);
        let refresh_rate = match mode_info {
            Some(mode) if mode.dot_clock > 0 && mode.htotal > 0 && mode.vtotal > 0 => {
                let mut numerator = u64::from(mode.dot_clock);
                let mut denominator = u64::from(mode.htotal) * u64::from(mode.vtotal);

                if mode.mode_flags.contains(ModeFlag::INTERLACE) {
                    numerator *= 2;
                }
                if mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
                    denominator *= 2;
                }

                ((numerator + denominator / 2) / denominator) as u32
            }
            _ => 60,
        };

        let monitor = Monitor {
            name: name.clone(),
            width: crtc.width.into(),
            height: crtc.height.into(),
            native_width: crtc.width.into(),
            native_height: crtc.height.into(),
            refresh_rate,
            x: crtc.x.into(),
            y: crtc.y.into(),
        };

        if *output == primary {
            // Insert primary at the front (SDL requirement for some reason)
            monitors.insert(0, monitor);
        } else {
            monitors.push(monitor);
        }
    }

    Ok(monitors)
}

pub fn get_x11_dpi_scale() -> f32 {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        return 1.0;
    };
    let root = conn.setup().roots[screen_num].root;

    let Ok(cookie) = conn.get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 65536) else {
        return 1.0;
    };
    let Ok(reply) = cookie.reply() else {
        return 1.0;
    };

    let rm_string = String::from_utf8_lossy(&reply.value);
    for line in rm_string.lines() {
        if let Some(rest) = line.strip_prefix("Xft.dpi:") {
            if let Ok(dpi) = rest.trim().parse::<f32>() {
                if dpi > 0.0 { return dpi / 96.0; }
            }
        }
    }

    1.0
}

pub fn get_monitors_errorless() -> Vec<Monitor> {
    let mut monitors = Vec::new();

    if let Ok(ret_monitors) = get_monitors_x11() {
        monitors = ret_monitors;
    }

    let native_modes = native_output_modes();
    for monitor in &mut monitors {
        if let Some(&(width, height)) = native_modes.get(&monitor.name) {
            monitor.native_width = width;
            monitor.native_height = height;
        }
    }

    if monitors.len() == 0 {
        // Quick patch for those who have no x11 visable monitors, so we dont just panic.
        log!("Failed to get monitors; using assumed 1920x1080");
        monitors.push(Monitor {
            name: "Partydeck Virtual Monitor".to_string(),
            width: 1920,
            height: 1080,
            native_width: 1920,
            native_height: 1080,
            refresh_rate: 60,
            x: 0,
            y: 0,
        });
    }

    monitors
}