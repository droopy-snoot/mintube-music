#![cfg_attr(windows, windows_subsystem = "windows")]

mod auth;
mod browser_login;

#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(windows)]
fn main() {
    windows::run();
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::run()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> std::process::ExitCode {
    eprintln!("mintube-music currently supports Windows and Linux.");
    std::process::ExitCode::from(1)
}
