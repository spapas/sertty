#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config;
mod input;
mod keybindings;
mod layout;
mod pty;
mod renderer;
mod search;
mod terminal;

use winit::event_loop::{ControlFlow, EventLoop};

fn main() -> anyhow::Result<()> {
    let config = config::Config::load();
    // `sertty cmd` or `sertty cmd.exe /K ...` overrides the configured shell.
    let shell: Vec<String> = std::env::args().skip(1).collect();
    let event_loop = EventLoop::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = app::App::new(config, proxy, shell);
    event_loop.run_app(&mut app)?;
    Ok(())
}
