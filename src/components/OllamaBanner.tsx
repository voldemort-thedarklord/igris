import { AlertCircle, Play } from "lucide-react";

interface OllamaBannerProps {
  running: boolean;
  starting: boolean;
  error: string | null;
  onStart: () => void;
}

export function OllamaBanner({ running, starting, error, onStart }: OllamaBannerProps) {
  if (running) return null;

  return (
    <div
      role="status"
      className="flex flex-wrap items-center justify-between gap-3 border-b border-amber-500/30 bg-amber-500/10 px-5 py-2.5 text-xs text-amber-200"
    >
      <div className="flex items-center gap-2">
        <AlertCircle className="h-4 w-4 shrink-0 text-amber-300" />
        <span>
          Ollama is stopped or unreachable. Local AI chat and agent tools require Ollama.
          {error ? ` (${error})` : ""}
        </span>
      </div>
      <button
        type="button"
        disabled={starting}
        onClick={onStart}
        className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-3.5 py-1.5 text-xs font-medium text-bg hover:opacity-90 disabled:opacity-50"
      >
        <Play className="h-3 w-3" />
        {starting ? "Starting..." : "Start Ollama"}
      </button>
    </div>
  );
}
