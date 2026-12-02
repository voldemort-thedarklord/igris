import { useEffect, useRef, useState } from "react";
import { Bot, FileCode2, Send, Sparkles, Square, Trash2, X } from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events, subscribeEvent } from "../../lib/events";
import { Markdown } from "../../components/Markdown";
import type { ProjectRecord } from "../../bindings/ProjectRecord";
import type { ProjectAiMessage } from "../../bindings/ProjectAiMessage";

interface SidebarChatItem {
  id: string;
  role: "user" | "assistant";
  content: string;
  writtenFiles?: string[];
  deletedFiles?: string[];
}

interface ProjectAiSidebarProps {
  project: ProjectRecord;
  activeFile: string | null;
  fileCount: number;
  onOpenFile: (path: string) => void;
  onFilesChanged: (writtenFiles: string[], deletedFiles: string[]) => Promise<void>;
  onClose: () => void;
}

const STORAGE_KEY = "igris.projectAiChats.v1";
const MAX_STORED_PER_PROJECT = 30;

const QUICK_PROMPTS = [
  "Fix bugs & improve this project",
  "Add a useful new feature",
  "Refactor active file cleanly",
  "Explain how this project works",
];

function loadAllChats(): Record<string, SidebarChatItem[]> {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return typeof parsed === "object" && parsed !== null ? parsed : {};
  } catch {
    return {};
  }
}

function saveProjectChat(projectId: string, items: SidebarChatItem[]) {
  try {
    const all = loadAllChats();
    all[projectId] = items.slice(-MAX_STORED_PER_PROJECT);
    localStorage.setItem(STORAGE_KEY, JSON.stringify(all));
  } catch {
    // Ignore storage quota issues
  }
}

