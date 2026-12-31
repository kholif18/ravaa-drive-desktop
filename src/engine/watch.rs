//! Watcher daemon (Milestone 3): event filesystem + scan berkala
//! memicu siklus sync, **tidak pernah** menyentuh jaringan langsung.
//!
//! Desain anti-hilang dan anti-loop:
//! - Event `notify` hanya menjadi sinyal pemicu. Siklusnya selalu
//!   [`SyncService::sync_now`] penuh (scan segar → diff → antrean →
//!   eksekusi), jadi event yang hilang/tergabung/berlebihan tidak
//!   berpengaruh pada kebenaran — scan berkala 60 detik adalah jaring
//!   pengamannya (rename massal `git checkout` tetap ketemu).
//! - Siklus diawali flush antrean di dalam `run_sync`, jadi operasi
//!   yang gagal saat offline otomatis dicoba lagi dengan backoff
//!   setiap siklus yang due, tanpa campur tangan.
//! - Saat offline, `sync_now` gagal di pencarian rencana *setelah*
//!   mencoba flush antrean; daemon mencatatnya dan terus berjalan.
//!   Perubahan lokal selama offline ditemukan scan siklus pertama
//!   setelah jaringan pulih — sengaja tidak ada "enqueue buta" saat
//!   offline, karena upload overwrite buta bisa menimpa suntingan
//!   remote yang terjadi bersamaan (pelanggaran kebijakan konflik).
//! - Tulisannya engine sendiri (`.part` → rename, rename lokal) ikut
//!   memicu event; siklus sesudahnya akan menemukan keadaan sudah
//!   tersinkron dan selesai tanpa operasi. File `.part` diabaikan scan.
//!
//! Loop berhenti rapi lewat flag `shutdown` (CLI memakai Ctrl-C).

use crate::engine::service::SyncService;
use notify::{EventKind, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Konfigurasi watcher.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchConfig {
    /// Jeda tenang setelah event terakhir sebelum siklus jalan.
    /// Aplikasi yang menulis file besar bertahap tidak memicu
    /// puluhan siklus; satu siklus membaca keadaan akhirnya.
    pub debounce: Duration,
    /// Interval scan berkala penuh (jaring pengaman event hilang).
    pub periodic_interval: Duration,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(1500),
            periodic_interval: Duration::from_secs(60),
        }
    }
}

/// Ringkasan satu sesi watcher (untuk laporan CLI/log).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct WatchSummary {
    /// Siklus yang benar-benar dijalankan sync (tidak termasuk skip jeda).
    pub cycles: u64,
    /// Siklus yang selesai tanpa error (termasuk "tidak ada perubahan").
    pub succeeded: u64,
    /// Siklus yang gagal (umumnya offline / sesi berakhir) — daemon
    /// tetap hidup dan mencoba lagi pada siklus berikut.
    pub failed: u64,
}

/// Error watcher.
#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    /// Error IO (folder sinkron tidak bisa dibuat/diawasi).
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Error notify.
    #[error(transparent)]
    Notify(#[from] notify::Error),
}

/// Apakah event ini relevan sebagai pemicu siklus?
/// Event akses baca (dibaca editor/antivirus) diabaikan — hanya
/// perubahan isi/keberadaan yang bisa mengubah hasil scan.
fn relevant(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_))
}

/// Watcher aktif pada satu root + kanal sinyalnya.
struct ActiveWatcher {
    // Disimpan agar tidak drop (drop = berhenti memantau).
    _watcher: notify::RecommendedWatcher,
    rx: mpsc::UnboundedReceiver<()>,
    root: PathBuf,
}

