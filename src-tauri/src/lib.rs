//! Shell Tauri 2 (Milestone 2): jendela status + tray di atas
//! `SyncService` library engine.
//!
//! File ini hanya merakit aplikasi (service, perintah, tray, menu) —
//! semua pekerjaan sync ada di library `ravaa-drive-desktop` yang sama
//! dengan CLI-nya. Perintah UI hanya meneruskan panggilan (lihat
//! `commands.rs`).
//!
//! Tray: menu *Sync now*, *Jeda/Lanjutkan*, *Keluar*. Tooltip tray
//! menunjukkan keadaan dasar: idle / menyinkronkan / sesi berakhir /
//! jumlah konflik — cukup untuk sekilas tanpa membuka jendela.

mod commands;

use commands::{
    download_file_version, download_shared_file, download_shared_folder, get_autostart,
    get_file_versions, get_me, get_public_config, get_selective_roots, get_shared_with_me,
    get_status, get_storage_stats, login, open_sync_root, pin_to_sidebar, resolve_conflict,
    restore_file_version, save_settings, set_autostart, set_paused, set_selective_roots, sync_now,
};
use ravaa_drive_desktop::config::{default_state_db_path, expand_home, DevConfig, TokenSource};
use ravaa_drive_desktop::engine::service::SyncService;
use std::path::Path;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::Manager;

/// Config dari pengaturan tersimpan sesi sebelumnya: URL server +
/// folder dari meta state DB, token dari keyring untuk URL itu.
/// Inilah yang membuat login cukup dilakukan sekali per mesin.
fn saved_settings_config() -> Option<DevConfig> {
    let state_db_path = env_nonempty("RAVA_STATE_DB")
        .map(|s| expand_home(Path::new(&s)))
        .unwrap_or_else(default_state_db_path);
    let db = ravaa_drive_desktop::state::StateDb::open(&state_db_path).ok()?;
    let server_url = db
        .get_meta("ui_server_url")
        .ok()?
        .filter(|u| !u.trim().is_empty())?;
    let token = match ravaa_drive_desktop::token_store::get_token(&server_url) {
        Ok(Some(token)) if !token.trim().is_empty() => token,
        _ => return None,
    };
    let sync_root = db
        .get_meta("ui_sync_root")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| expand_home(Path::new("~/Ravaa Drive")));
    Some(DevConfig {
        server_url: ravaa_drive_desktop::config::trim_trailing_slash(&server_url),
        sync_root,
        token,
        token_source: TokenSource::Keyring,
        state_db_path,
    })
}

/// Muat config reguler; bila token belum ada sama sekali, bangun config
/// "belum diatur" agar UI tetap bisa dibuka untuk mengisi Pengaturan
/// (SyncService menahan client kosong sampai token pertama disimpan).
/// URL server awal sengaja **kosong** (bukan localhost dev) supaya
/// pengguna baru tidak menabrak pesan transport ke 127.0.0.1 — field
/// Pengaturan menunjukkan contoh URL yang harus diisi.
fn load_config() -> DevConfig {
    match DevConfig::from_env() {
        Ok(config) => config,
        Err(_) => {
            if let Some(saved) = saved_settings_config() {
                return saved;
            }
            let server_url = env_nonempty("RAVA_SERVER_URL").unwrap_or_default();
            let sync_root = env_nonempty("RAVA_SYNC_DIR")
                .map(|s| expand_home(Path::new(&s)))
                .unwrap_or_else(|| expand_home(Path::new("~/Ravaa Drive")));
            let state_db_path = env_nonempty("RAVA_STATE_DB")
                .map(|s| expand_home(Path::new(&s)))
                .unwrap_or_else(default_state_db_path);
            DevConfig {
                server_url: ravaa_drive_desktop::config::trim_trailing_slash(&server_url),
                sync_root,
                token: String::new(),
                token_source: TokenSource::None,
                state_db_path,
            }
        }
    }
}

/// Diluncurkan lewat entry autostart? Entry autostart selalu membawa
/// `--hidden` agar aplikasi langsung bersembunyi di tray tanpa
/// memunculkan jendela saat komputer baru menyala/login.
/// Peluncuran manual (ikon aplikasi) tidak membawa flag ini.
fn launched_hidden() -> bool {
    std::env::args().any(|arg| arg == "--hidden" || arg == "--tray")
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn set_tray_tooltip(handle: &tauri::AppHandle, text: &str) {
    if let Some(tray) = handle.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(text));
    }
}