export function ProjectAiSidebar({
  project,
  activeFile,
  fileCount,
  onOpenFile,
  onFilesChanged,
  onClose,
}: ProjectAiSidebarProps) {
  const [messages, setMessages] = useState<SidebarChatItem[]>(() => {
    return loadAllChats()[project.id] ?? [];
  });
  const [input, setInput] = useState("");
  const [running, setRunning] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const projectIdRef = useRef(project.id);
  projectIdRef.current = project.id;
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setMessages(loadAllChats()[project.id] ?? []);
    setError(null);
    setStatusMsg(null);
  }, [project.id]);

  useEffect(() => {
    saveProjectChat(project.id, messages);
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [project.id, messages]);

  useEffect(() => {
    return subscribeEvent(events.onProjectAiEvent, (ev) => {
      if (ev.project_id !== projectIdRef.current) return;
      if (ev.message) {
        setStatusMsg(ev.message);
      }
    });
  }, []);

  const sendInstruction = async (rawText: string) => {
    const text = rawText.trim();
    if (!text || running) return;
    const targetProjectId = project.id;

    setError(null);
    setRunning(true);
    setStatusMsg("Reading project files...");
    setInput("");

    const history: ProjectAiMessage[] = messages.slice(-10).map((m) => ({
      role: m.role,
      content: m.content,
    }));

    const userItem: SidebarChatItem = {
      id: `user-${Date.now()}`,
      role: "user",
      content: text,
    };
    const nextWithUser = [...messages, userItem];
    setMessages(nextWithUser);

    try {
      const res = await api.projectAiChat(
        targetProjectId,
        text,
        activeFile,
        history
      );
      if (res.written_files.length > 0 || res.deleted_files.length > 0) {
        await onFilesChanged(res.written_files, res.deleted_files);
      }
      const assistantItem: SidebarChatItem = {
        id: `assistant-${Date.now()}`,
        role: "assistant",
        content: res.reply,
        writtenFiles: res.written_files,
        deletedFiles: res.deleted_files,
      };
      setMessages((prev) => [...prev, assistantItem]);
    } catch (err) {
      const norm = normalizeError(err);
      if (norm.kind !== "Cancelled") {
        setError(norm.message);
      }
    } finally {
      setRunning(false);
      setStatusMsg(null);
    }
  };

  const handleStop = async () => {
    try {
      await api.cancelProjectAi(project.id);
    } catch {
      // Ignore cancel errors
    } finally {
      setRunning(false);
      setStatusMsg(null);
    }
  };

  const handleClear = () => {
    setMessages([]);
    setError(null);
    saveProjectChat(project.id, []);
  };

  return (
    <aside
      aria-label="Project AI sidebar"
      className="flex w-80 shrink-0 flex-col overflow-hidden border-l border-border bg-surface/80 text-xs"
    >
      {/* Header */}
      <div className="flex items-center justify-between border-b border-border px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Bot className="h-3.5 w-3.5 shrink-0 text-accent" />
          <span className="font-semibold text-text">Project AI</span>
          <span className="max-w-[115px] truncate rounded-md border border-border bg-bg px-1.5 py-0.5 text-[10px] text-muted">
            {project.name}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            title="Clear project AI chat"
            onClick={handleClear}
            className="rounded p-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <Trash2 className="h-3 w-3" />
          </button>
          <button
            type="button"
            title="Hide Project AI sidebar"
            aria-label="Close Project AI"
            onClick={onClose}
            className="rounded p-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Live Project Context Strip */}
      <div className="flex flex-wrap items-center gap-1.5 border-b border-border/70 bg-bg/50 px-3 py-1.5 text-[10px] text-muted">
        <span className="rounded border border-border bg-surface px-1.5 py-0.5">
          {fileCount} {fileCount === 1 ? "file" : "files"} in context
        </span>
        {activeFile && (
          <span
            title={activeFile}
            className="inline-flex max-w-[165px] items-center gap-1 truncate rounded border border-accent/30 bg-accent/10 px-1.5 py-0.5 font-mono text-accent"
          >
            <FileCode2 className="h-2.5 w-2.5 shrink-0" />
            <span className="truncate">{activeFile}</span>
          </span>
        )}
      </div>

      {/* Conversation History */}
      <div className="flex-1 space-y-3 overflow-y-auto p-3">
        {messages.length === 0 ? (
          <div className="space-y-3 py-4">
            <div className="space-y-1 text-center">
              <Sparkles className="mx-auto h-5 w-5 text-accent/80" />
              <p className="font-medium text-text">Direct Editor for {project.name}</p>
              <p className="text-[11px] text-muted">
                Ask to edit code, add features, fix errors, or explain any file—changes apply
                directly to your workspace.
              </p>
            </div>
            <div className="space-y-1.5">
              {QUICK_PROMPTS.map((q) => (
                <button
                  key={q}
                  type="button"
                  disabled={running}
                  onClick={() => void sendInstruction(q)}
                  className="block w-full rounded-xl border border-border bg-bg/70 px-2.5 py-1.5 text-left text-[11px] text-muted hover:border-accent/40 hover:text-text disabled:opacity-50"
                >
                  {q}
                </button>
              ))}
            </div>
          </div>
        ) : (
          messages.map((m) =>
            m.role === "user" ? (
              <div key={m.id} className="flex justify-end">
                <div className="max-w-[88%] whitespace-pre-wrap rounded-2xl bg-accent/15 px-3 py-2 text-[11px] text-text">
                  {m.content}
                </div>
              </div>
            ) : (
              <div key={m.id} className="space-y-1.5">
                <div className="rounded-2xl border border-border/80 bg-bg/80 px-3 py-2 text-[11px]">
                  <Markdown content={m.content} />
                </div>
                {(m.writtenFiles?.length || m.deletedFiles?.length) && (
                  <div className="flex flex-wrap gap-1">
                    {m.writtenFiles?.map((path) => (
                      <button
                        key={`w-${path}`}
                        type="button"
                        onClick={() => onOpenFile(path)}
                        className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2 py-0.5 font-mono text-[10px] text-emerald-300 hover:bg-emerald-500/20"
                      >
                        <FileCode2 className="h-2.5 w-2.5" />
                        Edited {path}
                      </button>
                    ))}
                    {m.deletedFiles?.map((path) => (
                      <span
                        key={`d-${path}`}
                        className="inline-flex items-center gap-1 rounded-md border border-red-500/30 bg-red-500/10 px-2 py-0.5 font-mono text-[10px] text-red-300"
                      >
                        Deleted {path}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            )
          )
        )}

        {running && (
          <div className="text-[11px] text-accent animate-pulse">
            {statusMsg ?? "Applying project edits..."}
          </div>
        )}

        {error && (
          <div className="rounded-xl border border-red-500/30 bg-red-500/10 px-2.5 py-2 text-[11px] text-red-200">
            {error}
          </div>
        )}
        <div ref={bottomRef} />
      </div>

      {/* Prompt Composer */}
      <div className="border-t border-border bg-bg/70 p-2.5">
        <div className="flex items-end gap-1.5 rounded-xl border border-border bg-surface p-1.5 focus-within:border-accent/60">
          <textarea
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void sendInstruction(input);
              }
            }}
            placeholder={`Ask Project AI to edit ${activeFile ?? project.name}...`}
            rows={2}
            className="flex-1 resize-none bg-transparent px-1.5 py-1 text-[11px] text-text placeholder:text-muted/60 focus:outline-none"
          />
          {running ? (
            <button
              type="button"
              aria-label="Stop Project AI"
              title="Stop Project AI"
              onClick={() => void handleStop()}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-red-500/20 text-red-300 hover:bg-red-500/30"
            >
              <Square className="h-3.5 w-3.5" />
            </button>
          ) : (
            <button
              type="button"
              aria-label="Send Project AI request"
              disabled={!input.trim()}
              onClick={() => void sendInstruction(input)}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-accent text-bg hover:opacity-90 disabled:opacity-40"
            >
              <Send className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
