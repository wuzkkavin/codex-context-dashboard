#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Codex Context Dashboard currently supports Windows only.");

mod analytics;
mod codex;
mod dashboard;
mod hover_card;
mod locale;
mod model;
mod native;
mod settings;

use anyhow::Result;

fn main() -> Result<()> {
    native::run()
}