/// Pasang watcher rekursif pada `root` dan jembatan std→tokio channel.
/// Folder dibuat bila belum ada (folder sinkron pertama kali).
fn start_watcher(root: &Path) -> Result<ActiveWatcher, WatchError> {
    std::fs::create_dir_all(root)?;

    let (std_tx, std_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let (tokio_tx, tokio_rx) = mpsc::unbounded_channel::<()>();
    std::thread::spawn(move || {
        while let Ok(result) = std_rx.recv() {
            if let Ok(event) = result {
                if relevant(&event.kind) && tokio_tx.send(()).is_err() {
                    break;
                }
            }
        }
    });

    let mut watcher = notify::recommended_watcher(std_tx)?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(ActiveWatcher {
        _watcher: watcher,
        rx: tokio_rx,
        root: root.to_path_buf(),
    })
}

/// Tunggu sampai sinyal berhenti selama `debounce` (jendela tenang),
/// menelan semua event yang datang di antaranya.
async fn wait_for_quiet(rx: &mut mpsc::UnboundedReceiver<()>, debounce: Duration) {
    // Setiap sinyal me-reset jendela tenang; timeout (tenang) atau
    // channel tertutup (Ok(None)) sama-sama mengakhiri penantian.
    while let Ok(Some(())) = tokio::time::timeout(debounce, rx.recv()).await {}
}

/// Panggilan balik opsional sesudah tiap siklus (mis. memperbarui
/// tooltip tray dari status backend terbaru).
pub type CycleCallback = Arc<dyn Fn() + Send + Sync>;

fn notify_cycle(on_cycle: &Option<CycleCallback>) {
    if let Some(callback) = on_cycle {
        callback();
    }
}

/// Satu siklus sync lewat service; kegagalan dicatat, tidak mematikan loop.
async fn run_cycle(
    service: &SyncService,
    summary: &mut WatchSummary,
    reason: &str,
    on_cycle: &Option<CycleCallback>,
) {
    if service.is_paused() {
        eprintln!("[watch] {reason}: dijeda — siklus dilewati");
        notify_cycle(on_cycle);
        return;
    }
    summary.cycles += 1;
    match service.sync_now().await {
        Ok(report) => {
            summary.succeeded += 1;
            if report.completed > 0 || report.planned_ops > 0 || !report.conflicts.is_empty() {
                eprintln!(
                    "[watch] {reason}: selesai ({} tuntas, {} sisa antrean, {} konflik)",
                    report.completed,
                    report.pending_queue,
                    report.conflicts.len()
                );
            }
        }
        Err(err) => {
            summary.failed += 1;
            eprintln!(
                "[watch] {reason}: belum bisa sync ({err}) — dicoba lagi pada siklus berikut"
            );
        }
    }
    notify_cycle(on_cycle);
}

/// Jalankan daemon watcher sampai `shutdown` terpasang.
///
/// Pemicu siklus: tick pertama langsung (interval tokio), setiap
/// gugus event setelah debounce, dan scan berkala. Bila Pengaturan
/// mengganti folder sinkron saat runtime, watcher dibangun ulang ke
/// folder baru. Kanal event yang tertutup (watcher mati) juga
/// dibangun ulang dari root terkini.
pub async fn run_watch_loop(
    service: Arc<SyncService>,
    config: WatchConfig,
    shutdown: Arc<AtomicBool>,
    on_cycle: Option<CycleCallback>,
) -> Result<WatchSummary, WatchError> {
    let initial_root = service.config_snapshot().sync_root;
    let mut watched = start_watcher(&initial_root)?;
    eprintln!(
        "[watch] memantau {} (debounce {:?}, scan berkala {:?})",
        initial_root.display(),
        config.debounce,
        config.periodic_interval
    );

    let mut summary = WatchSummary::default();
    let mut tick = tokio::time::interval(config.periodic_interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    while !shutdown.load(Ordering::SeqCst) {
        tokio::select! {
            _ = tick.tick() => {
                run_cycle(&service, &mut summary, "scan berkala", &on_cycle).await;
            }
            event = watched.rx.recv() => {
                match event {
                    Some(()) => {
                        wait_for_quiet(&mut watched.rx, config.debounce).await;
                        run_cycle(&service, &mut summary, "perubahan file", &on_cycle).await;
                    }
                    None => {
                        // Kanal forwarding mati (watcher berhenti):
                        // bangun ulang agar daemon tidak buta diam-diam.
                        let root = service.config_snapshot().sync_root;
                        eprintln!("[watch] watcher terputus, membangun ulang pada {}", root.display());
                        watched = start_watcher(&root)?;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                // Jajak berkala murah: shutdown + folder ganti di Pengaturan.
                let current_root = service.config_snapshot().sync_root;
                if current_root != watched.root {
                    eprintln!(
                        "[watch] folder sinkron berganti {} -> {}",
                        watched.root.display(),
                        current_root.display()
                    );
                    watched = start_watcher(&current_root)?;
                }
            }
        }
    }
    eprintln!(
        "[watch] berhenti ({} siklus, {} sukses, {} gagal)",
        summary.cycles, summary.succeeded, summary.failed
    );
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind};

    #[test]
    fn config_default_debounce_dan_berkala() {
        let cfg = WatchConfig::default();
        assert_eq!(cfg.debounce, Duration::from_millis(1500));
        assert_eq!(cfg.periodic_interval, Duration::from_secs(60));
    }

    #[test]
    fn event_akses_diabaikan_sisanya_relevan() {
        assert!(!relevant(&EventKind::Access(AccessKind::Read)));
        assert!(relevant(&EventKind::Create(CreateKind::File)));
        assert!(relevant(&EventKind::Any));
    }

    #[tokio::test]
    async fn debounce_menelan_gugus_event_sampai_tenang() {
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        // Tahan satu pegangan sender tetap hidup selama wait_for_quiet:
        // kalau semua sender mati, channel tertutup dan fungsi keluar
        // lewat cabang None — bukan yang diuji di sini.
        let hold_open = tx.clone();
        let sender = tokio::spawn(async move {
            for _ in 0..3 {
                let _ = tx.send(());
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let started = std::time::Instant::now();
        // 150ms tenang sesudah event terakhir (~50ms): total nominal
        // ~200ms. Batas bawah longgar terhadap granularitas scheduler.
        wait_for_quiet(&mut rx, Duration::from_millis(150)).await;
        let elapsed = started.elapsed();
        sender.await.expect("sender selesai");
        assert!(
            elapsed >= Duration::from_millis(120),
            "harus menunggu jendela tenang penuh, hanya {elapsed:?}"
        );
        drop(hold_open);
        assert!(
            rx.try_recv().is_err(),
            "semua sinyal gugus harus tertelan debounce"
        );
    }
}
