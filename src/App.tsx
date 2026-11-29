import { useEffect, useState } from "react";
import { Sidebar } from "./components/Sidebar";
import { OllamaBanner } from "./components/OllamaBanner";
import { VoiceBar } from "./components/VoiceBar";
import { SetupWizard } from "./features/setup/SetupWizard";
import { ChatView } from "./features/chat/ChatView";
import { CalendarView } from "./features/calendar/CalendarView";
import { MailView } from "./features/mail/MailView";
import { ProjectsView } from "./features/projects/ProjectsView";
import { SettingsView } from "./features/settings/SettingsView";
import { api, normalizeError } from "./lib/api";
import { events } from "./lib/events";
import { useAppStore, type NavSection } from "./lib/store";
import type { AppInfo } from "./bindings/AppInfo";
import type { VoiceState } from "./bindings/VoiceState";

const SHORTCUT_MAP: Record<string, NavSection> = {
  "1": "chat",
  "2": "calendar",
  "3": "mail",
  "4": "projects",
  "5": "settings",
};

export function App() {
  const {
    activeSection,
    setActiveSection,
    appInfo,
    setAppInfo,
    dbError,
    setDbError,
    setPendingVoiceCommand,
  } = useAppStore();
  const [loading, setLoading] = useState(true);
  const [resetting, setResetting] = useState(false);

  const [ollamaRunning, setOllamaRunning] = useState(true);
  const [startingOllama, setStartingOllama] = useState(false);
  const [ollamaError, setOllamaError] = useState<string | null>(null);

  const [voiceState, setVoiceState] = useState<VoiceState>("Disabled");
  const [wakeWord, setWakeWord] = useState("hey igris");
  const [voiceTranscript, setVoiceTranscript] = useState<string | null>(null);
  const [voiceMessage, setVoiceMessage] = useState<string | null>(null);
  const [ttsInstallLabel, setTtsInstallLabel] = useState<string | null>(null);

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

  const pollOllama = async () => {
    try {
      const status = await api.checkOllamaStatus();
      setOllamaRunning(status.server_running);
      if (status.server_running) setOllamaError(null);
    } catch {
      setOllamaRunning(false);
    }
  };

  useEffect(() => {
    void loadInfo();
  }, []);

  useEffect(() => {
    if (!appInfo?.setup_complete) return;
    void pollOllama();
    const timer = setInterval(() => {
      void pollOllama();
    }, 10_000);

    void api
      .getVoiceState()
      .then(setVoiceState)
      .catch(() => {});
    void api
      .getVoiceConfig()
      .then((cfg) => setWakeWord(cfg.wake_word))
      .catch(() => {});

    let unlistenVoice: (() => void) | undefined;
    let unlistenVoiceCmd: (() => void) | undefined;
    let unlistenTts: (() => void) | undefined;
    void events
      .onVoiceEvent((ev) => {
        setVoiceState(ev.state);
        if (ev.transcript) setVoiceTranscript(ev.transcript);
        if (ev.message !== undefined) setVoiceMessage(ev.message);
        if (
          ev.kind === "wake_word_detected" ||
          ev.kind === "barge_in_stop" ||
          ev.kind === "command_transcribed"
        ) {
          setActiveSection("chat");
        }
      })
      .then((fn) => {
        unlistenVoice = fn;
      });
    void events
      .onTtsProgress((ev) => {
        if (ev.status === "ready" || ev.status === "cancelled" || ev.status === "error") {
          setTtsInstallLabel(null);
        } else if (ev.total_bytes && ev.total_bytes > 0) {
          const pct = Math.min(99, Math.round((ev.downloaded_bytes / ev.total_bytes) * 100));
          setTtsInstallLabel(`Installing natural male voice... ${pct}%`);
        } else {
          setTtsInstallLabel(`Installing natural male voice... (${ev.status})`);
        }
      })
      .then((fn) => {
        unlistenTts = fn;
      });
    void events
      .onVoiceCommand((ev) => {
        setActiveSection("chat");
        setPendingVoiceCommand({
          conversation_id: ev.conversation_id,
          transcript: ev.transcript,
          seq: Date.now(),
        });
      })
      .then((fn) => {
        unlistenVoiceCmd = fn;
      });

    return () => {
      clearInterval(timer);
      unlistenVoice?.();
      unlistenVoiceCmd?.();
      unlistenTts?.();
    };
  }, [appInfo?.setup_complete, setActiveSection, setPendingVoiceCommand]);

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

  const handleStartOllama = async () => {
    setStartingOllama(true);
    setOllamaError(null);
    try {
      const s = await api.startOllama();
      setOllamaRunning(s.server_running);
    } catch (err) {
      setOllamaError(normalizeError(err).message);
    } finally {
      setStartingOllama(false);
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
        Starting Igris...
      </main>
    );
  }

  if (appInfo && !appInfo.setup_complete) {
    return <SetupWizard platform={appInfo.platform} onComplete={loadInfo} />;
  }

  return (
    <div className="flex h-full w-full overflow-hidden bg-bg text-text">
      <Sidebar active={activeSection} onSelect={setActiveSection} />

      <div className="flex flex-1 flex-col overflow-hidden">
        <OllamaBanner
          running={ollamaRunning}
          starting={startingOllama}
          error={ollamaError}
          onStart={() => void handleStartOllama()}
        />
        <VoiceBar
          state={voiceState}
          wakeWord={wakeWord}
          lastTranscript={voiceTranscript}
          message={voiceMessage}
          ttsInstallLabel={ttsInstallLabel}
          onStopListening={() => void api.stopVoiceListening()}
          onStopSpeaking={() => void api.stopSpeaking()}
          onToggleWake={() => void api.toggleWakeWord(false)}
          onOpenVoiceSettings={() => setActiveSection("settings")}
        />

        <main className="flex-1 overflow-hidden">
          {activeSection === "chat" && (
            <ChatView
              activeModel={appInfo?.active_model ?? null}
              voiceState={voiceState}
              onOpenVoiceSettings={() => setActiveSection("settings")}
              onModelChanged={loadInfo}
            />
          )}
          {activeSection === "calendar" && <CalendarView />}
          {activeSection === "mail" && <MailView />}
          {activeSection === "projects" && <ProjectsView />}
          {activeSection === "settings" && appInfo && (
            <SettingsView appInfo={appInfo} onRefreshAppInfo={loadInfo} />
          )}
        </main>
      </div>
    </div>
  );
}

export default App;
