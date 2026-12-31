// Mencegah konsol tambahan terbuka di Windows pada build release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ravaa_drive_desktop_tauri_lib::run()
}
