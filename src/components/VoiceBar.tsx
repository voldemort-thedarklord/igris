import { Mic, MicOff, Square, Volume2 } from "lucide-react";
import type { VoiceState } from "../bindings/VoiceState";

interface VoiceBarProps {
  state: VoiceState;
  wakeWord: string;
  lastTranscript: string | null;
  message: string | null;
  ttsInstallLabel?: string | null;
  onStopListening: () => void;
  onStopSpeaking: () => void;
  onToggleWake: () => void;
  onOpenVoiceSettings: () => void;
}

export function VoiceBar({
  state,
  wakeWord,
  lastTranscript,
  message,
  ttsInstallLabel,
  onStopListening,
  onStopSpeaking,
  onToggleWake,
  onOpenVoiceSettings,
}: VoiceBarProps) {
  if (state === "Disabled" && !ttsInstallLabel) return null;

  const isListeningCmd = state === "ListeningCommand";
  const isSpeaking = state === "Speaking";
  const isError = state === "Error" || state === "NeedsModel";

  const label = (() => {
    switch (state) {
      case "Disabled":
        return ttsInstallLabel ?? "";
      case "ListeningWakeWord":
        return `Listening in background for "${wakeWord}"`;
      case "ListeningCommand":
        return "Listening for your command...";
      case "Transcribing":
        return "Transcribing speech locally...";
      case "Thinking":
        return "Igris is thinking...";
      case "Speaking":
        return `Speaking reply... (say "${wakeWord}" to interrupt)`;
      case "NeedsModel":
        return "Local Whisper speech model required for voice.";
      case "Error":
        return message ?? "Voice engine error.";
      default:
        return "";
    }
  })();

  return (
    <div
      role="region"
      aria-label="Voice status"
      className={`flex flex-wrap items-center justify-between gap-3 border-b px-5 py-2 text-xs ${
        isError
          ? "border-red-500/30 bg-red-500/10 text-red-200"
          : isListeningCmd
          ? "border-accent/40 bg-accent/15 text-text"
          : "border-border bg-surface/80 text-muted"
      }`}
    >
      <div className="flex items-center gap-2 min-w-0">
        {isSpeaking ? (
          <Volume2 className="h-3.5 w-3.5 shrink-0 text-accent animate-pulse" />
        ) : (
          <Mic
            className={`h-3.5 w-3.5 shrink-0 ${
              isListeningCmd
                ? "text-accent animate-pulse"
                : state === "ListeningWakeWord"
                ? "text-emerald-400"
                : "text-muted"
            }`}
          />
        )}
        <span className="truncate font-medium text-text">{label}</span>
        {ttsInstallLabel && state !== "Disabled" && (
          <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-accent">
            {ttsInstallLabel}
          </span>
        )}
        {lastTranscript && !isError && (
          <span className="truncate text-[11px] text-muted">
            “{lastTranscript}”
          </span>
        )}
      </div>

      <div className="flex items-center gap-2">
        {isListeningCmd && (
          <button
            type="button"
            onClick={onStopListening}
            className="inline-flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-bg hover:opacity-90"
          >
            <Square className="h-3 w-3" /> Done
          </button>
        )}
        {isSpeaking && (
          <button
            type="button"
            onClick={onStopSpeaking}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-[11px] text-text hover:bg-surface-2"
          >
            <Square className="h-3 w-3" /> Stop speaking
          </button>
        )}
        {isError ? (
          <button
            type="button"
            onClick={onOpenVoiceSettings}
            className="rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-bg hover:opacity-90"
          >
            Voice setup
          </button>
        ) : state !== "Disabled" ? (
          <button
            type="button"
            onClick={onToggleWake}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-[11px] text-muted hover:bg-surface-2 hover:text-text"
          >
            <MicOff className="h-3 w-3" /> Mute wake
          </button>
        ) : null}
      </div>
    </div>
  );
}
