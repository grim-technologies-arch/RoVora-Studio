#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod blender;
mod cli;
mod flow;
mod handoff;
mod ui;

fn main() {
    #[cfg(windows)]
    attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    flow::use_fonts();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    ui::open(cli::option(&args, "--project").map(Into::into));
}

/// A windowed program has no console of its own, so command-line use borrows the caller's.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetStdHandle(which: u32) -> isize;
    }
    // Redirected output, as used by the agent tool server, must be left alone.
    unsafe {
        if GetStdHandle(-11i32 as u32) == 0 {
            AttachConsole(u32::MAX);
        }
    }
}
