import { useEffect, useState } from "react";
import { disable, enable, isEnabled } from "@tauri-apps/plugin-autostart";
import { Trash2 } from "lucide-react";
import { api, isTauriRuntime, normalizeError } from "../../lib/api";
import { ModelsSettings } from "./ModelsSettings";
import { VoiceSettings } from "./VoiceSettings";
import { IntegrationsSettings } from "./IntegrationsSettings";
import type { AppInfo } from "../../bindings/AppInfo";
import type { MemoryItem } from "../../bindings/MemoryItem";

interface SettingsViewProps {
  appInfo: AppInfo;
  onRefreshAppInfo: () => Promise<void>;
}

export function SettingsView({ appInfo, onRefreshAppInfo }: SettingsViewProps) {
  const [autoApproveLow, setAutoApproveLow] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [autostartErr, setAutostartErr] = useState<string | null>(null);
  const [memories, setMemories] = useState<MemoryItem[]>([]);

  const loadSettings = async () => {
    const [autoVal, mems] = await Promise.all([
      api.getSetting<boolean>("auto_approve_low_risk"),
      api.listMemories(),
    ]);
    setAutoApproveLow(Boolean(autoVal));
    setMemories(mems);

    if (isTauriRuntime()) {
      try {
        setAutostart(await isEnabled());
      } catch {
        // Ignore on unsupported sessions
      }
    }
  };

  useEffect(() => {
    void loadSettings();
  }, []);

  const toggleAutoApprove = async (next: boolean) => {
    setAutoApproveLow(next);
    await api.setSetting("auto_approve_low_risk", next);
  };

  const toggleAutostart = async (next: boolean) => {
    setAutostartErr(null);
    try {
      if (next) {
        await enable();
      } else {
        await disable();
      }
      setAutostart(next);
    } catch (err) {
      setAutostartErr(normalizeError(err).message);
    }
  };

  const handleDeleteMemory = async (id: string) => {
    await api.deleteMemory(id);
    setMemories((prev) => prev.filter((m) => m.id !== id));
  };

  const handleClearMemories = async () => {
    await api.clearMemories();
    setMemories([]);
  };

  return (
    <div className="h-full overflow-y-auto p-8">
      <div className="mx-auto max-w-2xl space-y-6">
        <h1 className="text-lg font-medium text-text">Settings</h1>

        <ModelsSettings
          activeModel={appInfo.active_model}
          onActiveChanged={onRefreshAppInfo}
        />

        <VoiceSettings />

        <IntegrationsSettings />

        <section className="rounded-2xl border border-border bg-surface p-5 space-y-4">
          <h2 className="text-sm font-medium text-text">Behavior &amp; Safety</h2>

          <label className="flex items-center justify-between gap-4 text-xs">
            <div>
              <div className="text-text">Launch Igris on startup (minimized to tray)</div>
              <div className="mt-0.5 text-muted">
                Starts Igris in the background so calendar reminders and quick chat stay ready.
              </div>
              {autostartErr && <div className="mt-1 text-red-300">{autostartErr}</div>}
            </div>
            <input
              type="checkbox"
              checked={autostart}
              onChange={(e) => void toggleAutostart(e.target.checked)}
              className="h-4 w-4 accent-[#7C9CFF]"
            />
          </label>

          <label className="flex items-center justify-between gap-4 border-t border-border pt-4 text-xs">
            <div>
              <div className="text-text">Auto-approve low-risk actions</div>
              <div className="mt-0.5 text-muted">
                Allows notes, memories, and non-destructive calendar edits without prompting
                (unless untrusted email data was read in the same turn). Sending mail and file
                writes always require approval.
              </div>
            </div>
            <input
              type="checkbox"
              checked={autoApproveLow}
              onChange={(e) => void toggleAutoApprove(e.target.checked)}
              className="h-4 w-4 accent-[#7C9CFF]"
            />
          </label>
        </section>

        <section className="rounded-2xl border border-border bg-surface p-5 space-y-3">
          <div className="flex items-center justify-between">
            <div>
              <h2 className="text-sm font-medium text-text">Long-Term Memory</h2>
              <p className="text-xs text-muted">
                Facts saved locally and retrieved into relevant prompts.
              </p>
            </div>
            {memories.length > 0 && (
              <button
                type="button"
                onClick={() => void handleClearMemories()}
                className="rounded-xl border border-border px-3 py-1.5 text-xs text-red-300 hover:bg-red-500/10"
              >
                Clear all
              </button>
            )}
          </div>

          {memories.length === 0 ? (
            <p className="text-xs text-muted">No stored memories yet.</p>
          ) : (
            <div className="space-y-2">
              {memories.map((m) => (
                <div
                  key={m.id}
                  className="flex items-start justify-between gap-3 rounded-xl border border-border bg-surface-2 px-3.5 py-2.5 text-xs"
                >
                  <div>
                    <span className="mr-2 rounded bg-accent/15 px-1.5 py-0.5 text-[10px] text-accent">
                      {m.category}
                    </span>
                    <span className="text-text">{m.content}</span>
                  </div>
                  <button
                    type="button"
                    aria-label={`Delete memory ${m.id}`}
                    onClick={() => void handleDeleteMemory(m.id)}
                    className="rounded p-1 text-muted hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </section>

        <section className="rounded-2xl border border-border bg-surface p-5 text-xs space-y-2.5">
          <h2 className="text-sm font-medium text-text">System &amp; Storage</h2>
          <div className="flex justify-between">
            <span className="text-muted">Version</span>
            <span>{appInfo.version}</span>
          </div>
          <div className="flex justify-between">
            <span className="text-muted">Platform</span>
            <span>{appInfo.platform}</span>
          </div>
          <div className="flex justify-between gap-4">
            <span className="text-muted shrink-0">Encrypted SQLite</span>
            <span className="truncate text-right text-muted">{appInfo.db_path}</span>
          </div>
          <div className="flex justify-between gap-4">
            <span className="text-muted shrink-0">Log Directory</span>
            <span className="truncate text-right text-muted">{appInfo.log_dir}</span>
          </div>
        </section>
      </div>
    </div>
  );
}