pub fn run() {
    let service = Arc::new(SyncService::new(load_config()).expect("service engine gagal dibuat"));

    tauri::Builder::default()
        // Plugin single-instance harus terdaftar pertama (syarat plugin ini).
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(service)
        // Tutup jendela hanya menyembunyikannya ke tray — aplikasi tetap
        // hidup di latar (sync dari menu tray tetap bisa). Keluar
        // sungguhan lewat menu tray "Keluar" (app.exit melewati handler ini).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_selective_roots,
            set_selective_roots,
            login,
            pin_to_sidebar,
            get_file_versions,
            get_shared_with_me,
            download_shared_file,
            download_shared_folder,
            get_storage_stats,
            restore_file_version,
            download_file_version,
            get_me,
            sync_now,
            resolve_conflict,
            set_paused,
            get_public_config,
            save_settings,
            get_autostart,
            set_autostart,
            open_sync_root,
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            let show_item = MenuItem::with_id(
                app,
                "show_window",
                "Tampilkan Ravaa Drive",
                true,
                None::<&str>,
            )?;
            let sync_item = MenuItem::with_id(app, "sync_now", "Sync now", true, None::<&str>)?;
            let pause_item =
                MenuItem::with_id(app, "toggle_pause", "Jeda sinkronisasi", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Keluar", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &sync_item, &pause_item, &quit_item])?;

            let pause_for_event = pause_item.clone();
            let handle_for_tray = handle.clone();
            let mut tray_builder = TrayIconBuilder::with_id("main")
                .menu(&menu)
                .tooltip("Ravaa Drive Desktop")
                // Klik kiri ikon tray: toggle tampil/sembunyi jendela utama.
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let handle = tray.app_handle();
                        if let Some(window) = handle.get_webview_window("main") {
                            if window.is_visible().unwrap_or(false) {
                                let _ = window.hide();
                            } else {
                                let _ = window.show();
                                let _ = window.set_focus();
                            }
                        }
                    }
                })
                .on_menu_event(move |_app, event| match event.id().as_ref() {
                    "show_window" => {
                        if let Some(window) = handle_for_tray.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                    "sync_now" => {
                        let service = handle_for_tray.state::<Arc<SyncService>>().inner().clone();
                        set_tray_tooltip(&handle_for_tray, "Ravaa Drive Desktop — menyinkronkan…");
                        let handle_after = handle_for_tray.clone();
                        tauri::async_runtime::spawn(async move {
                            let text = match service.sync_now().await {
                                Ok(report) => {
                                    if report.conflicts.is_empty() {
                                        "Ravaa Drive Desktop — idle".to_string()
                                    } else {
                                        format!(
                                            "Ravaa Drive Desktop — {} konflik menunggu pemeriksaan",
                                            report.conflicts.len()
                                        )
                                    }
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    if msg.contains("401") || msg.contains("belum diatur") {
                                        "Ravaa Drive Desktop — sesi berakhir, sambungkan ulang"
                                            .to_string()
                                    } else {
                                        "Ravaa Drive Desktop — offline / gagal (lihat jendela)"
                                            .to_string()
                                    }
                                }
                            };
                            set_tray_tooltip(&handle_after, &text);
                        });
                    }
                    "toggle_pause" => {
                        let service = handle_for_tray.state::<Arc<SyncService>>().inner().clone();
                        let now_paused = !service.is_paused();
                        service.set_paused(now_paused);
                        let _ = pause_for_event.set_text(if now_paused {
                            "Lanjutkan sinkronisasi"
                        } else {
                            "Jeda sinkronisasi"
                        });
                    }
                    "quit" => {
                        handle_for_tray.exit(0);
                    }
                    _ => {}
                });
            // Ikon tray & window: ikon resmi Ravaa Drive yang sama
            // dengan ikon installer (src-tauri/icons/icon.png, turunan
            // frontend/public/icon-512x512.png server) — eksplisit,
            // tidak bergantung tebakan default_window_icon.
            let official_icon =
                tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
                    .expect("ikon resmi Ravaa Drive");
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_icon(official_icon.clone());
            }
            tray_builder = tray_builder.icon(official_icon);
            tray_builder.build(app)?;

            // Daemon watcher di latar belakang: perubahan file
            // tersinkron otomatis dalam hitungan detik (debounce),
            // plus scan berkala 60 dtk. Siklus pertama langsung jalan
            // sehingga perubahan saat aplikasi tertutup ikut tertangkap
            // sesudah aplikasi dibuka lagi. Tombol Sync now tetap jalan
            // sebagai jalan pintas manual di atasnya.
            let watch_service = app.state::<Arc<SyncService>>().inner().clone();
            let watch_shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            // Tooltip tray mengikuti status backend sesudah tiap siklus
            // watcher (idle / antrean tertunda / konflik / dijeda).
            let tooltip_service = watch_service.clone();
            let tooltip_handle = handle.clone();
            let on_cycle: ravaa_drive_desktop::engine::watch::CycleCallback = Arc::new(move || {
                let svc = tooltip_service.clone();
                let h = tooltip_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let text = match svc.status().await {
                        Ok(st) => {
                            if !st.conflicts.is_empty() {
                                format!(
                                    "Ravaa Drive Desktop — {} konflik menunggu",
                                    st.conflicts.len()
                                )
                            } else if st.paused {
                                "Ravaa Drive Desktop — dijeda".to_string()
                            } else if st.queue.is_empty() {
                                "Ravaa Drive Desktop — idle".to_string()
                            } else {
                                format!("Ravaa Drive Desktop — {} antrean tertunda", st.queue.len())
                            }
                        }
                        Err(_) => "Ravaa Drive Desktop".to_string(),
                    };
                    set_tray_tooltip(&h, &text);
                });
            });
            tauri::async_runtime::spawn(async move {
                let _ = ravaa_drive_desktop::engine::watch::run_watch_loop(
                    watch_service,
                    ravaa_drive_desktop::engine::watch::WatchConfig::default(),
                    watch_shutdown,
                    Some(on_cycle),
                )
                .await;
            });

            // Jendela dibuat tidak terlihat (visible:false di conf):
            // hanya tampilkan pada peluncuran manual. Autostart
            // (--hidden) tetap di tray; klik kedua pada ikon aplikasi
            // menampilkannya lewat callback single-instance.
            if !launched_hidden() {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error saat menjalankan Ravaa Drive Desktop");
}
