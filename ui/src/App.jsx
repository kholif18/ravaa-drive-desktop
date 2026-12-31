import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import logoUrl from "./assets/logo.png";

// UI Milestone 5+: glassmorphism gelap + sidebar navigasi.
//
// UI hanya memanggil perintah Tauri (commands.rs) yang meneruskan ke
// SyncService library — tidak ada logika sync di sini, dan token hanya
// transit sesaat dari form ke keyring OS. Tidak ada perintah yang
// mengembalikan token ke frontend.

const glassPanel =
  "rounded-2xl border border-white/[0.06] bg-white/[0.04] p-4 shadow-lg backdrop-blur-md";
const btnPrimary =
  "rounded-xl bg-[#3b82f6] px-3.5 py-1.5 text-sm font-semibold text-white shadow-lg shadow-black/30 transition hover:bg-[#2563eb] disabled:cursor-not-allowed disabled:opacity-40 disabled:shadow-none";
const btnGlass =
  "rounded-xl border border-white/[0.06] bg-white/[0.04] px-3.5 py-1.5 text-sm font-medium text-[#ededed] backdrop-blur-md transition hover:bg-white/[0.08] disabled:cursor-not-allowed disabled:opacity-40";
const inputCls =
  "w-full rounded-xl border border-white/[0.06] bg-white/[0.04] px-3 py-2 text-sm text-[#ededed] placeholder:text-[#a1a1aa] backdrop-blur-md transition focus:border-[#3b82f6]/60 focus:outline-none focus:ring-2 focus:ring-[#3b82f6]/25";
const labelCls = "mb-1.5 block text-sm font-medium text-[#ededed]";
const subText = "text-xs text-[#a1a1aa]";

function formatRetry(epochSecs) {
  if (epochSecs == null) return "segera";
  return new Date(epochSecs * 1000).toLocaleString("id-ID");
}

function formatSyncTime(epochSecs) {
  if (!epochSecs) return null;
  return new Date(epochSecs * 1000).toLocaleString("id-ID", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function EyeIcon() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

function EyeOffIcon() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49" />
      <path d="M14.084 14.158a3 3 0 0 1-4.242-4.242" />
      <path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143" />
      <path d="m2 2 20 20" />
    </svg>
  );
}

/// Input password dengan tombol mata show/hide password.
function PasswordInput({
  id,
  value,
  onChange,
  placeholder,
  autoComplete,
  onKeyDown,
  visible,
  onToggle,
}) {
  return (
    <div className="relative">
      <input
        id={id}
        type={visible ? "text" : "password"}
        className={`${inputCls} pr-11`}
        value={value}
        onChange={onChange}
        placeholder={placeholder}
        autoComplete={autoComplete}
        onKeyDown={onKeyDown}
      />
      <button
        type="button"
        onClick={onToggle}
        aria-label={visible ? "Sembunyikan password" : "Tampilkan password"}
        title={visible ? "Sembunyikan password" : "Tampilkan password"}
        className="absolute right-2 top-1/2 -translate-y-1/2 rounded-lg p-1.5 text-[#a1a1aa] transition hover:bg-white/10 hover:text-white"
      >
        {visible ? <EyeOffIcon /> : <EyeIcon />}
      </button>
    </div>
  );
}

const NAV = [
  { id: "status", label: "Status" },
  { id: "konflik", label: "Konflik" },
  { id: "pengaturan", label: "Pengaturan" },
];

