//! The monitor mode for the private X server, from the compositor's `wl_output`, so it
//! works on every Wayland desktop.

use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

#[derive(Default)]
struct Outputs {
    /// Current modes: (width, height, refresh in mHz).
    modes: Vec<(i32, i32, i32)>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(
        _: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "wl_output"
        {
            registry.bind::<wl_output::WlOutput, _, _>(name, version.min(2), qh, ());
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            width,
            height,
            refresh,
        } = event
            && flags.contains(wl_output::Mode::Current)
        {
            state.modes.push((width, height, refresh));
        }
    }
}

/// The highest-refresh current mode of any output. Falls back to 1920x1080 at 60 Hz.
pub fn mode() -> (u32, u32, u32) {
    let read = || -> Option<(u32, u32, u32)> {
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut outputs = Outputs::default();
        queue.roundtrip(&mut outputs).ok()?;
        queue.roundtrip(&mut outputs).ok()?;
        let (w, h, mhz) = outputs.modes.into_iter().max_by_key(|m| m.2)?;
        Some((w as u32, h as u32, ((mhz + 500) / 1000) as u32))
    };
    read().unwrap_or((1920, 1080, 60))
}
