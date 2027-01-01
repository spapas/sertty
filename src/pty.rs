use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use winit::event_loop::EventLoopProxy;

use crate::config::Config;
use crate::layout::PaneId;

/// Events delivered to the UI thread from PTY threads and the terminal core.
pub enum UserEvent {
    PtyOutput(PaneId, Vec<u8>),
    PtyClosed(PaneId),
    Term(PaneId, alacritty_terminal::event::Event),
}

pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Pty {
    pub fn spawn(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        pixel_width: u16,
        pixel_height: u16,
        config: &Config,
        shell_override: Option<&[String]>,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self> {
        let pty_system = native_pty_system();
        let size = PtySize {
            rows,
            cols,
            pixel_width,
            pixel_height,
        };
        let pair = pty_system.openpty(size).context("open ConPTY")?;

        let (program, args) = shell_command(config, shell_override);
        let mut cmd = CommandBuilder::new(&program);
        for arg in args {
            cmd.arg(arg);
        }
        // Make child tools emit 24-bit color escape sequences.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.cwd(working_dir(config));

        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawn {program}"))?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().context("clone pty reader")?;
        let writer = pair.master.take_writer().context("take pty writer")?;

        // Blocking reader thread; forwards raw output chunks to the UI thread.
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if proxy
                            .send_event(UserEvent::PtyOutput(pane_id, buf[..n].to_vec()))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            let _ = proxy.send_event(UserEvent::PtyClosed(pane_id));
        });

        Ok(Self {
            master: pair.master,
            writer,
            child,
        })
    }

    pub fn resize(&self, rows: usize, cols: usize, pixel_width: u16, pixel_height: u16) {
        let size = PtySize {
            rows: rows.min(u16::MAX as usize) as u16,
            cols: cols.min(u16::MAX as usize) as u16,
            pixel_width,
            pixel_height,
        };
        let _ = self.master.resize(size);
    }

    pub fn write(&mut self, bytes: &[u8]) {
        // A dead shell makes writes fail; that is fine, the window closes on PTY EOF.
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn working_dir(config: &Config) -> PathBuf {
    if let Some(dir) = &config.working_dir {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return path;
        }
    }
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    home.map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Pick the CLI override, else the configured shell, else the platform default.
fn shell_command(config: &Config, shell_override: Option<&[String]>) -> (String, Vec<String>) {
    if let Some((program, rest)) = shell_override.and_then(|parts| parts.split_first()) {
        return (normalize_shell(program), rest.to_vec());
    }

    if let Some(shell) = &config.shell {
        if !shell.trim().is_empty() {
            let program = normalize_shell(shell);
            let args = if config.shell_args.is_empty() {
                default_args(&program)
            } else {
                config.shell_args.clone()
            };
            return (program, args);
        }
    }

    default_shell()
}

#[cfg(windows)]
fn default_shell() -> (String, Vec<String>) {
    ("cmd.exe".to_string(), Vec::new())
}

#[cfg(not(windows))]
fn default_shell() -> (String, Vec<String>) {
    if let Some(shell) = std::env::var_os("SHELL") {
        let shell = shell.to_string_lossy().to_string();
        if !shell.trim().is_empty() {
            return (shell, Vec::new());
        }
    }
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["/bin/zsh", "/bin/bash", "/bin/sh"]
    } else {
        &["/bin/bash", "/bin/sh"]
    };
    for candidate in candidates {
        if PathBuf::from(candidate).is_file() {
            return ((*candidate).to_string(), Vec::new());
        }
    }
    ("sh".to_string(), Vec::new())
}

#[cfg(windows)]
fn normalize_shell(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "cmd" => "cmd.exe".to_string(),
        "pwsh" => "pwsh.exe".to_string(),
        "powershell" => "powershell.exe".to_string(),
        _ => name.to_string(),
    }
}

#[cfg(not(windows))]
fn normalize_shell(name: &str) -> String {
    name.to_string()
}

fn default_args(program: &str) -> Vec<String> {
    let lower = program.to_ascii_lowercase();
    if lower.ends_with("pwsh")
        || lower.ends_with("powershell")
        || lower.ends_with("pwsh.exe")
        || lower.ends_with("powershell.exe")
    {
        vec!["-NoLogo".to_string()]
    } else {
        Vec::new()
    }
}
