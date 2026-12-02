import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { Play, RotateCcw, Square, Terminal as TerminalIcon } from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events, subscribeEvent } from "../../lib/events";

interface ProjectTerminalProps {
  projectId: string;
  template: string;
  quickCommands: string[];
  onDevUrl: (url: string) => void;
  onStartHtmlPreview: () => void;
  onError: (msg: string) => void;
}

export function ProjectTerminal({
  projectId,
  template,
  quickCommands,
  onDevUrl,
  onStartHtmlPreview,
  onError,
}: ProjectTerminalProps) {
  const [open, setOpen] = useState(true);
  const [exited, setExited] = useState(false);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const projectIdRef = useRef(projectId);
  projectIdRef.current = projectId;

  const fitAndResize = () => {
    const term = termRef.current;
    const fit = fitRef.current;
    if (!term || !fit) return;
    try {
      fit.fit();
      void api
        .resizeProjectTerminal(projectIdRef.current, term.cols, term.rows)
        .catch(() => {});
    } catch {
      // Ignore layout fit errors while hidden/collapsing
    }
  };

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const term = new Terminal({
      cursorBlink: true,
      fontSize: 12,
      fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
      theme: {
        background: "#0b0e14",
        foreground: "#e5e7eb",
        cursor: "#7c9cff",
        selectionBackground: "#264f78",
      },
      scrollback: 2500,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    try {
      term.open(el);
      fit.fit();
    } catch {
      // Headless test environments without full canvas
    }

    const dataDisp = term.onData((data) => {
      void api.writeProjectTerminal(projectIdRef.current, data).catch(() => {});
    });

    termRef.current = term;
    fitRef.current = fit;

    const ro =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            fitAndResize();
          })
        : null;
    ro?.observe(el);

    return () => {
      ro?.disconnect();
      dataDisp.dispose();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, []);

  useEffect(() => {
    const unlisten = subscribeEvent(events.onProjectTerminalOutput, (ev) => {
      if (ev.project_id !== projectIdRef.current) return;
      if (ev.data) {
        termRef.current?.write(ev.data);
      }
      if (ev.dev_url) {
        onDevUrl(ev.dev_url);
      }
      if (ev.exited) {
        setExited(true);
        termRef.current?.writeln("\r\n\x1b[33m[shell exited]\x1b[0m");
      }
    });
    return unlisten;
  }, [onDevUrl]);

  useEffect(() => {
    let cancelled = false;
    setExited(false);
    termRef.current?.clear();
    const cols = termRef.current?.cols ?? 80;
    const rows = termRef.current?.rows ?? 16;

    void api
      .startProjectTerminal(projectId, cols, rows)
      .then((spawnedNew) => {
        if (cancelled) return;
        fitAndResize();
        if (!spawnedNew) {
          termRef.current?.writeln(`\x1b[90m[reattached to terminal session]\x1b[0m`);
          void api.writeProjectTerminal(projectId, "\r").catch(() => {});
        }
      })
      .catch((err) => {
        if (!cancelled) {
          onError(normalizeError(err).message);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [projectId]);

  useEffect(() => {
    if (open) {
      const id = window.setTimeout(fitAndResize, 40);
      return () => window.clearTimeout(id);
    }
  }, [open]);

  const sendShellCommand = async (cmd: string) => {
    setOpen(true);
    setExited(false);
    try {
      const cols = termRef.current?.cols ?? 80;
      const rows = termRef.current?.rows ?? 16;
      await api.startProjectTerminal(projectId, cols, rows);
      await api.writeProjectTerminal(projectId, `${cmd}\r`);
      termRef.current?.focus();
    } catch (err) {
      onError(normalizeError(err).message);
    }
  };

  const handleRestartShell = async () => {
    setOpen(true);
    setExited(false);
    termRef.current?.clear();
    try {
      await api.closeProjectTerminal(projectId);
      const cols = termRef.current?.cols ?? 80;
      const rows = termRef.current?.rows ?? 16;
      await api.startProjectTerminal(projectId, cols, rows);
      termRef.current?.focus();
    } catch (err) {
      onError(normalizeError(err).message);
    }
  };

  return (
    <div
      className={`flex shrink-0 flex-col border-t border-border bg-[#0b0e14] ${
        open ? "h-56" : "h-9"
      }`}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-surface/60 px-3 py-1 text-[11px]">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => setOpen((o) => !o)}
            className="inline-flex items-center gap-1.5 font-medium text-text"
          >
            <TerminalIcon className="h-3.5 w-3.5 text-accent" />
            Terminal
            <span
              className={`rounded px-1.5 py-0.5 text-[9px] ${
                exited
                  ? "bg-amber-500/15 text-amber-300"
                  : "bg-emerald-500/15 text-emerald-300"
              }`}
            >
              {exited ? "exited" : "live shell"}
            </span>
          </button>

          {template === "html" && (
            <button
              type="button"
              onClick={onStartHtmlPreview}
              className="inline-flex items-center gap-1 rounded-md bg-accent px-2 py-0.5 text-[10px] font-medium text-bg hover:opacity-90"
            >
              <Play className="h-2.5 w-2.5" /> Start Preview
            </button>
          )}

          {quickCommands.map((cmd) => (
            <button
              key={cmd}
              type="button"
              onClick={() => void sendShellCommand(cmd)}
              className="rounded-md border border-border bg-surface-2 px-2 py-0.5 font-mono text-[10px] text-text hover:border-accent/40"
            >
              {cmd}
            </button>
          ))}
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            title="Send Ctrl+C to shell"
            onClick={() =>
              void api.writeProjectTerminal(projectId, "\x03").catch(() => {})
            }
            className="inline-flex items-center gap-1 rounded-md border border-border px-2 py-0.5 text-[10px] text-red-300 hover:bg-red-500/10"
          >
            <Square className="h-2.5 w-2.5" /> Ctrl+C
          </button>
          <button
            type="button"
            title="Restart shell"
            onClick={() => void handleRestartShell()}
            className="inline-flex items-center gap-1 text-muted hover:text-text"
          >
            <RotateCcw className="h-3 w-3" /> Restart
          </button>
          <button
            type="button"
            onClick={() => termRef.current?.clear()}
            className="text-muted hover:text-text"
          >
            Clear
          </button>
        </div>
      </div>

      <div
        ref={containerRef}
        onClick={() => termRef.current?.focus()}
        className={`flex-1 overflow-hidden px-1.5 py-1 ${open ? "block" : "hidden"}`}
      />
    </div>
  );
}
