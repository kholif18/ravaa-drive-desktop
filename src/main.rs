//! Binary CLI tipis di atas library engine (Milestone 0).
//!
//! Sengaja tipis: parsing argumen seperlunya, semua pekerjaan di
//! `ravaa_drive_desktop::…`. Perintah sync sesungguhnya (`sync`,
//! `status` antrean/konflik) datang di Milestone 1 bersama engine-nya;
//! M0 hanya membuktikan kontrak API: `whoami` dan `list`.
//!
//! Config dev dibaca dari env / `rt.txt` (lihat modul `config`).
//! Token tidak pernah dicetak dalam bentuk apa pun.

use ravaa_drive_desktop::autostart::{
    current_exe_path, set_enabled as autostart_set, AutostartError,
};
use ravaa_drive_desktop::client::{ClientError, ServerClient};
use ravaa_drive_desktop::config::{ConfigError, DevConfig, DEFAULT_SERVER_URL};
use ravaa_drive_desktop::engine::queue::Operation;
use ravaa_drive_desktop::engine::service::{ServiceError, SyncService};
use ravaa_drive_desktop::engine::sync::{collect_plan, run_sync, SyncError as EngineSyncError};
use ravaa_drive_desktop::engine::watch::{run_watch_loop, WatchConfig, WatchError};
use ravaa_drive_desktop::state::{EntryState, StateDb, StateError};
use ravaa_drive_desktop::token_store::{delete_token, get_token, set_token, TokenStoreError};
use std::io::Read as _;
use std::process::ExitCode;

