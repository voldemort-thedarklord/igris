import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Download, Mic, Volume2 } from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events } from "../../lib/events";
import { formatBytes } from "../../lib/format";
import { ProgressBar } from "../../components/ProgressBar";
import { DarkSelect } from "../../components/DarkSelect";
import type { AudioDeviceInfo } from "../../bindings/AudioDeviceInfo";
import type { TtsVoiceInfo } from "../../bindings/TtsVoiceInfo";
import type { VoiceConfig } from "../../bindings/VoiceConfig";
import type { VoiceModelProgressEvent } from "../../bindings/VoiceModelProgressEvent";
import type { WhisperModelInfo } from "../../bindings/WhisperModelInfo";

function formatProgressLabel(ev: VoiceModelProgressEvent): string {
  if (ev.total_bytes && ev.total_bytes > 0) {
    return `${ev.status} (${formatBytes(ev.downloaded_bytes)} / ${formatBytes(ev.total_bytes)})`;
  }
  return ev.status;
}

export function VoiceSettings() {
  const [config, setConfig] = useState<VoiceConfig | null>(null);
  const [models, setModels] = useState<WhisperModelInfo[]>([]);
  const [voices, setVoices] = useState<TtsVoiceInfo[]>([]);
  const [devices, setDevices] = useState<AudioDeviceInfo[]>([]);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [dlPct, setDlPct] = useState<number | null>(null);
  const [dlStatus, setDlStatus] = useState("");
  const [downloadingVoiceId, setDownloadingVoiceId] = useState<string | null>(null);
  const [ttsPct, setTtsPct] = useState<number | null>(null);
  const [ttsStatus, setTtsStatus] = useState("");
  const [error, setError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const localDownloadRef = useRef({ whisper: false, tts: false });

  const loadAll = useCallback(async () => {
    try {
      const [cfg, mods, ttsList, devs, active] = await Promise.all([
        api.getVoiceConfig(),
        api.listWhisperModels(),
        api.listTtsVoices(),
        api.listAudioInputs().catch(() => [] as AudioDeviceInfo[]),
        api.getActiveVoiceDownloads().catch(() => ({ whisper: null, tts: null })),
      ]);
      if (!mountedRef.current) return;
      setConfig(cfg);
      setModels(mods);
      setVoices(ttsList);
      setDevices(devs);

      if (active.whisper) {
        setDownloadingId(active.whisper.model_id);
        setDlStatus(formatProgressLabel(active.whisper));
        setDlPct(
          active.whisper.total_bytes && active.whisper.total_bytes > 0
            ? Math.min(100, (active.whisper.downloaded_bytes / active.whisper.total_bytes) * 100)
            : null
        );
      } else if (!localDownloadRef.current.whisper) {
        setDownloadingId(null);
        setDlPct(null);
        setDlStatus("");
      }

      if (active.tts) {
        setDownloadingVoiceId(active.tts.model_id);
        setTtsStatus(formatProgressLabel(active.tts));
        setTtsPct(
          active.tts.total_bytes && active.tts.total_bytes > 0
            ? Math.min(100, (active.tts.downloaded_bytes / active.tts.total_bytes) * 100)
            : null
        );
      } else if (!localDownloadRef.current.tts) {
        setDownloadingVoiceId(null);
        setTtsPct(null);
        setTtsStatus("");
      }
    } catch (err) {
      if (!mountedRef.current) return;
      setError(normalizeError(err).message);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void loadAll();
    let isMounted = true;
    let unlisten: (() => void) | undefined;
    let unlistenTts: (() => void) | undefined;
    void events
      .onVoiceModelProgress((ev) => {
        if (!isMounted) return;
        if (ev.status === "ready" || ev.status === "cancelled" || ev.status === "error") {
          setDownloadingId(null);
          setDlPct(null);
          setDlStatus("");
          void loadAll();
          return;
        }
        setDownloadingId(ev.model_id);
        setDlStatus(formatProgressLabel(ev));
        if (ev.total_bytes && ev.total_bytes > 0) {
          setDlPct(Math.min(100, (ev.downloaded_bytes / ev.total_bytes) * 100));
        } else {
          setDlPct(null);
        }
      })
      .then((fn) => {
        if (!isMounted) {
          fn();
          return;
        }
        unlisten = fn;
      });
    void events
      .onTtsProgress((ev) => {
        if (!isMounted) return;
        if (ev.status === "ready" || ev.status === "cancelled" || ev.status === "error") {
          setDownloadingVoiceId(null);
          setTtsPct(null);
          setTtsStatus("");
          void loadAll();
          return;
        }
        setDownloadingVoiceId(ev.model_id);
        setTtsStatus(formatProgressLabel(ev));
        if (ev.total_bytes && ev.total_bytes > 0) {
          setTtsPct(Math.min(100, (ev.downloaded_bytes / ev.total_bytes) * 100));
        } else {
          setTtsPct(null);
        }
      })
      .then((fn) => {
        if (!isMounted) {
          fn();
          return;
        }
        unlistenTts = fn;
      });
    return () => {
      isMounted = false;
      mountedRef.current = false;
      unlisten?.();
      unlistenTts?.();
    };
  }, [loadAll]);

  const updateConfig = async (patch: Partial<VoiceConfig>) => {
    if (!config) return;
    setError(null);
    const next = { ...config, ...patch };
    setConfig(next);
    try {
      const saved = await api.setVoiceConfig(next);
      setConfig(saved);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleDownloadModel = async (modelId: string) => {
    localDownloadRef.current.whisper = true;
    setDownloadingId(modelId);
    setError(null);
    setDlPct(null);
    setDlStatus(`Downloading ${modelId}...`);
    try {
      await api.downloadWhisperModel(modelId);
    } catch (err) {
      const norm = normalizeError(err);
      if (norm.kind !== "Cancelled" && mountedRef.current) {
        setError(norm.message);
      }
    } finally {
      localDownloadRef.current.whisper = false;
      if (mountedRef.current) {
        setDownloadingId(null);
        setDlPct(null);
        setDlStatus("");
      }
      await loadAll();
    }
  };

  const handleDownloadVoice = async (voiceId: string) => {
    localDownloadRef.current.tts = true;
    setDownloadingVoiceId(voiceId);
    setError(null);
    setTtsPct(null);
    setTtsStatus(`Downloading ${voiceId}...`);
    try {
      await api.downloadTtsVoice(voiceId);
    } catch (err) {
      const norm = normalizeError(err);
      if (norm.kind !== "Cancelled" && mountedRef.current) {
        setError(norm.message);
      }
    } finally {
      localDownloadRef.current.tts = false;
      if (mountedRef.current) {
        setDownloadingVoiceId(null);
        setTtsPct(null);
        setTtsStatus("");
      }
      await loadAll();
    }
  };

  const handleTestVoice = async () => {
    setError(null);
    try {
      await api.speakText("Hello, I am Igris. Voice communication is ready.");
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  if (!config) return null;

  const activeInstalled = models.some(
    (m) => m.id === config.whisper_model && m.installed
  );

  return (
    <section className="rounded-2xl border border-border bg-surface p-5 space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="flex items-center gap-2 text-sm font-medium text-text">
            <Mic className="h-4 w-4 text-accent" /> Voice &amp; Background Wake Word
          </h2>
          <p className="text-xs text-muted">
            Offline speech recognition (whisper.cpp), wake word (“Hey Igris”), and local TTS.
          </p>
        </div>
        <button
          type="button"
          onClick={() => void handleTestVoice()}
          className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
        >
          <Volume2 className="h-3.5 w-3.5" /> Test voice
        </button>
      </div>

      {error && (
        <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-3 text-xs text-red-200">
          {error}
        </div>
      )}

      {/* Local Whisper Models */}
      <div className="space-y-2">
        <div className="text-xs font-medium text-muted">Local Speech Model (Whisper)</div>
        {models.map((m) => {
          const isSelected = config.whisper_model === m.id;
          return (
            <div
              key={m.id}
              className="flex items-center justify-between rounded-xl border border-border bg-surface-2 px-3.5 py-2.5 text-xs"
            >
              <div>
                <div className="flex items-center gap-2">
                  <span className="font-medium text-text">{m.label}</span>
                  {m.installed && (
                    <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10px] text-emerald-300">
                      Installed
                    </span>
                  )}
                  {isSelected && (
                    <span className="rounded-full bg-accent/20 px-2 py-0.5 text-[10px] text-accent">
                      Active
                    </span>
                  )}
                </div>
                <div className="mt-0.5 text-[11px] text-muted">
                  ~{formatBytes(m.approx_size_bytes)} · {m.filename}
                </div>
              </div>
              <div className="flex items-center gap-2">
                {!m.installed ? (
                  downloadingId === m.id ? (
                    <button
                      type="button"
                      onClick={() => void api.cancelWhisperDownload()}
                      className="rounded-lg border border-border px-2.5 py-1 text-text hover:bg-bg"
                    >
                      Cancel
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={downloadingId !== null}
                      onClick={() => void handleDownloadModel(m.id)}
                      className="inline-flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 font-medium text-bg hover:opacity-90 disabled:opacity-50"
                    >
                      <Download className="h-3 w-3" /> Download
                    </button>
                  )
                ) : (
                  !isSelected && (
                    <button
                      type="button"
                      onClick={() => void updateConfig({ whisper_model: m.id })}
                      className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-bg"
                    >
                      <Check className="h-3 w-3" /> Use
                    </button>
                  )
                )}
              </div>
            </div>
          );
        })}

        {downloadingId && <ProgressBar value={dlPct} label={dlStatus} />}
      </div>

      {/* Neural Male Voice (Piper TTS) */}
      <div className="space-y-2 border-t border-border pt-4">
        <div className="text-xs font-medium text-muted">Neural Male Voice (Piper TTS)</div>
        {voices.map((v) => {
          const isSelected = config.tts_voice === v.id;
          return (
            <div
              key={v.id}
              className="flex items-center justify-between rounded-xl border border-border bg-surface-2 px-3.5 py-2.5 text-xs"
            >
              <div>
                <div className="flex items-center gap-2">
                  <span className="font-medium text-text">{v.label}</span>
                  {v.installed && (
                    <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10px] text-emerald-300">
                      Installed
                    </span>
                  )}
                  {isSelected && (
                    <span className="rounded-full bg-accent/20 px-2 py-0.5 text-[10px] text-accent">
                      Active
                    </span>
                  )}
                </div>
                <div className="mt-0.5 text-[11px] text-muted">
                  ~{formatBytes(v.approx_size_bytes)}
                  {!v.engine_installed && !v.installed ? " · includes Piper runtime (~25 MB)" : ""}
                </div>
              </div>
              <div className="flex items-center gap-2">
                {!v.installed ? (
                  downloadingVoiceId === v.id ? (
                    <button
                      type="button"
                      onClick={() => void api.cancelTtsDownload()}
                      className="rounded-lg border border-border px-2.5 py-1 text-text hover:bg-bg"
                    >
                      Cancel
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={downloadingVoiceId !== null}
                      onClick={() => void handleDownloadVoice(v.id)}
                      className="inline-flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 font-medium text-bg hover:opacity-90 disabled:opacity-50"
                    >
                      <Download className="h-3 w-3" /> Download
                    </button>
                  )
                ) : (
                  !isSelected && (
                    <button
                      type="button"
                      onClick={() => void updateConfig({ tts_voice: v.id })}
                      className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-bg"
                    >
                      <Check className="h-3 w-3" /> Use
                    </button>
                  )
                )}
              </div>
            </div>
          );
        })}

        {downloadingVoiceId && <ProgressBar value={ttsPct} label={ttsStatus} />}
      </div>

      {/* Controls */}
      <div className="space-y-3 border-t border-border pt-4 text-xs">
        <label className="flex items-center justify-between gap-4">
          <div>
            <div className="text-text">Background wake word detection</div>
            <div className="mt-0.5 text-muted">
              Continuously listens locally (even when minimized to tray) for “{config.wake_word}”.
            </div>
          </div>
          <input
            type="checkbox"
            disabled={!activeInstalled}
            checked={config.wake_enabled}
            onChange={(e) => void updateConfig({ wake_enabled: e.target.checked })}
            className="h-4 w-4 accent-[#7C9CFF] disabled:opacity-40"
          />
        </label>

        {!activeInstalled && (
          <div className="text-[11px] text-amber-300">
            Download a local Whisper model above to enable wake word detection and voice input.
          </div>
        )}

        <label className="flex items-center justify-between gap-4">
          <div>
            <div className="text-text">Speak replies aloud (TTS)</div>
            <div className="mt-0.5 text-muted">
              Automatically speaks Igris&apos;s response to voice queries using local speech synthesis.
            </div>
          </div>
          <input
            type="checkbox"
            checked={config.tts_enabled}
            onChange={(e) => void updateConfig({ tts_enabled: e.target.checked })}
            className="h-4 w-4 accent-[#7C9CFF]"
          />
        </label>

        <label className="flex items-center justify-between gap-4">
          <div>
            <div className="text-text">Show window when wake word triggers</div>
            <div className="mt-0.5 text-muted">
              Brings Igris to the foreground on wake word (approval cards always show the window).
            </div>
          </div>
          <input
            type="checkbox"
            checked={config.show_window_on_wake}
            onChange={(e) => void updateConfig({ show_window_on_wake: e.target.checked })}
            className="h-4 w-4 accent-[#7C9CFF]"
          />
        </label>

        <div className="grid grid-cols-2 gap-3 pt-1">
          <div>
            <label className="mb-1 block text-muted" htmlFor="wake-phrase-input">
              Wake phrase
            </label>
            <input
              id="wake-phrase-input"
              type="text"
              value={config.wake_word}
              onChange={(e) => setConfig({ ...config, wake_word: e.target.value })}
              onBlur={() => void updateConfig({ wake_word: config.wake_word || "hey igris" })}
              className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
          </div>

          <div>
            <label className="mb-1 block text-muted" htmlFor="mic-select">
              Microphone input
            </label>
            <DarkSelect
              id="mic-select"
              ariaLabel="Microphone input"
              value={config.input_device ?? ""}
              onChange={(val) =>
                void updateConfig({
                  input_device: val ? val : null,
                })
              }
              options={[
                { value: "", label: "System default" },
                ...devices.map((d) => ({
                  value: d.name,
                  label: `${d.name}${d.is_default ? " (Default)" : ""}`,
                })),
              ]}
            />
          </div>
        </div>

        <div>
          <div className="mb-1 flex justify-between text-muted">
            <span>Mic sensitivity (VAD threshold)</span>
            <span>{config.vad_threshold.toFixed(3)}</span>
          </div>
          <input
            type="range"
            min={0.005}
            max={0.06}
            step={0.002}
            value={config.vad_threshold}
            onChange={(e) =>
              void updateConfig({ vad_threshold: Number(e.target.value) })
            }
            className="w-full accent-[#7C9CFF]"
          />
        </div>
      </div>
    </section>
  );
}
