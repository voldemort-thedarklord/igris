import { useCallback, useEffect, useState } from "react";
import {
  AppWindow,
  Code2,
  ExternalLink,
  FolderOpen,
  Globe,
  Music,
  Play,
  Plus,
  RefreshCw,
  SkipBack,
  SkipForward,
  Trash2,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { DarkSelect } from "../../components/DarkSelect";
import type { DetectedApp } from "../../bindings/DetectedApp";
import type { IntegrationSettings } from "../../bindings/IntegrationSettings";
import type { SpotifyStatus } from "../../bindings/SpotifyStatus";

export function IntegrationsSettings() {
  const [settings, setSettings] = useState<IntegrationSettings | null>(null);
  const [apps, setApps] = useState<DetectedApp[]>([]);
  const [spotify, setSpotify] = useState<SpotifyStatus | null>(null);
  const [spotifyQuery, setSpotifyQuery] = useState("");
  const [testUrl, setTestUrl] = useState("https://github.com");

  const [newAppName, setNewAppName] = useState("");
  const [newAppCategory, setNewAppCategory] = useState<"editor" | "browser" | "media" | "app">(
    "editor"
  );
  const [newAppExe, setNewAppExe] = useState("");
  const [newAppArgs, setNewAppArgs] = useState("");

  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const [cfg, appList, sp] = await Promise.all([
        api.getIntegrationSettings(),
        api.listConnectedApps(),
        api.getSpotifyStatus().catch(() => null),
      ]);
      setSettings(cfg);
      setApps(appList);
      setSpotify(sp);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const updateSettings = async (patch: Partial<IntegrationSettings>) => {
    if (!settings) return;
    setError(null);
    const next = { ...settings, ...patch };
    setSettings(next);
    try {
      const saved = await api.setIntegrationSettings(next);
      setSettings(saved);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleOpenTestUrl = async () => {
    if (!testUrl.trim()) return;
    setError(null);
    setNotice(null);
    try {
      const opened = await api.openBrowserUrl(testUrl.trim());
      setNotice(`Opened ${opened}`);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleSpotifyAction = async (action: string, query?: string) => {
    setError(null);
    setNotice(null);
    try {
      await api.controlSpotify(action, query);
      const st = await api.getSpotifyStatus().catch(() => null);
      if (st) setSpotify(st);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleSpotifyPlayQuery = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!spotifyQuery.trim()) return;
    await handleSpotifyAction("play_query", spotifyQuery.trim());
    setNotice(`Sent "${spotifyQuery.trim()}" to the Spotify desktop app.`);
  };

  const handleAddCustomApp = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newAppName.trim() || !newAppExe.trim()) return;
    setError(null);
    setNotice(null);
    try {
      const parsedArgs = newAppArgs
        .split(/\s+/)
        .map((s) => s.trim())
        .filter(Boolean);
      const saved = await api.saveCustomApp({
        id: null,
        name: newAppName.trim(),
        category: newAppCategory,
        executable: newAppExe.trim(),
        default_args: parsedArgs,
      });
      setNewAppName("");
      setNewAppExe("");
      setNewAppArgs("");
      setNotice(`Connected "${saved.name}".`);
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleDeleteCustomApp = async (id: string) => {
    setError(null);
    try {
      await api.deleteCustomApp(id);
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleLaunchApp = async (appId: string) => {
    setError(null);
    try {
      await api.launchConnectedApp(appId);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  if (!settings) return null;

  const browsers = apps.filter((a) => a.category === "browser");
  const editors = apps.filter((a) => a.category === "editor");
  const customApps = apps.filter((a) => a.is_custom);
  const detectedNonBrowserApps = apps.filter((a) => !a.is_custom && a.category !== "browser");

  return (
    <section className="rounded-2xl border border-border bg-surface p-5 space-y-5">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="flex items-center gap-2 text-sm font-medium text-text">
            <AppWindow className="h-4 w-4 text-accent" /> OS File System, Browser &amp; App
            Integrations
          </h2>
          <p className="text-xs text-muted">
            Control local files, launch any website, connect Spotify, and open code editors or desktop
            apps.
          </p>
        </div>
        <button
          type="button"
          onClick={() => void loadAll()}
          className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
        >
          <RefreshCw className="h-3.5 w-3.5" /> Refresh
        </button>
      </div>

      {error && (
        <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-3 text-xs text-red-200">
          {error}
        </div>
      )}
      {notice && (
        <div className="rounded-xl border border-emerald-500/30 bg-emerald-500/10 p-3 text-xs text-emerald-200">
          {notice}
        </div>
      )}

      {/* 1. OS File System Access */}
      <div className="border-t border-border pt-4 text-xs">
        <label className="flex items-center justify-between gap-4">
          <div>
            <div className="flex items-center gap-1.5 font-medium text-text">
              <FolderOpen className="h-3.5 w-3.5 text-accent" /> Full OS File System Access
            </div>
            <div className="mt-0.5 text-muted">
              Lets Igris browse, search, read, create, move, copy, and open files anywhere on your
              computer (deleting paths always requires explicit approval, and system/home roots are
              protected).
            </div>
          </div>
          <input
            type="checkbox"
            checked={settings.os_fs_access_enabled}
            onChange={(e) => void updateSettings({ os_fs_access_enabled: e.target.checked })}
            className="h-4 w-4 shrink-0 accent-[#7C9CFF]"
          />
        </label>
      </div>

      {/* 2. Browser Control */}
      <div className="space-y-3 border-t border-border pt-4 text-xs">
        <div className="flex items-center gap-1.5 font-medium text-text">
          <Globe className="h-3.5 w-3.5 text-accent" /> Browser Control
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div>
            <label className="mb-1 block text-muted" htmlFor="preferred-browser-select">
              Preferred browser
            </label>
            <DarkSelect
              id="preferred-browser-select"
              ariaLabel="Preferred browser"
              value={settings.preferred_browser}
              onChange={(val) => void updateSettings({ preferred_browser: val })}
              options={[
                { value: "default", label: "System default browser" },
                ...browsers.map((b) => ({ value: b.id, label: b.name })),
              ]}
            />
          </div>
          <div>
            <label className="mb-1 block text-muted" htmlFor="test-browser-url">
              Quick open website
            </label>
            <div className="flex gap-2">
              <input
                id="test-browser-url"
                type="text"
                value={testUrl}
                onChange={(e) => setTestUrl(e.target.value)}
                placeholder="youtube, github.com, https://..."
                className="flex-1 rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
              />
              <button
                type="button"
                onClick={() => void handleOpenTestUrl()}
                className="inline-flex items-center gap-1 rounded-xl border border-border px-3 py-2 text-text hover:bg-surface-2"
              >
                <ExternalLink className="h-3.5 w-3.5" /> Open
              </button>
            </div>
          </div>
        </div>
      </div>

      {/* 3. Spotify Integration */}
      <div className="space-y-3 border-t border-border pt-4 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Music className="h-3.5 w-3.5 text-emerald-400" />
            <span className="font-medium text-text">Spotify Desktop App</span>
            {spotify?.app_running ? (
              <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10px] text-emerald-300">
                {spotify.is_playing ? "Playing" : "Running"}
              </span>
            ) : spotify?.app_installed ? (
              <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-text">
                Installed · Not running
              </span>
            ) : (
              <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-muted">
                Not detected (add custom path below if installed elsewhere)
              </span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              onClick={() => void handleSpotifyAction("open")}
              className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
            >
              <ExternalLink className="h-3 w-3" /> Open Spotify
            </button>
            <button
              type="button"
              onClick={() => void handleSpotifyAction("previous")}
              className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
            >
              <SkipBack className="h-3 w-3" /> Previous
            </button>
            <button
              type="button"
              onClick={() => void handleSpotifyAction("toggle")}
              className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
            >
              <Play className="h-3 w-3" /> Play / Pause
            </button>
            <button
              type="button"
              onClick={() => void handleSpotifyAction("next")}
              className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
            >
              <SkipForward className="h-3 w-3" /> Next
            </button>
          </div>
        </div>

        {spotify?.executable && (
          <div className="truncate text-[10px] text-muted">Detected app: {spotify.executable}</div>
        )}

        {spotify?.track && (
          <div className="rounded-xl border border-border bg-surface-2 px-3 py-2 text-[11px] text-muted">
            {spotify.is_playing ? "Playing" : "Paused"}:{" "}
            <span className="font-medium text-text">{spotify.track}</span>
            {spotify.artist ? ` — ${spotify.artist}` : ""}
            {spotify.album ? ` (${spotify.album})` : ""}
            {typeof spotify.volume === "number" ? ` · Vol ${spotify.volume}%` : ""}
          </div>
        )}

        <form
          onSubmit={(e) => void handleSpotifyPlayQuery(e)}
          className="space-y-2 rounded-xl border border-border bg-surface-2/60 p-3"
        >
          <div className="text-[11px] text-muted">
            Igris controls your installed Spotify desktop app directly — no developer account or
            Client ID needed. Enter a song/artist search,{" "}
            <code className="rounded bg-bg px-1 py-0.5 text-[10px] text-text">spotify:</code> URI,
            or{" "}
            <code className="rounded bg-bg px-1 py-0.5 text-[10px] text-text">open.spotify.com</code>{" "}
            link:
          </div>
          <div className="flex flex-wrap gap-2">
            <input
              type="text"
              value={spotifyQuery}
              onChange={(e) => setSpotifyQuery(e.target.value)}
              placeholder="e.g. Blinding Lights The Weeknd, or https://open.spotify.com/track/..."
              className="flex-1 min-w-[220px] rounded-xl border border-border bg-bg px-3 py-1.5 text-text"
            />
            <button
              type="submit"
              disabled={!spotifyQuery.trim()}
              className="inline-flex items-center gap-1 rounded-xl bg-accent px-3 py-1.5 font-medium text-bg hover:opacity-90 disabled:opacity-50"
            >
              <Play className="h-3.5 w-3.5" /> Play / Search in App
            </button>
          </div>
        </form>
      </div>

      {/* 4. Code Editors & Third-Party Apps */}
      <div className="space-y-3 border-t border-border pt-4 text-xs">
        <div className="flex items-center gap-1.5 font-medium text-text">
          <Code2 className="h-3.5 w-3.5 text-accent" /> Code Editors &amp; Third-Party Apps
        </div>

        <div className="max-w-sm">
          <label className="mb-1 block text-muted" htmlFor="default-editor-select">
            Default code editor
          </label>
          <DarkSelect
            id="default-editor-select"
            ariaLabel="Default code editor"
            value={settings.default_code_editor}
            onChange={(val) => void updateSettings({ default_code_editor: val })}
            options={[
              { value: "auto", label: "Auto-detect first installed editor" },
              ...editors.map((ed) => ({ value: ed.id, label: ed.name })),
            ]}
          />
        </div>

        {detectedNonBrowserApps.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[11px] text-muted">Auto-detected editors &amp; apps</div>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {detectedNonBrowserApps.map((app) => (
                <div
                  key={app.id}
                  className="flex items-center justify-between gap-2 rounded-xl border border-border bg-surface-2 px-3 py-2"
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5">
                      <span className="truncate font-medium text-text">{app.name}</span>
                      <span className="rounded bg-bg px-1.5 py-0.5 text-[10px] text-muted">
                        {app.category}
                      </span>
                    </div>
                    <div className="truncate text-[10px] text-muted">{app.executable}</div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleLaunchApp(app.id)}
                    className="shrink-0 rounded-lg border border-border px-2 py-1 text-[11px] text-text hover:bg-bg"
                  >
                    Launch
                  </button>
                </div>
              ))}
            </div>
          </div>
        )}

        {customApps.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[11px] text-muted">Custom connected apps</div>
            <div className="space-y-2">
              {customApps.map((app) => (
                <div
                  key={app.id}
                  className="flex items-center justify-between gap-2 rounded-xl border border-border bg-surface-2 px-3 py-2"
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5">
                      <span className="font-medium text-text">{app.name}</span>
                      <span className="rounded bg-accent/15 px-1.5 py-0.5 text-[10px] text-accent">
                        {app.category}
                      </span>
                    </div>
                    <div className="truncate text-[10px] text-muted">
                      {app.executable}
                      {app.default_args.length > 0 ? ` ${app.default_args.join(" ")}` : ""}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => void handleLaunchApp(app.id)}
                      className="rounded-lg border border-border px-2 py-1 text-[11px] text-text hover:bg-bg"
                    >
                      Launch
                    </button>
                    <button
                      type="button"
                      aria-label={`Remove ${app.name}`}
                      onClick={() => void handleDeleteCustomApp(app.id)}
                      className="rounded p-1 text-muted hover:text-red-300"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        <form
          onSubmit={(e) => void handleAddCustomApp(e)}
          className="space-y-2.5 rounded-xl border border-border bg-surface-2/60 p-3"
        >
          <div className="text-[11px] font-medium text-text">Connect custom app or code editor</div>
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
            <input
              type="text"
              value={newAppName}
              onChange={(e) => setNewAppName(e.target.value)}
              placeholder="Name (e.g. Neovide)"
              className="rounded-xl border border-border bg-bg px-3 py-1.5 text-text"
            />
            <DarkSelect
              ariaLabel="Custom app category"
              value={newAppCategory}
              onChange={(v) =>
                setNewAppCategory(v as "editor" | "browser" | "media" | "app")
              }
              options={[
                { value: "editor", label: "Code Editor" },
                { value: "app", label: "Desktop App" },
                { value: "media", label: "Media App" },
                { value: "browser", label: "Browser" },
              ]}
            />
            <input
              type="text"
              value={newAppExe}
              onChange={(e) => setNewAppExe(e.target.value)}
              placeholder="Command or full path"
              className="rounded-xl border border-border bg-bg px-3 py-1.5 text-text"
            />
          </div>
          <div className="flex gap-2">
            <input
              type="text"
              value={newAppArgs}
              onChange={(e) => setNewAppArgs(e.target.value)}
              placeholder="Optional default CLI args (space-separated)"
              className="flex-1 rounded-xl border border-border bg-bg px-3 py-1.5 text-text"
            />
            <button
              type="submit"
              disabled={!newAppName.trim() || !newAppExe.trim()}
              className="inline-flex items-center gap-1 rounded-xl bg-accent px-3 py-1.5 font-medium text-bg hover:opacity-90 disabled:opacity-50"
            >
              <Plus className="h-3.5 w-3.5" /> Add App
            </button>
          </div>
        </form>
      </div>
    </section>
  );
}
