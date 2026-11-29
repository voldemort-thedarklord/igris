import { useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Download,
  HardDrive,
  RefreshCw,
  Sparkles,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events } from "../../lib/events";
import { formatBytes } from "../../lib/format";
import { ProgressBar } from "../../components/ProgressBar";
import type { OllamaStatus } from "../../bindings/OllamaStatus";
import type { HardwareInfo } from "../../bindings/HardwareInfo";
import type { ModelRecommendation } from "../../bindings/ModelRecommendation";
import type { CatalogModel } from "../../bindings/CatalogModel";
import type { InstalledModel } from "../../bindings/InstalledModel";
import type { DiskCheckResult } from "../../bindings/DiskCheckResult";
import type { WhisperModelInfo } from "../../bindings/WhisperModelInfo";
import type { TtsVoiceInfo } from "../../bindings/TtsVoiceInfo";

type WizardStep = "welcome" | "ollama" | "hardware" | "model" | "pull" | "done";
type PullStage = "ollama" | "whisper" | "tts";

interface SetupWizardProps {
  platform: string;
  onComplete: () => Promise<void>;
}

export function SetupWizard({ platform, onComplete }: SetupWizardProps) {
  const [step, setStep] = useState<WizardStep>("welcome");
  const [status, setStatus] = useState<OllamaStatus | null>(null);
  const [hw, setHw] = useState<HardwareInfo | null>(null);
  const [rec, setRec] = useState<ModelRecommendation | null>(null);
  const [catalog, setCatalog] = useState<CatalogModel[]>([]);
  const [installed, setInstalled] = useState<InstalledModel[]>([]);
  const [selectedModel, setSelectedModel] = useState("");
  const [customTag, setCustomTag] = useState("");
  const [diskCheck, setDiskCheck] = useState<DiskCheckResult | null>(null);

  const [whisperModels, setWhisperModels] = useState<WhisperModelInfo[]>([]);
  const [recommendedWhisper, setRecommendedWhisper] = useState("base.en");
  const [selectedWhisper, setSelectedWhisper] = useState("base.en");
  const [ttsVoices, setTtsVoices] = useState<TtsVoiceInfo[]>([]);
  const [selectedTtsVoice, setSelectedTtsVoice] = useState("en_US-ryan-medium");
  const [enableWakeWord, setEnableWakeWord] = useState(true);
  const [enableAutostart, setEnableAutostart] = useState(true);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [installMsg, setInstallMsg] = useState("");
  const [installPct, setInstallPct] = useState<number | null>(null);
  const [pullStage, setPullStage] = useState<PullStage>("ollama");
  const [ollamaDone, setOllamaDone] = useState(false);
  const [setupSaved, setSetupSaved] = useState(false);
  const [pullMsg, setPullMsg] = useState("");
  const [pullPct, setPullPct] = useState<number | null>(null);

  const activeTag = (customTag.trim() || selectedModel).trim();

  useEffect(() => {
    let unlistenInstall: (() => void) | undefined;
    let unlistenPull: (() => void) | undefined;
    let unlistenWhisper: (() => void) | undefined;
    let unlistenTts: (() => void) | undefined;

    void events
      .onInstallProgress((ev) => {
        setInstallMsg(ev.message);
        if (ev.downloaded_bytes !== null && ev.total_bytes) {
          setInstallPct((ev.downloaded_bytes / ev.total_bytes) * 100);
        } else {
          setInstallPct(null);
        }
      })
      .then((fn) => {
        unlistenInstall = fn;
      });

    void events
      .onPullProgress((ev) => {
        setPullMsg(ev.status);
        if (ev.completed !== null && ev.total && ev.total > 0) {
          setPullPct((ev.completed / ev.total) * 100);
        } else {
          setPullPct(null);
        }
      })
      .then((fn) => {
        unlistenPull = fn;
      });

    void events
      .onVoiceModelProgress((ev) => {
        setPullMsg(`Whisper (${ev.model_id}): ${ev.status}`);
        if (ev.total_bytes && ev.total_bytes > 0) {
          setPullPct((ev.downloaded_bytes / ev.total_bytes) * 100);
        } else {
          setPullPct(null);
        }
      })
      .then((fn) => {
        unlistenWhisper = fn;
      });

    void events
      .onTtsProgress((ev) => {
        setPullMsg(`Neural voice (${ev.model_id}): ${ev.status}`);
        if (ev.total_bytes && ev.total_bytes > 0) {
          setPullPct((ev.downloaded_bytes / ev.total_bytes) * 100);
        } else {
          setPullPct(null);
        }
      })
      .then((fn) => {
        unlistenTts = fn;
      });

    return () => {
      unlistenInstall?.();
      unlistenPull?.();
      unlistenWhisper?.();
      unlistenTts?.();
    };
  }, []);

  const refreshOllama = async () => {
    setBusy(true);
    setError(null);
    try {
      const s = await api.checkOllamaStatus();
      setStatus(s);
      if (s.cli_installed && !s.server_running) {
        const started = await api.startOllama();
        setStatus(started);
      }
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const handleInstallOllama = async () => {
    setBusy(true);
    setError(null);
    setInstallPct(null);
    setInstallMsg("Preparing download...");
    try {
      const s = await api.installOllama();
      setStatus(s);
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const loadHardwareAndModels = async () => {
    setBusy(true);
    setError(null);
    try {
      const [h, r, cat, inst, bestWhisper, wModels, tVoices] = await Promise.all([
        api.getHardwareInfo(),
        api.getModelRecommendation(),
        api.getModelCatalog(),
        api.listInstalledModels().catch(() => [] as InstalledModel[]),
        api.getRecommendedWhisperModel().catch(() => "base.en"),
        api.listWhisperModels().catch(() => [] as WhisperModelInfo[]),
        api.listTtsVoices().catch(() => [] as TtsVoiceInfo[]),
      ]);
      setHw(h);
      setRec(r);
      setCatalog(cat);
      setInstalled(inst);
      setSelectedModel(r.model.tag);
      setRecommendedWhisper(bestWhisper);
      setSelectedWhisper(bestWhisper);
      setWhisperModels(wModels);
      setTtsVoices(tVoices);
      setStep("hardware");
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (step !== "model" || !activeTag) return;
    let cancelled = false;
    void api.checkDiskForModel(activeTag).then((res) => {
      if (!cancelled) setDiskCheck(res);
    });
    return () => {
      cancelled = true;
    };
  }, [step, activeTag]);

  const isAlreadyInstalled = (tag: string) =>
    installed.some((m) => m.name === tag || m.name === `${tag}:latest`);

  const isWhisperInstalled = (id: string) =>
    whisperModels.some((m) => m.id === id && m.installed);

  const isVoiceInstalled = (id: string) =>
    ttsVoices.some((v) => v.id === id && v.installed);

  const persistCompletion = async () => {
    await api.completeSetup({
      activeModel: activeTag,
      whisperModel: selectedWhisper,
      ttsVoice: selectedTtsVoice,
      enableWakeWord,
      enableAutostart,
    });
    setSetupSaved(true);
  };

  const handlePullOrContinue = async () => {
    if (!activeTag) return;
    const needOllama = !isAlreadyInstalled(activeTag);
    const needWhisper = !isWhisperInstalled(selectedWhisper);
    const needTts = !isVoiceInstalled(selectedTtsVoice);

    setBusy(true);
    setError(null);

    if (!needOllama && !needWhisper && !needTts) {
      try {
        await persistCompletion();
        setStep("done");
      } catch (err) {
        setError(normalizeError(err).message);
      } finally {
        setBusy(false);
      }
      return;
    }

    setStep("pull");
    try {
      if (needOllama) {
        setPullStage("ollama");
        setPullPct(null);
        setPullMsg(`Pulling Ollama model ${activeTag}...`);
        await api.pullModel(activeTag);
        const inst = await api.listInstalledModels().catch(() => [] as InstalledModel[]);
        setInstalled(inst);
      }
      setOllamaDone(true);

      if (!isWhisperInstalled(selectedWhisper)) {
        setPullStage("whisper");
        setPullPct(null);
        setPullMsg(`Downloading Whisper ${selectedWhisper} for wake word & speech...`);
        await api.downloadWhisperModel(selectedWhisper);
        const wMods = await api.listWhisperModels().catch(() => [] as WhisperModelInfo[]);
        setWhisperModels(wMods);
      }

      if (!isVoiceInstalled(selectedTtsVoice)) {
        setPullStage("tts");
        setPullPct(null);
        setPullMsg(`Downloading natural male voice (${selectedTtsVoice})...`);
        await api.downloadTtsVoice(selectedTtsVoice);
        const tVs = await api.listTtsVoices().catch(() => [] as TtsVoiceInfo[]);
        setTtsVoices(tVs);
      }

      await persistCompletion();
      setStep("done");
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const handleCancelActiveDownload = () => {
    if (pullStage === "ollama") {
      void api.cancelPull();
    } else if (pullStage === "whisper") {
      void api.cancelWhisperDownload();
    } else {
      void api.cancelTtsDownload();
    }
    setStep("model");
  };

  const handleFinish = async () => {
    setBusy(true);
    setError(null);
    try {
      if (!setupSaved) {
        await persistCompletion();
      }
      await onComplete();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex h-full w-full items-center justify-center bg-bg p-6">
      <div className="w-full max-w-xl rounded-2xl border border-border bg-surface p-8 shadow-2xl">
        <div className="mb-6 flex items-center gap-3">
          <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-accent/15 text-accent">
            <Sparkles className="h-5 w-5" />
          </div>
          <div>
            <h1 className="text-lg font-semibold text-text">Welcome to Igris</h1>
            <p className="text-xs text-muted">Private, local-only AI desktop setup</p>
          </div>
        </div>

        {error && (
          <div className="mb-5 flex items-start gap-2.5 rounded-xl border border-red-500/30 bg-red-500/10 p-3.5 text-xs text-red-200">
            <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-red-400" />
            <div className="flex-1">{error}</div>
          </div>
        )}

        {step === "welcome" && (
          <div className="space-y-5">
            <p className="text-sm leading-relaxed text-muted">
              Igris runs completely on your device using Ollama, an encrypted local database, and OS
              credential storage. No prompts, calendar events, emails, or project files leave your
              machine unless you explicitly connect your own mail server.
            </p>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => {
                  setStep("ollama");
                  void refreshOllama();
                }}
                className="rounded-xl bg-accent px-5 py-2.5 text-sm font-medium text-bg transition-opacity hover:opacity-90"
              >
                Get started
              </button>
            </div>
          </div>
        )}

        {step === "ollama" && (
          <div className="space-y-5">
            <div>
              <h2 className="text-sm font-medium text-text">1. Local AI Engine (Ollama)</h2>
              <p className="mt-1 text-xs text-muted">
                Checking for the Ollama CLI and local server at <code>127.0.0.1:11434</code>.
              </p>
            </div>

            {status && (
              <div className="space-y-2 rounded-xl border border-border bg-surface-2 p-4 text-xs">
                <div className="flex justify-between">
                  <span className="text-muted">Ollama CLI</span>
                  <span>
                    {status.cli_installed ? status.cli_version ?? "Installed" : "Not found"}
                  </span>
                </div>
                <div className="flex justify-between">
                  <span className="text-muted">Local server</span>
                  <span className={status.server_running ? "text-emerald-400" : "text-amber-300"}>
                    {status.server_running
                      ? `Running (v${status.server_version ?? "?"})`
                      : "Not responding"}
                  </span>
                </div>
              </div>
            )}

            {busy && installMsg && <ProgressBar value={installPct} label={installMsg} />}

            {status && !status.cli_installed && platform === "windows" && (
              <div className="rounded-xl border border-border bg-bg p-4 text-xs text-muted space-y-3">
                <p>
                  Ollama was not detected. With your permission, Igris can download and silently
                  install the official Windows package from <code>ollama.com</code>.
                </p>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleInstallOllama()}
                  className="inline-flex items-center gap-2 rounded-xl bg-accent px-4 py-2 text-xs font-medium text-bg hover:opacity-90 disabled:opacity-50"
                >
                  <Download className="h-3.5 w-3.5" />
                  Download &amp; install Ollama
                </button>
              </div>
            )}

            {status && !status.cli_installed && platform !== "windows" && (
              <div className="rounded-xl border border-border bg-bg p-4 text-xs text-muted">
                Automatic installation is only enabled for Windows. Please install Ollama from{" "}
                <code>https://ollama.com</code> and click <strong>Re-check</strong>.
              </div>
            )}

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => void refreshOllama()}
                className="inline-flex items-center gap-2 rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2 disabled:opacity-50"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />
                Re-check
              </button>

              <button
                type="button"
                disabled={busy || !status?.server_running}
                onClick={() => void loadHardwareAndModels()}
                className="rounded-xl bg-accent px-5 py-2 text-xs font-medium text-bg hover:opacity-90 disabled:opacity-40"
              >
                Continue
              </button>
            </div>
          </div>
        )}

        {step === "hardware" && hw && rec && (
          <div className="space-y-5">
            <div>
              <h2 className="text-sm font-medium text-text">2. Hardware Assessment</h2>
              <p className="mt-1 text-xs text-muted">{rec.reason}</p>
            </div>

            <div className="grid grid-cols-2 gap-3 text-xs">
              <div className="rounded-xl border border-border bg-surface-2 p-3.5">
                <div className="flex items-center gap-1.5 text-muted">
                  <Cpu className="h-3.5 w-3.5" /> CPU &amp; RAM
                </div>
                <div className="mt-1.5 font-medium text-text">{hw.cpu_brand}</div>
                <div className="mt-0.5 text-muted">
                  {hw.cpu_cores} cores · {formatBytes(hw.total_ram_bytes)} RAM
                </div>
              </div>

              <div className="rounded-xl border border-border bg-surface-2 p-3.5">
                <div className="flex items-center gap-1.5 text-muted">
                  <HardDrive className="h-3.5 w-3.5" /> GPU &amp; Storage
                </div>
                <div className="mt-1.5 font-medium text-text">
                  {hw.gpu
                    ? `${hw.gpu.name}${hw.gpu.vram_mb ? ` (${Math.round(hw.gpu.vram_mb / 1024)} GB)` : ""}`
                    : "Integrated / CPU mode"}
                </div>
                <div className="mt-0.5 text-muted">
                  {formatBytes(hw.free_disk_bytes)} free
                </div>
              </div>
            </div>

            <div className="rounded-xl border border-border bg-bg p-3.5 text-xs text-muted">
              Recommended voice stack: Whisper{" "}
              <strong className="text-text">{recommendedWhisper}</strong> + Neural Male Voice{" "}
              <strong className="text-text">Ryan</strong>.
            </div>

            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setStep("model")}
                className="rounded-xl bg-accent px-5 py-2 text-xs font-medium text-bg hover:opacity-90"
              >
                Choose model
              </button>
            </div>
          </div>
        )}

        {step === "model" && rec && (
          <div className="space-y-5">
            <div>
              <h2 className="text-sm font-medium text-text">3. Select Local Model</h2>
              <p className="mt-1 text-xs text-muted">
                Recommended ({rec.tier} tier): <strong>{rec.model.tag}</strong>. All catalog models
                support tool calling.
              </p>
            </div>

            <div className="space-y-2.5">
              <label className="block text-xs text-muted" htmlFor="catalog-select">
                Catalog model
              </label>
              <select
                id="catalog-select"
                value={selectedModel}
                onChange={(e) => {
                  setSelectedModel(e.target.value);
                  setCustomTag("");
                }}
                className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2.5 text-xs text-text"
              >
                {catalog.map((m) => (
                  <option key={m.tag} value={m.tag}>
                    {m.label} ({m.tag}) — {formatBytes(m.approx_size_bytes)}
                    {m.tag === rec.model.tag ? " ★ Recommended" : ""}
                    {isAlreadyInstalled(m.tag) ? " ✓ Installed" : ""}
                  </option>
                ))}
              </select>

              <label className="block pt-1 text-xs text-muted" htmlFor="custom-model-input">
                Or custom Ollama tag (optional)
              </label>
              <input
                id="custom-model-input"
                type="text"
                value={customTag}
                onChange={(e) => setCustomTag(e.target.value)}
                placeholder="e.g. qwen2.5-coder:3b"
                className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-xs text-text placeholder:text-muted/60"
              />
            </div>

            <div className="space-y-3 rounded-xl border border-border bg-bg p-3.5 text-xs">
              <div className="font-medium text-text">Voice &amp; Background Defaults</div>
              <div className="grid grid-cols-2 gap-2.5">
                <div>
                  <label className="mb-1 block text-muted" htmlFor="setup-whisper-select">
                    Speech model (Whisper)
                  </label>
                  <select
                    id="setup-whisper-select"
                    value={selectedWhisper}
                    onChange={(e) => setSelectedWhisper(e.target.value)}
                    className="w-full rounded-lg border border-border bg-surface-2 px-2.5 py-2 text-text"
                  >
                    {whisperModels.map((w) => (
                      <option key={w.id} value={w.id}>
                        {w.id}
                        {w.id === recommendedWhisper ? " ★ Best" : ""}
                        {w.installed ? " ✓" : ""}
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <label className="mb-1 block text-muted" htmlFor="setup-voice-select">
                    Assistant voice
                  </label>
                  <select
                    id="setup-voice-select"
                    value={selectedTtsVoice}
                    onChange={(e) => setSelectedTtsVoice(e.target.value)}
                    className="w-full rounded-lg border border-border bg-surface-2 px-2.5 py-2 text-text"
                  >
                    {ttsVoices.map((v) => (
                      <option key={v.id} value={v.id}>
                        {v.label}
                        {v.installed ? " ✓" : ""}
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              <label className="flex items-center justify-between gap-3 pt-1">
                <span className="text-muted">Enable background wake word (&ldquo;Hey Igris&rdquo;)</span>
                <input
                  type="checkbox"
                  checked={enableWakeWord}
                  onChange={(e) => setEnableWakeWord(e.target.checked)}
                  className="h-4 w-4 accent-[#7C9CFF]"
                />
              </label>

              <label className="flex items-center justify-between gap-3">
                <span className="text-muted">Run Igris in background at startup</span>
                <input
                  type="checkbox"
                  checked={enableAutostart}
                  onChange={(e) => setEnableAutostart(e.target.checked)}
                  className="h-4 w-4 accent-[#7C9CFF]"
                />
              </label>
            </div>

            {diskCheck && !isAlreadyInstalled(activeTag) && (
              <div
                className={`rounded-xl border p-3 text-xs ${
                  diskCheck.ok
                    ? "border-border bg-bg text-muted"
                    : "border-amber-500/40 bg-amber-500/10 text-amber-200"
                }`}
              >
                Free space: {formatBytes(diskCheck.free_bytes)} · Recommended headroom:{" "}
                {formatBytes(diskCheck.required_bytes)}
                {!diskCheck.ok && " — Disk space may be tight for this model."}
              </div>
            )}

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                onClick={() => setStep("hardware")}
                className="rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2"
              >
                Back
              </button>
              <button
                type="button"
                disabled={!activeTag || busy}
                onClick={() => void handlePullOrContinue()}
                className="rounded-xl bg-accent px-5 py-2 text-xs font-medium text-bg hover:opacity-90 disabled:opacity-40"
              >
                {isAlreadyInstalled(activeTag) &&
                isWhisperInstalled(selectedWhisper) &&
                isVoiceInstalled(selectedTtsVoice)
                  ? "Finish Setup"
                  : "Download & Finish Setup"}
              </button>
            </div>
          </div>
        )}

        {step === "pull" && (
          <div className="space-y-5">
            <div>
              <h2 className="text-sm font-medium text-text">
                {pullStage === "ollama"
                  ? `1/3 Downloading ${activeTag}`
                  : pullStage === "whisper"
                  ? `2/3 Downloading Whisper (${selectedWhisper})`
                  : `3/3 Downloading Male Neural Voice (${selectedTtsVoice})`}
              </h2>
              <p className="mt-1 text-xs text-muted">
                Installing local AI, speech recognition, and neural voice assets. This runs once.
              </p>
            </div>

            <ProgressBar value={pullPct} label={pullMsg || "Starting download..."} />

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                onClick={handleCancelActiveDownload}
                className="rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2"
              >
                Cancel
              </button>
              <div className="flex items-center gap-2">
                {error && ollamaDone && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void handleFinish()}
                    className="rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2"
                  >
                    Skip voice &amp; open Igris
                  </button>
                )}
                {error && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void handlePullOrContinue()}
                    className="rounded-xl bg-accent px-4 py-2 text-xs font-medium text-bg hover:opacity-90"
                  >
                    Retry
                  </button>
                )}
              </div>
            </div>
          </div>
        )}

        {step === "done" && (
          <div className="space-y-5">
            <div className="flex items-center gap-2.5 text-emerald-400">
              <CheckCircle2 className="h-5 w-5" />
              <h2 className="text-sm font-medium">Igris is ready</h2>
            </div>
            <div className="space-y-1.5 rounded-xl border border-border bg-surface-2 p-4 text-xs text-muted">
              <div>
                Chat model: <code className="text-text">{activeTag}</code>
              </div>
              <div>
                Speech model: <code className="text-text">{selectedWhisper}</code>
              </div>
              <div>
                Voice: <code className="text-text">{selectedTtsVoice}</code>
              </div>
              <div>
                Wake word (“Hey Igris”):{" "}
                <span className="text-text">{enableWakeWord ? "Enabled" : "Off"}</span> · Startup
                background mode: <span className="text-text">{enableAutostart ? "On" : "Off"}</span>
              </div>
            </div>
            <p className="text-xs text-muted">
              One-time setup is saved. You can switch models directly in Chat or customize voice in
              Settings anytime.
            </p>
            <div className="flex justify-end">
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleFinish()}
                className="rounded-xl bg-accent px-5 py-2.5 text-xs font-medium text-bg hover:opacity-90 disabled:opacity-50"
              >
                Open Igris
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
