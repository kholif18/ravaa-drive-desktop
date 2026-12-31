import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

// UI tipis Milestone 2: hanya memanggil perintah Tauri (commands.rs)
// yang meneruskan ke SyncService library. Tidak ada logika sync di sini,
// dan token tidak pernah singgah lebih lama dari submit form Pengaturan.

const btnPrimary =
  "rounded bg-sky-600 px-4 py-2 font-medium text-white hover:bg-sky-500 disabled:cursor-not-allowed disabled:bg-slate-400";
const btnSecondary =
  "rounded border border-slate-300 bg-white px-4 py-2 font-medium text-slate-700 hover:bg-slate-100 disabled:cursor-not-allowed disabled:opacity-50";
const inputCls =
  "w-full rounded border border-slate-300 px-3 py-2 text-sm focus:border-sky-500 focus:outline-none";
const labelCls = "mb-1 block text-sm font-medium text-slate-700";

function formatRetry(epochSecs) {
  if (epochSecs == null) return "segera";
  return new Date(epochSecs * 1000).toLocaleString("id-ID");
}

export default function App() {
  const [status, setStatus] = useState(null);
  const [pubConfig, setPubConfig] = useState(null);
  const [me, setMe] = useState(null);
  const [meError, setMeError] = useState("");
  const [autostart, setAutostart] = useState(null);
  const [busy, setBusy] = useState("");
  const [resolving, setResolving] = useState("");
  const [notice, setNotice] = useState(null);
  const [form, setForm] = useState({ serverUrl: "", syncRoot: "", token: "" });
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

  return (
    <div className="min-h-screen bg-slate-50 text-slate-900">
      <main className="mx-auto max-w-3xl space-y-6 p-6">
        <header>
          <h1 className="text-2xl font-bold">Ravaa Drive Desktop</h1>
          <p className="mt-1 text-sm text-slate-600">
            {pubConfig
              ? `${pubConfig.server_url} · token: ${pubConfig.token_source}`
              : "Memuat konfigurasi…"}
          </p>
        </header>

        {notice && (
          <div
            className={
              notice.type === "error"
                ? "rounded border border-red-300 bg-red-50 px-4 py-3 text-sm text-red-800"
                : "rounded border border-emerald-300 bg-emerald-50 px-4 py-3 text-sm text-emerald-800"
            }
          >
            {notice.text}
          </div>
        )}

        <section className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          <div className="rounded border border-slate-200 bg-white p-4">
            <div className="text-xs font-medium uppercase tracking-wide text-slate-500">
              Koneksi
            </div>
            <div className="mt-1 font-semibold">
              {me ? "Terhubung" : meError ? "Offline / token ditolak" : "…"}
            </div>
            <div className="mt-1 truncate text-xs text-slate-500">
              {me ? me.email : meError || "belum dicek"}
            </div>
          </div>
          <div className="rounded border border-slate-200 bg-white p-4">
            <div className="text-xs font-medium uppercase tracking-wide text-slate-500">
              Status
            </div>
            <div className="mt-1 font-semibold">{paused ? "Dijeda" : "Aktif"}</div>
            <div className="mt-1 text-xs text-slate-500">
              {busy === "sync" ? "menyinkronkan…" : "folder lokal biasa (offline-friendly)"}
            </div>
          </div>
          <div className="rounded border border-slate-200 bg-white p-4">
            <div className="text-xs font-medium uppercase tracking-wide text-slate-500">
              Antrean
            </div>
            <div className="mt-1 font-semibold">{queue.length} operasi</div>
            <div className="mt-1 text-xs text-slate-500">
              {status ? `${status.entries} entri tersinkron` : "memuat…"}
            </div>
          </div>
          <div className="rounded border border-slate-200 bg-white p-4">
            <div className="text-xs font-medium uppercase tracking-wide text-slate-500">
              Konflik
            </div>
            <div className="mt-1 font-semibold">{conflicts.length} konflik</div>
            <div className="mt-1 text-xs text-slate-500">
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
          <button className={btnSecondary} onClick={handleTogglePause} disabled={!!busy}>
            {paused ? "Lanjutkan" : "Jeda"}
          </button>
          <button className={btnSecondary} onClick={handleTest} disabled={!!busy}>
            Uji koneksi
          </button>
          <button className={btnSecondary} onClick={handleOpenFolder} disabled={!!busy}>
            Buka folder
          </button>
          <button
            className={btnSecondary}
            onClick={() => {
              loadAll();
              testConnection();
            }}
            disabled={!!busy}
          >
            Muat ulang
          </button>
        </section>

        {conflicts.length > 0 && (
          <section className="rounded border border-amber-300 bg-amber-50 p-4">
            <h2 className="font-semibold text-amber-900">Konflik — pilih versi</h2>
            <p className="mt-1 text-sm text-amber-800">
              Kedua versi dipertahankan apa adanya dan berkas ini dibekukan dari sinkronisasi
              otomatis sampai kamu memilih. Salinan versi lawan ada sebagai file{" "}
              <code>(konflik …)</code> di folder yang sama.
            </p>
            <ul className="mt-3 space-y-3">
              {conflicts.map((conflict) => (
                <li
                  key={conflict.path}
                  className="rounded border border-amber-200 bg-white/60 p-3"
                >
                  <div className="font-medium text-amber-950">{conflict.path}</div>
                  {conflict.copy_path && (
                    <div className="mt-1 text-xs text-amber-800">
                      Salinan versi lawan: {conflict.copy_path}
                    </div>
                  )}
                  <div className="mt-2 flex flex-wrap gap-2">
                    <button
                      className={btnSecondary}
                      disabled={!!resolving}
                      onClick={() => handleResolve(conflict.path, "local")}
                    >
                      {resolving === `${conflict.path}|local`
                        ? "Memakai lokal…"
                        : "Pakai versi lokal"}
                    </button>
                    <button
                      className={btnSecondary}
                      disabled={!!resolving}
                      onClick={() => handleResolve(conflict.path, "remote")}
                      title="Timpa file lokal dengan versi server"
                    >
                      {resolving === `${conflict.path}|remote`
                        ? "Memakai server…"
                        : "Pakai versi server"}
                    </button>
                    <button
                      className={btnSecondary}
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
                </li>
              ))}
            </ul>
          </section>
        )}

        {status?.paused_prefixes?.length > 0 && (
          <section className="rounded border border-slate-300 bg-slate-100 p-4 text-sm text-slate-700">
            <span className="font-medium">Folder dijeda sinkron:</span>{" "}
            {status.paused_prefixes.map((p) => (p === "" ? "(root)" : p)).join(", ")}.
            Cabut penanda <code>.ravaapause</code> di folder itu untuk melanjutkan.
          </section>
        )}

        <section className="rounded border border-slate-200 bg-white p-4">
          <h2 className="font-semibold">Antrean tertunda</h2>
          {queue.length === 0 ? (
            <p className="mt-2 text-sm text-slate-500">
              Kosong — semua operasi sudah terkonfirmasi server.
            </p>
          ) : (
            <ul className="mt-2 space-y-2 text-sm">
              {queue.map((item) => (
                <li key={item.id} className="border-b border-slate-100 pb-2 last:border-0">
                  <span className="font-medium">#{item.id}</span> {item.label}
                  <span className="block text-xs text-slate-500">
                    gagal {item.attempts}× · retry berikutnya {formatRetry(item.next_retry_at)}
                    {item.last_error ? ` · terakhir: ${item.last_error}` : ""}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="rounded border border-slate-200 bg-white p-4">
          <h2 className="font-semibold">Pengaturan</h2>
          <form onSubmit={handleSave} className="mt-3 space-y-3">
            <div>
              <label className={labelCls} htmlFor="serverUrl">
                URL server
              </label>
              <input
                id="serverUrl"
                className={inputCls}
                value={form.serverUrl}
                onChange={(e) => setForm({ ...form, serverUrl: e.target.value })}
                placeholder="https://drive.contoh.id"
                required
              />
            </div>
            <div>
              <label className={labelCls} htmlFor="token">
                Token perangkat (ravaa_…)
              </label>
              <input
                id="token"
                type="password"
                className={inputCls}
                value={form.token}
                onChange={(e) => setForm({ ...form, token: e.target.value })}
                placeholder={
                  pubConfig?.token_present
                    ? "Sudah tersimpan di keyring OS — isi hanya bila mengganti"
                    : "Tempel token dari panel admin server (scope drive)"
                }
                autoComplete="off"
              />
              <p className="mt-1 text-xs text-slate-500">
                Sumber token sekarang: {pubConfig?.token_source ?? "…"}.
                Token tidak pernah ditulis ke file biasa/config — hanya keyring OS.
              </p>
            </div>
            <div>
              <label className={labelCls} htmlFor="syncRoot">
                Folder lokal sinkron
              </label>
              <input
                id="syncRoot"
                className={inputCls}
                value={form.syncRoot}
                onChange={(e) => setForm({ ...form, syncRoot: e.target.value })}
                required
              />
            </div>
            <label className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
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
              <p className="mt-1 text-xs text-slate-500">
                Folder yang tidak terdaftar dibekukan apa adanya di kedua sisi — tidak
                diunduh, tidak diunggah, tidak dihapus.
              </p>
              <button
                type="button"
                className={btnSecondary}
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

        <footer className="text-xs text-slate-500">
          Saat offline, perubahan lokal tetap aman di disk dan antrean. Jendela ini hanya
          pengendali — engine sync yang sama dengan CLI <code>ravaa-drive-desktop sync</code>.
        </footer>
      </main>
    </div>
  );
}
