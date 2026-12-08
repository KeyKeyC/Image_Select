#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|arg| arg == "--mcp") {
        image_select_lib::run_mcp_stdio();
    } else {
        image_select_lib::run();
    }
}
