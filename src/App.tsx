import { useEffect, useState } from "react";
import { Sidebar } from "./components/Sidebar";
import { SetupWizard } from "./features/setup/SetupWizard";
import { SettingsView } from "./features/settings/SettingsView";
import { api, normalizeError } from "./lib/api";
import { useAppStore, type NavSection } from "./lib/store";
import type { AppInfo } from "./bindings/AppInfo";

const SHORTCUT_MAP: Record<string, NavSection> = {
  "1": "chat",
  "2": "calendar",
  "3": "mail",
  "4": "projects",
  "5": "settings",
};

function SectionPlaceholder({ title, description }: { title: string; description: string }) {
  return (
    <div className="flex h-full flex-col items-center justify-center p-8 text-center">
      <div className="max-w-md rounded-2xl border border-border bg-surface p-8">
        <h1 className="text-lg font-medium text-text">{title}</h1>
        <p className="mt-2 text-sm text-muted">{description}</p>
      </div>
    </div>
  );
}

export function App() {
  const { activeSection, setActiveSection, appInfo, setAppInfo, dbError, setDbError } =
    useAppStore();
  const [loading, setLoading] = useState(true);
  const [resetting, setResetting] = useState(false);

  const loadInfo = async () => {
    setLoading(true);
    try {
      const info: AppInfo = await api.getAppInfo();
      setAppInfo(info);
      setDbError(null);
    } catch (err) {
      setDbError(normalizeError(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadInfo();
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && SHORTCUT_MAP[e.key]) {
        e.preventDefault();
        setActiveSection(SHORTCUT_MAP[e.key]);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [setActiveSection]);

  const handleResetDb = async () => {
    setResetting(true);
    try {
      await api.resetLocalDatabase();
      await loadInfo();
    } catch (err) {
      setDbError(normalizeError(err));
    } finally {
      setResetting(false);
    }
  };

  if (dbError?.kind === "DbKeyMismatch") {
    return (
      <main className="flex h-full items-center justify-center bg-bg p-6">
        <div className="w-full max-w-md rounded-2xl border border-border bg-surface p-6">
          <h1 className="text-base font-medium text-text">Database Key Mismatch</h1>
          <p className="mt-2 text-sm text-muted">{dbError.message}</p>
          <p className="mt-2 text-xs text-muted">
            Resetting local data moves the unreadable database to a <code>.bak</code> file and
            generates a fresh encryption key.
          </p>
          <button
            type="button"
            disabled={resetting}
            onClick={() => void handleResetDb()}
            className="mt-5 rounded-xl bg-accent px-4 py-2 text-sm font-medium text-bg transition-opacity hover:opacity-90 disabled:opacity-50"
          >
            {resetting ? "Resetting..." : "Reset local data"}
          </button>
        </div>
      </main>
    );
  }

  if (loading && !appInfo) {
    return (
      <main className="flex h-full items-center justify-center bg-bg text-sm text-muted">
        Starting Nova...
      </main>
    );
  }

  if (appInfo && !appInfo.setup_complete) {
    return <SetupWizard platform={appInfo.platform} onComplete={loadInfo} />;
  }

  return (
    <div className="flex h-full w-full overflow-hidden bg-bg text-text">
      <Sidebar active={activeSection} onSelect={setActiveSection} />

      <main className="flex-1 overflow-hidden">
        {activeSection === "chat" && (
          <SectionPlaceholder
            title="Chat"
            description="Local AI workspace powered by Ollama. Coming in Milestone 3."
          />
        )}
        {activeSection === "calendar" && (
          <SectionPlaceholder
            title="Calendar"
            description="Private local calendar with reminders and ICS/Windows sync."
          />
        )}
        {activeSection === "mail" && (
          <SectionPlaceholder
            title="Mail"
            description="Local IMAP/SMTP client with prompt-injection safe AI tools."
          />
        )}
        {activeSection === "projects" && (
          <SectionPlaceholder
            title="Projects"
            description="Sandboxed web project builder and live preview."
          />
        )}
        {activeSection === "settings" && appInfo && (
          <SettingsView appInfo={appInfo} onRefreshAppInfo={loadInfo} />
        )}
      </main>
    </div>
  );
}

export default App;