/// Error CLI bertipe agar penanganan 401 di `main` bisa spesifik,
/// bukan menebak dari teks pesan.
#[derive(Debug, thiserror::Error)]
enum RunError {
    /// Konfigurasi dev tidak valid / token tidak ditemukan.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Panggilan API ke server gagal.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Siklus sync gagal (termasuk 401 dari dalam antrean).
    #[error(transparent)]
    Sync(#[from] EngineSyncError),
    /// State DB lokal gagal dibuka/dipakai.
    #[error(transparent)]
    State(#[from] StateError),
    /// Error IO lokal.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Error keyring OS.
    #[error(transparent)]
    TokenStore(#[from] TokenStoreError),
    /// Error autostart.
    #[error(transparent)]
    Autostart(#[from] AutostartError),
    /// Error service engine (SyncService).
    #[error(transparent)]
    Service(#[from] ServiceError),
    /// Error watcher daemon.
    #[error(transparent)]
    Watch(#[from] WatchError),
    /// Kesalahan pemakaian lain (argumen tidak dikenal, dsb.).
    #[error("{0}")]
    Message(String),
}

const USAGE: &str = "\
Penggunaan: ravaa-drive-desktop <perintah>

Perintah Milestone 0:
  whoami     uji login Bearer ke server (GET /api/auth/me)
  list       listing rekursif pohon remote (folder + file)

Perintah Milestone 1 (sync manual CLI):
  plan       tampilkan rencana sync (diff tiga arah) tanpa mengeksekusi
  sync       jalankan satu siklus sync penuh dua arah lewat antrean persisten
  status     isi antrean & konflik dari state DB lokal (tanpa jaringan)
  token set      simpan token dari stdin ke keyring OS (per server)
  token status   cek token di keyring (hanya prefiks yang ditampilkan)
  token delete   hapus token dari keyring OS
  autostart on|off|status  autostart saat login (on/off/status)
  watch        daemon watcher: sync otomatis saat file berubah + scan berkala 60 dtk (Ctrl-C berhenti)
  selective list|set <folder...> | clear   selective sync per folder (opt-in; default semua)

Konfigurasi dev (environment):
  RAVA_SERVER_URL   URL server (default http://127.0.0.1:2713)
  RAVA_TOKEN        token ravaa_... (didahulukan atas file)
  RAVA_TOKEN_FILE   path file token (default ./rt.txt, mode 600)
  RAVA_SYNC_DIR     folder lokal sinkron (default ~/Ravaa Drive)
  RAVA_STATE_DB     path state.db (default per-OS)
";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(RunError::Client(ClientError::Unauthorized(message)))
        | Err(RunError::Sync(EngineSyncError::Client(ClientError::Unauthorized(message)))) => {
            // 401 diterjemahkan ke bahasa pengguna, bukan retry buta:
            // token dicabut di server = sambungkan ulang dengan token baru.
            eprintln!(
                "error: sesi berakhir — sambungkan ulang (token ditolak server, 401): {message}"
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> Result<(), RunError> {
    let command = args.first().map(String::as_str);
    match command {
        None | Some("--help" | "-h" | "help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some("whoami") => {
            let (config, client) = client_from_config()?;
            let me = client.me().await?;
            println!("server    : {}", client.base_url());
            println!("user id   : {}", me.id);
            println!("email     : {}", me.email);
            if let Some(name) = &me.full_name {
                println!("nama      : {name}");
            }
            if let Some(role) = &me.role {
                println!("role      : {role}");
            }
            // Hanya paparan jalur config, tidak pernah isinya.
            println!("token      : {}", config.token_source.label());
            println!("folder    : {}", config.sync_root.display());
            println!("state db  : {}", config.state_db_path.display());
            Ok(())
        }
        Some("list") => {
            let (_config, client) = client_from_config()?;
            let tree = ravaa_drive_desktop::engine::scan::scan_remote(&client, None).await?;
            for folder in &tree.folders {
                let count = match (folder.cnt_files, folder.cnt_children) {
                    (Some(f), Some(c)) => format!(" ({f} file, {c} subfolder)"),
                    _ => String::new(),
                };
                println!("[folder] {} ({}){}", folder.name, folder.id, count);
            }
            for file in &tree.files {
                let hash = file
                    .content_hash
                    .as_ref()
                    .map(|h| format!(" sha256:{}", h.chars().take(12).collect::<String>()))
                    .unwrap_or_else(|| " sha256:-".to_string());
                println!(
                    "[file]   {} ({}) size={} updated={}{}",
                    file.name,
                    file.id,
                    file.file_size,
                    file.updated_at.as_deref().unwrap_or("-"),
                    hash
                );
            }
            println!(
                "total: {} folder, {} file",
                tree.folders.len(),
                tree.files.len()
            );
            Ok(())
        }
        Some("plan") => {
            let (config, client) = client_from_config()?;
            tokio::fs::create_dir_all(&config.sync_root).await?;
            let state = StateDb::open(&config.state_db_path)?;
            let plan = collect_plan(&client, &state, &config.sync_root).await?;
            if plan.is_empty() {
                println!("Tidak ada perubahan. Lokal dan server sudah sama.");
            } else {
                println!("Rencana sync (belum dieksekusi):");
                for op in &plan.ops {
                    println!("  {}", op.describe());
                }
            }
            for conflict in &plan.conflicts {
                println!("  {}", conflict.describe());
            }
            println!(
                "total: {} operasi ({} masuk antrean), {} konflik",
                plan.ops.len(),
                plan.queueable_count(),
                plan.conflicts.len()
            );
            Ok(())
        }
        Some("sync") => {
            let (config, client) = client_from_config()?;
            let state = StateDb::open(&config.state_db_path)?;
            let report = run_sync(&client, &state, &config.sync_root).await?;
            println!("sync selesai:");
            println!("  direncanakan   : {} operasi", report.planned_ops);
            println!("  masuk antrean  : {} operasi baru", report.enqueued);
            println!("  tuntas         : {} operasi", report.completed);
            println!("  state disegarkan: {} entri", report.refreshed);
            println!("  dibuang dari state: {} entri", report.dropped);
            for failure in &report.failures {
                println!(
                    "  gagal (tetap di antrean): #{} {} — {}",
                    failure.queue_id, failure.op, failure.error
                );
            }
            for conflict in &report.conflicts {
                println!("  {}", conflict.describe());
            }
            println!("  sisa antrean   : {} operasi", report.pending_queue);
            if report.failures.is_empty() {
                Ok(())
            } else {
                Err(RunError::Message(format!(
                    "sync belum tuntas: {} operasi gagal dan tetap di antrean untuk retry",
                    report.failures.len()
                )))
            }
        }
        Some("status") => {
            // Status bersifat lokal (state DB): tidak butuh jaringan,
            // sehingga tetap bisa dibaca saat offline — justru itu gunanya.
            let config = DevConfig::from_env()?;
            let state = StateDb::open(&config.state_db_path)?;
            let entries = state.list_entries()?;
            let conflicts: Vec<_> = entries
                .iter()
                .filter(|e| e.state == EntryState::Conflict && e.server_id.is_some())
                .collect();
            let conflict_copies: Vec<_> = entries
                .iter()
                .filter(|e| e.state == EntryState::Conflict && e.server_id.is_none())
                .collect();
            let queue = state.list_queue()?;
            println!("server         : {}", config.server_url);
            println!("folder lokal   : {}", config.sync_root.display());
            println!("state db       : {}", config.state_db_path.display());
            println!("entri tersinkron: {}", entries.len());
            println!("konflik tercatat: {}", conflicts.len());
            for entry in &conflicts {
                println!("  konflik: {} (selesaikan via UI)", entry.path);
            }
            for entry in &conflict_copies {
                println!("  salinan konflik: {}", entry.path);
            }
            println!("antrean tertunda: {} operasi", queue.len());
            for record in &queue {
                let label = serde_json::from_str::<Operation>(&record.payload_json)
                    .map(|op| op.describe())
                    .unwrap_or_else(|_| record.payload_json.clone());
                let retry = record
                    .next_retry_at
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "segera".to_string());
                println!(
                    "  #{} {} (attempts={}, retry berikutnya: {}){}",
                    record.id,
                    label,
                    record.attempts,
                    retry,
                    record
                        .last_error
                        .as_ref()
                        .map(|e| format!(" — terakhir gagal: {e}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        Some("watch") => {
            let config = DevConfig::from_env()?;
            let root_display = config.sync_root.display().to_string();
            let service = std::sync::Arc::new(SyncService::new(config)?);
            let shutdown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = shutdown.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            });
            println!("watcher aktif pada {root_display} — berhenti dengan Ctrl-C");
            let summary = run_watch_loop(service, WatchConfig::default(), shutdown, None).await?;
            println!(
                "watcher berhenti ({} siklus, {} sukses, {} gagal)",
                summary.cycles, summary.succeeded, summary.failed
            );
            Ok(())
        }
        Some("selective") => {
            let config = DevConfig::from_env()?;
            let state = StateDb::open(&config.state_db_path)?;
            match args.get(1).map(String::as_str) {
                Some("list") => {
                    match ravaa_drive_desktop::engine::sync::selective_roots(&state)? {
                        None => println!("Selective sync nonaktif: semua folder disinkronkan."),
                        Some(roots) => {
                            println!(
                                "Selective sync aktif — hanya folder berikut yang disinkronkan:"
                            );
                            for root in &roots {
                                println!("  {}", if root.is_empty() { "(root)" } else { root });
                            }
                        }
                    }
                    Ok(())
                }
                Some("set") => {
                    let paths: Vec<String> = args.iter().skip(2).cloned().collect();
                    if paths.is_empty() {
                        return Err(RunError::Message(
                            "pakai: selective set <folder...> (atau selective clear)".to_string(),
                        ));
                    }
                    let stored = ravaa_drive_desktop::engine::sync::set_selective_roots(
                        &state,
                        Some(&paths),
                    )?;
                    println!("Selective sync aktif untuk: {stored:?}");
                    Ok(())
                }
                Some("clear") => {
                    ravaa_drive_desktop::engine::sync::set_selective_roots(&state, None)?;
                    println!("Selective sync dicabut: semua folder disinkronkan lagi.");
                    Ok(())
                }
                _ => Err(RunError::Message(
                    "pakai: selective list|set <folder...> | clear".to_string(),
                )),
            }
        }
        Some("token") => {
            // Token dibaca dari stdin (bukan argv) agar tidak terlihat
            // di daftar proses `ps`. Server tujuan dari RAVA_SERVER_URL.
            let server_url = std::env::var("RAVA_SERVER_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_SERVER_URL.to_string());
            match args.get(1).map(String::as_str) {
                Some("set") => {
                    let mut input = String::new();
                    std::io::stdin().read_to_string(&mut input)?;
                    set_token(&server_url, &input)?;
                    println!("Token tersimpan di keyring OS untuk {server_url}.");
                    Ok(())
                }
                Some("status") => match get_token(&server_url)? {
                    Some(token) => {
                        let prefix: String = token.chars().take(12).collect();
                        println!("Token di keyring OS untuk {server_url}: ada (prefiks {prefix}…)");
                        Ok(())
                    }
                    None => {
                        println!("Token di keyring OS untuk {server_url}: belum ada");
                        Ok(())
                    }
                },
                Some("delete") => {
                    let removed = delete_token(&server_url)?;
                    println!(
                        "Token keyring untuk {server_url}: {}",
                        if removed {
                            "dihapus"
                        } else {
                            "memang tidak ada"
                        }
                    );
                    Ok(())
                }
                _ => Err(RunError::Message(
                    "pakai: token set|status|delete".to_string(),
                )),
            }
        }
        Some("autostart") => {
            let exec = current_exe_path()?;
            match args.get(1).map(String::as_str) {
                Some("on") => {
                    autostart_set(true, &exec)?;
                    println!("Autostart aktif (login berikutnya): {}", exec.display());
                    Ok(())
                }
                Some("off") => {
                    autostart_set(false, &exec)?;
                    println!("Autostart nonaktif.");
                    Ok(())
                }
                Some("status") => {
                    println!(
                        "Autostart: {} ({})",
                        if ravaa_drive_desktop::autostart::is_enabled(&exec) {
                            "aktif"
                        } else {
                            "tidak aktif"
                        },
                        exec.display()
                    );
                    Ok(())
                }
                _ => Err(RunError::Message(
                    "pakai: autostart on|off|status".to_string(),
                )),
            }
        }
        Some(other) => {
            eprintln!("perintah tidak dikenal: {other}\n\n{USAGE}");
            Err(RunError::Message(format!(
                "perintah tidak dikenal: {other}"
            )))
        }
    }
}

/// Config dev → client terotentikasi.
fn client_from_config() -> Result<(DevConfig, ServerClient), RunError> {
    let config = DevConfig::from_env()?;
    let client = ServerClient::new(&config.server_url, &config.token)?;
    Ok((config, client))
}