export default function App() {
  const [view, setView] = useState("status");
  const [status, setStatus] = useState(null);
  const [pubConfig, setPubConfig] = useState(null);
  const [me, setMe] = useState(null);
  const [meError, setMeError] = useState("");
  const [autostart, setAutostart] = useState(null);
  const [busy, setBusy] = useState("");
  const [resolving, setResolving] = useState("");
  const [notice, setNotice] = useState(null);
  const [form, setForm] = useState({ serverUrl: "", syncRoot: "", token: "" });
  const [loginForm, setLoginForm] = useState({ email: "", password: "" });
  const [showLoginPassword, setShowLoginPassword] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const [selectiveText, setSelectiveText] = useState("");

  const loadAll = useCallback(async () => {
    try {
      const [s, cfg] = await Promise.all([
        invoke("get_status"),
        invoke("get_public_config"),
      ]);
      setStatus(s);
      setPubConfig(cfg);
      setForm((prev) => ({
        serverUrl: cfg.server_url || prev.serverUrl,
        syncRoot: cfg.sync_root || prev.syncRoot,
        token: "",
      }));
      setSelectiveText((s.selective_roots ?? []).join("\n"));
    } catch (e) {
      setNotice({ type: "error", text: `Gagal membaca status: ${e}` });
    }
    try {
      setAutostart(await invoke("get_autostart"));
    } catch {
      setAutostart(null);
    }
  }, []);

  const testConnection = useCallback(async () => {
    try {
      const user = await invoke("get_me");
      setMe(user);
      setMeError("");
      return user;
    } catch (e) {
      setMe(null);
      setMeError(String(e));
      return null;
    }
  }, []);

  useEffect(() => {
    loadAll();
    testConnection();
  }, [loadAll, testConnection]);

  // Segarkan kartu status & koneksi secara berkala — daemon watcher
  // di background (backend) bisa mengubah antrean/entri tanpa
  // pengguna menekan apa pun. Hanya status+me yang diperbarui di sini;
  // field form tidak pernah ditimpa polling.
  useEffect(() => {
    const id = setInterval(async () => {
      try {
        setStatus(await invoke("get_status"));
      } catch {
        // abaikan: loadAll berikutnya akan menampilkan errornya
      }
      try {
        setMe(await invoke("get_me"));
        setMeError("");
      } catch (e) {
        setMe(null);
        setMeError(String(e));
      }
    }, 15000);
    return () => clearInterval(id);
  }, []);

  // Notifikasi banner hilang sendiri: sukses 4 dtk, error 7 dtk
  // (error lebih lama karena perlu dibaca). Tombol × juga menutupnya.
  useEffect(() => {
    if (!notice) return undefined;
    const timer = setTimeout(
      () => setNotice(null),
      notice.type === "error" ? 7000 : 4000
    );
    return () => clearTimeout(timer);
  }, [notice]);

  async function handleSync() {
    setBusy("sync");
    setNotice(null);
    try {
      const report = await invoke("sync_now");
      const parts = [
        `${report.completed} operasi tuntas`,
        `${report.pending_queue} sisa antrean`,
      ];
      if (report.failures?.length) {
        parts.push(
          `${report.failures.length} gagal (tetap di antrean untuk retry otomatis)`
        );
      }
      if (report.conflicts?.length) {
        parts.push(
          `${report.conflicts.length} konflik dipertahankan apa adanya (tidak ditimpa)`
        );
      }
      setNotice({ type: "ok", text: `Sinkronisasi selesai: ${parts.join(" · ")}.` });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
      testConnection();
    }
  }

  async function handleTogglePause() {
    if (!status) return;
    setBusy("pause");
    try {
      await invoke("set_paused", { paused: !status.paused });
      setNotice({
        type: "ok",
        text: status.paused
          ? "Sinkronisasi dilanjutkan."
          : "Sinkronisasi dijeda. Perubahan lokal tetap aman di disk dan antrean.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
    }
  }

  async function handleTest() {
    setBusy("test");
    setNotice(null);
    const user = await testConnection();
    setNotice(
      user
        ? { type: "ok", text: `Terhubung sebagai ${user.email}.` }
        : { type: "error", text: meError || "Koneksi/token belum bisa dipakai." }
    );
    setBusy("");
  }

  async function handleLogin() {
    setBusy("login");
    setNotice(null);
    try {
      const user = await invoke("login", {
        serverUrl: form.serverUrl.trim(),
        email: loginForm.email.trim(),
        password: loginForm.password,
        syncRoot: form.syncRoot.trim(),
      });
      setLoginForm({ email: "", password: "" });
      setNotice({
        type: "ok",
        text: `Masuk sebagai ${user.email} — token perangkat tersimpan di keyring OS.`,
      });
      await loadAll();
      await testConnection();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function handlePickFolder() {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Pilih folder sinkron Ravaa Drive",
        defaultPath: form.syncRoot || undefined,
      });
      if (typeof selected === "string" && selected) {
        setForm((prev) => ({ ...prev, syncRoot: selected }));
      }
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    }
  }

  async function handlePinSidebar() {
    setBusy("pin");
    try {
      const pinned = await invoke("pin_to_sidebar");
      setNotice({
        type: "ok",
        text: pinned
          ? "Folder sinkron disematkan ke sidebar file manager."
          : "Penyematan sidebar belum didukung di OS ini — folder default tetap mudah dicari dari profil pengguna.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function handleSave(e) {
    e.preventDefault();
    setBusy("save");
    setNotice(null);
    try {
      const cfg = await invoke("save_settings", {
        serverUrl: form.serverUrl.trim(),
        token: form.token.trim() ? form.token.trim() : null,
        syncRoot: form.syncRoot.trim(),
      });
      setPubConfig(cfg);
      setForm((prev) => ({ ...prev, token: "" }));
      setNotice({
        type: "ok",
        text: "Pengaturan tersimpan. Token (bila diisi) hanya ada di keyring OS.",
      });
      await loadAll();
      await testConnection();
    } catch (err) {
      setNotice({ type: "error", text: String(err) });
    } finally {
      setBusy("");
    }
  }

  async function handleSaveSelective() {
    const roots = selectiveText
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    setBusy("selective");
    setNotice(null);
    try {
      const stored = await invoke("set_selective_roots", { roots });
      setSelectiveText(stored ? stored.join("\n") : "");
      setNotice({
        type: "ok",
        text: stored
          ? `Hanya folder berikut yang disinkronkan: ${stored.join(", ")}. Folder lain dibekukan apa adanya (tidak dihapus).`
          : "Selective sync dicabut — semua folder disinkronkan lagi.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
    }
  }

  async function handleAutostartChange(e) {
    const enabled = e.target.checked;
    setBusy("autostart");
    try {
      const result = await invoke("set_autostart", { enabled });
      setAutostart(result);
      setNotice({
        type: "ok",
        text: enabled
          ? "Autostart aktif — aplikasi menyala sendiri tiap login."
          : "Autostart nonaktif.",
      });
    } catch (err) {
      setNotice({ type: "error", text: String(err) });
      await loadAll();
    } finally {
      setBusy("");
    }
  }

  async function handleResolve(path, choice) {
    setResolving(`${path}|${choice}`);
    setNotice(null);
    try {
      const report = await invoke("resolve_conflict", { path, choice });
      if (report.failures?.length) {
        setNotice({
          type: "error",
          text: `Resolusi ${path} belum tuntas: ${report.failures.length} operasi gagal dan tetap di antrean (akan dicoba lagi otomatis).`,
        });
      } else {
        setNotice({ type: "ok", text: `Konflik ${path} selesai dipilih.` });
      }
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setResolving("");
      loadAll();
      testConnection();
    }
  }

  async function handleOpenFolder() {
    try {
      await invoke("open_sync_root");
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    }
  }

  const paused = status?.paused ?? false;
  const queue = status?.queue ?? [];
  const conflicts = status?.conflicts ?? [];
  const connected = !!me;
  const connDot = connected
    ? "bg-emerald-400 shadow-[0_0_10px_rgba(52,211,153,0.9)]"
    : meError
      ? "bg-red-400 shadow-[0_0_10px_rgba(248,113,113,0.9)]"
      : "bg-zinc-500";

  return (
    <div className="flex min-h-screen text-[#ededed]">
      {/* ── Sidebar kiri ─────────────────────────────────────────── */}
      <aside className="sticky top-0 flex h-screen w-52 shrink-0 flex-col gap-4 border-r border-white/[0.06] bg-[#0A0A0A]/80 p-4 backdrop-blur-md">
        <div className="flex items-center gap-3">
          <img
            src={logoUrl}
            alt=""
            className="h-9 w-9 shrink-0 drop-shadow-lg"
          />
          <div className="min-w-0">
            <div className="truncate font-bold">Ravaa Drive</div>
            <div className="truncate text-xs text-[#a1a1aa]">
              {pubConfig?.server_url ?? "…"}
            </div>
          </div>
        </div>

        <nav className="space-y-1.5">
          {NAV.map((item) => {
            const active = view === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setView(item.id)}
                className={`flex w-full items-center justify-between rounded-xl px-3.5 py-2.5 text-left text-sm font-medium transition ${
                  active
                    ? "border border-white/[0.06] bg-white/[0.06] shadow-lg shadow-black/20"
                    : "border border-transparent text-[#a1a1aa] hover:bg-white/[0.04]"
                }`}
              >
                {item.label}
                {item.id === "konflik" && conflicts.length > 0 && (
                  <span className="rounded-full bg-amber-400/90 px-2 py-0.5 text-xs font-bold text-amber-950">
                    {conflicts.length}
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        <div className="mt-auto rounded-2xl border border-white/[0.06] bg-white/[0.04] p-3.5 backdrop-blur-md">
          <div className="flex items-center gap-2 text-sm font-medium">
            <span className={`h-2.5 w-2.5 rounded-full ${connDot}`} />
            {connected ? "Terhubung" : meError ? "Offline / token ditolak" : "Memeriksa…"}
          </div>
          <div className="mt-1 truncate text-xs text-[#a1a1aa]">
            {me ? me.email : meError || "belum dicek"}
          </div>
          <div className="mt-1 text-xs text-[#a1a1aa]">
            token: {pubConfig?.token_source ?? "…"}
          </div>
          {status?.last_sync_at && (
            <div className="mt-1 text-xs text-[#a1a1aa]">
              terakhir sync {formatSyncTime(status.last_sync_at)}
            </div>
          )}
        </div>
      </aside>

      {/* ── Konten utama: solid gelap (transparansi hanya sidebar) ── */}
      <div className="flex-1">
      <main className="mx-auto w-full max-w-3xl space-y-4 p-5">
        {notice && (
          <div
            className={`flex items-start justify-between gap-3 ${
              notice.type === "error"
                ? "rounded-2xl border border-red-300/30 bg-red-400/15 px-4 py-3 text-sm text-red-100 backdrop-blur-xl"
                : "rounded-2xl border border-emerald-300/30 bg-emerald-400/15 px-4 py-3 text-sm text-emerald-100 backdrop-blur-xl"
            }`}
          >
            <span>{notice.text}</span>
            <button
              type="button"
              aria-label="Tutup notifikasi"
              className="shrink-0 rounded-lg px-1.5 leading-none opacity-70 transition hover:opacity-100"
              onClick={() => setNotice(null)}
            >
              ×
            </button>
          </div>
        )}

        {view === "status" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Status sinkronisasi</h1>
              <p className="mt-1 text-sm text-zinc-300">
                {pubConfig
                  ? `${pubConfig.server_url} · token: ${pubConfig.token_source}`
                  : "Memuat konfigurasi…"}
              </p>
            </header>

            <section className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider text-[#a1a1aa]">
                  Koneksi
                </div>
                <div className="mt-1 font-semibold">
                  {me ? "Terhubung" : meError ? "Offline / token ditolak" : "…"}
                </div>
                <div className={`mt-1 truncate ${subText}`}>
                  {me ? me.email : meError || "belum dicek"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider text-[#a1a1aa]">
                  Status
                </div>
                <div className="mt-1 font-semibold">
                  {status?.syncing || busy === "sync"
                    ? "Menyinkronkan"
                    : paused
                      ? "Dijeda"
                      : "Aktif"}
                </div>
                <div className={`mt-1 ${subText}`}>
                  {status?.syncing || busy === "sync"
                    ? "sinkronisasi latar berjalan…"
                    : status?.last_sync_at
                      ? `terakhir ${formatSyncTime(status.last_sync_at)}`
                      : "folder lokal biasa (offline-friendly)"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider text-[#a1a1aa]">
                  Antrean
                </div>
                <div className="mt-1 font-semibold">{queue.length} operasi</div>
                <div className={`mt-1 ${subText}`}>
                  {status ? `${status.entries} entri tersinkron` : "memuat…"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider text-[#a1a1aa]">
                  Konflik
                </div>
                <div className="mt-1 font-semibold">{conflicts.length} konflik</div>
                <div className={`mt-1 ${subText}`}>
                  {conflicts.length ? "kedua versi dipertahankan" : "tidak ada"}
                </div>
              </div>
            </section>

            <section className="flex flex-wrap gap-2">
              <button
                className={btnPrimary}
                onClick={handleSync}
                disabled={!!busy || paused || !pubConfig?.token_present}
                title={
                  paused
                    ? "Sinkronisasi sedang dijeda"
                    : !pubConfig?.token_present
                      ? "Atur token di Pengaturan dulu"
                      : "Jalankan satu siklus sync sekarang"
                }
              >
                {busy === "sync" ? "Menyinkronkan…" : "Sync now"}
              </button>
              <button className={btnGlass} onClick={handleTogglePause} disabled={!!busy}>
                {paused ? "Lanjutkan" : "Jeda"}
              </button>
              <button className={btnGlass} onClick={handleTest} disabled={!!busy}>
                Uji koneksi
              </button>
              <button className={btnGlass} onClick={handleOpenFolder} disabled={!!busy}>
                Buka folder
              </button>
              <button
                className={btnGlass}
                onClick={() => {
                  loadAll();
                  testConnection();
                }}
                disabled={!!busy}
              >
                Muat ulang
              </button>
            </section>

            {status?.paused_prefixes?.length > 0 && (
              <section className="rounded-2xl border border-white/[0.06] bg-white/[0.04] p-4 text-sm text-zinc-300 backdrop-blur-md">
                <span className="font-medium text-white">Folder dijeda sinkron:</span>{" "}
                {status.paused_prefixes.map((p) => (p === "" ? "(root)" : p)).join(", ")}.
                Cabut penanda <code>.ravaapause</code> di folder itu untuk melanjutkan.
              </section>
            )}

            <section className={glassPanel}>
              <h2 className="font-semibold">Antrean tertunda</h2>
              {queue.length === 0 ? (
                <p className={`mt-2 text-sm ${subText}`}>
                  Kosong — semua operasi sudah terkonfirmasi server.
                </p>
              ) : (
                <ul className="mt-2 space-y-2 text-sm">
                  {queue.map((item) => (
                    <li
                      key={item.id}
                      className="border-b border-white/10 pb-2 last:border-0"
                    >
                      <span className="font-medium">#{item.id}</span> {item.label}
                      <span className={`block ${subText}`}>
                        gagal {item.attempts}× · retry berikutnya{" "}
                        {formatRetry(item.next_retry_at)}
                        {item.last_error ? ` · terakhir: ${item.last_error}` : ""}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <footer className="text-xs text-[#a1a1aa]">
              Saat offline, perubahan lokal tetap aman di disk dan antrean. Jendela ini hanya
              pengendali — engine sync yang sama dengan CLI{" "}
              <code className="text-zinc-300">ravaa-drive-desktop sync</code>.
            </footer>
          </>
        )}

        {view === "konflik" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Konflik</h1>
              <p className="mt-1 text-sm text-zinc-300">
                Kedua versi dipertahankan apa adanya sampai kamu memilih — tidak ada yang
                ditimpa diam-diam.
              </p>
            </header>

            {conflicts.length === 0 ? (
              <section className={glassPanel}>
                <div className="text-sm text-zinc-300">
                  Tidak ada konflik — semua versi di kedua sisi selaras.
                </div>
              </section>
            ) : (
              <section className="space-y-3">
                {conflicts.map((conflict) => (
                  <div
                    key={conflict.path}
                    className="rounded-3xl border border-amber-200/25 bg-amber-400/10 p-5 shadow-[0_8px_40px_rgba(0,0,0,0.35)] backdrop-blur-xl"
                  >
                    <div className="font-semibold text-amber-50">{conflict.path}</div>
                    {conflict.copy_path && (
                      <div className="mt-1 text-xs text-amber-200/80">
                        Salinan versi lawan: {conflict.copy_path}
                      </div>
                    )}
                    <div className="mt-3 flex flex-wrap gap-2">
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "local")}
                      >
                        {resolving === `${conflict.path}|local`
                          ? "Memakai lokal…"
                          : "Pakai versi lokal"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "remote")}
                        title="Timpa file lokal dengan versi server"
                      >
                        {resolving === `${conflict.path}|remote`
                          ? "Memakai server…"
                          : "Pakai versi server"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving || !conflict.copy_path}
                        onClick={() => handleResolve(conflict.path, "keep_both")}
                        title={
                          conflict.copy_path
                            ? "Salinan ikut tersinkron sebagai file tersendiri"
                            : "Tidak ada salinan konflik untuk file ini"
                        }
                      >
                        {resolving === `${conflict.path}|keep_both`
                          ? "Menyimpan keduanya…"
                          : "Simpan keduanya"}
                      </button>
                    </div>
                  </div>
                ))}
              </section>
            )}
          </>
        )}

        {view === "pengaturan" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Pengaturan</h1>
              <p className="mt-1 text-sm text-zinc-300">
                Masuk dengan akunmu — token perangkat dibuat otomatis dan hanya disimpan di
                keyring OS.
              </p>
            </header>

            <section className={glassPanel}>
              <h2 className="font-semibold">Server</h2>
              <div className="mt-3">
                <label className={labelCls} htmlFor="serverUrl">
                  URL server Ravaa Drive
                </label>
                <input
                  id="serverUrl"
                  className={inputCls}
                  value={form.serverUrl}
                  onChange={(e) => setForm({ ...form, serverUrl: e.target.value })}
                  placeholder="https://drive.contoh.id"
                />
                <p className={`mt-1 ${subText}`}>
                  Alamat server Ravaa yang sudah kamu deploy. `http://localhost:2713` hanya
                  benar bila server berjalan di komputer ini — kalau tidak ada server di
                  alamat itu, login akan gagal terhubung.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Masuk ke server</h2>
              <div className="mt-3 space-y-3">
                <div>
                  <label className={labelCls} htmlFor="loginEmail">
                    Email
                  </label>
                  <input
                    id="loginEmail"
                    type="email"
                    className={inputCls}
                    value={loginForm.email}
                    onChange={(e) => setLoginForm({ ...loginForm, email: e.target.value })}
                    placeholder="nama@contoh.id"
                    autoComplete="username"
                  />
                </div>
                <div>
                  <label className={labelCls} htmlFor="loginPassword">
                    Password
                  </label>
                  <PasswordInput
                    id="loginPassword"
                    value={loginForm.password}
                    onChange={(e) =>
                      setLoginForm({ ...loginForm, password: e.target.value })
                    }
                    placeholder="Password akun Ravaa Drive"
                    autoComplete="current-password"
                    visible={showLoginPassword}
                    onToggle={() => setShowLoginPassword((v) => !v)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        handleLogin();
                      }
                    }}
                  />
                </div>
                <button
                  type="button"
                  className={btnPrimary}
                  onClick={handleLogin}
                  disabled={!!busy || !form.serverUrl.trim() || !loginForm.email.trim()}
                  title={
                    !form.serverUrl.trim()
                      ? "Isi URL server di kartu Server di atas dulu"
                      : !loginForm.email.trim()
                        ? "Isi email dulu"
                        : "Masuk dan simpan token perangkat ke keyring OS"
                  }
                >
                  {busy === "login" ? "Masuk…" : "Masuk & simpan token"}
                </button>
                <p className={subText}>
                  Tidak perlu menambahkan token manual: server membuat token perangkat
                  baru untuk mesin ini saat masuk, dan token itu hanya disimpan di keyring
                  OS (tidak pernah ke file biasa). Cabut tokennya kapan saja dari panel
                  admin server. Field token manual di bawah hanya untuk perangkat yang
                  tokennya dibuatkan admin.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Token manual & folder</h2>
              <form onSubmit={handleSave} className="mt-3 space-y-3">
                <div>
                  <label className={labelCls} htmlFor="token">
                    Token perangkat (ravaa_…) — manual
                  </label>
                  <PasswordInput
                    id="token"
                    value={form.token}
                    onChange={(e) => setForm({ ...form, token: e.target.value })}
                    placeholder={
                      pubConfig?.token_present
                        ? "Sudah tersimpan di keyring OS — isi hanya bila mengganti"
                        : "Tempel token dari panel admin server (scope drive), atau masuk di atas"
                    }
                    autoComplete="off"
                    visible={showToken}
                    onToggle={() => setShowToken((v) => !v)}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Sumber token sekarang: {pubConfig?.token_source ?? "…"}. Bila kamu sudah
                    masuk dengan email/password di atas, kosongkan field ini — tokennya
                    sudah tersimpan otomatis. Token tidak pernah ditulis ke file
                    biasa/config — hanya keyring OS.
                  </p>
                </div>
                <div>
                  <label className={labelCls} htmlFor="syncRoot">
                    Folder lokal sinkron
                  </label>
                  <div className="flex flex-wrap items-stretch gap-2">
                    <input
                      id="syncRoot"
                      className={`${inputCls} flex-1`}
                      value={form.syncRoot}
                      onChange={(e) => setForm({ ...form, syncRoot: e.target.value })}
                      required
                    />
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handlePickFolder}
                      title="Pilih folder dengan dialog file manager OS"
                    >
                      Pilih…
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={() =>
                        pubConfig?.default_sync_root &&
                        setForm((prev) => ({ ...prev, syncRoot: pubConfig.default_sync_root }))
                      }
                      title="Kembalikan ke folder default"
                    >
                      Default
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handlePinSidebar}
                      disabled={!!busy}
                      title="Sematkan folder ini ke sidebar file manager (Places/Bookmarks)"
                    >
                      Sematkan ke sidebar
                    </button>
                  </div>
                  <p className={`mt-1 ${subText}`}>
                    Default: {pubConfig?.default_sync_root ?? "…"} — dibuat otomatis oleh
                    aplikasi bila belum ada, dan tampil di sidebar file manager setelah
                    disematkan. Sesudah masuk, isi folder langsung disinkronkan dari server.
                  </p>
                </div>
                <label className="flex items-center gap-2 text-sm text-slate-200">
                  <input
                    type="checkbox"
                    className="h-4 w-4 accent-[#3b82f6]"
                    checked={autostart ?? false}
                    onChange={handleAutostartChange}
                    disabled={busy === "autostart"}
                  />
                  Jalankan otomatis tiap login (autostart)
                </label>
                <div>
                  <label className={labelCls} htmlFor="selectiveRoots">
                    Folder terpilih (selective sync, satu per baris)
                  </label>
                  <textarea
                    id="selectiveRoots"
                    className={inputCls}
                    rows={3}
                    value={selectiveText}
                    onChange={(e) => setSelectiveText(e.target.value)}
                    placeholder={"Kosong = semua folder disinkronkan\nDokumen\nFoto/Keluarga"}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Folder yang tidak terdaftar dibekukan apa adanya di kedua sisi — tidak
                    diunduh, tidak diunggah, tidak dihapus.
                  </p>
                  <button
                    type="button"
                    className={`${btnGlass} mt-2`}
                    onClick={handleSaveSelective}
                    disabled={!!busy}
                  >
                    {busy === "selective" ? "Menyimpan…" : "Simpan folder terpilih"}
                  </button>
                </div>
                <button type="submit" className={btnPrimary} disabled={!!busy}>
                  {busy === "save" ? "Menyimpan…" : "Simpan pengaturan"}
                </button>
              </form>
            </section>
          </>
        )}
      </main>
      </div>
    </div>
  );
}
