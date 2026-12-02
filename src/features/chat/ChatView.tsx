import { useEffect, useRef, useState } from "react";
import { FolderCode, Mic, Plus, RefreshCw, Send, Square, Trash2, Volume2, VolumeX } from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events, subscribeEvent } from "../../lib/events";
import { formatBytes } from "../../lib/format";
import { useAppStore } from "../../lib/store";
import { Markdown } from "../../components/Markdown";
import { ToolStep, type ToolStepData } from "../../components/ToolStep";
import { ApprovalCard, type PendingApproval } from "../../components/ApprovalCard";
import { DarkSelect } from "../../components/DarkSelect";
import type { Conversation } from "../../bindings/Conversation";
import type { ChatMessage } from "../../bindings/ChatMessage";
import type { InstalledModel } from "../../bindings/InstalledModel";
import type { ProjectRecord } from "../../bindings/ProjectRecord";
import type { VoiceState } from "../../bindings/VoiceState";

interface ChatViewProps {
  activeModel: string | null;
  voiceState: VoiceState;
  onOpenVoiceSettings: () => void;
  onModelChanged: () => Promise<void>;
}

export function ChatView({
  activeModel,
  voiceState,
  onOpenVoiceSettings,
  onModelChanged,
}: ChatViewProps) {
  const [conversations, setConversations] = useState<Conversation[]>([]);
  const [installedModels, setInstalledModels] = useState<InstalledModel[]>([]);
  const [switchingModel, setSwitchingModel] = useState(false);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState("");
  const [streamingConvId, setStreamingConvId] = useState<string | null>(null);
  const [streamingText, setStreamingText] = useState("");
  const [liveSteps, setLiveSteps] = useState<ToolStepData[]>([]);
  const [pendingApproval, setPendingApproval] = useState<PendingApproval | null>(null);
  const [autoSpeak, setAutoSpeak] = useState(false);
  const [recentBuiltProject, setRecentBuiltProject] = useState<ProjectRecord | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { pendingVoiceCommand, setPendingVoiceCommand, setActiveSection, setSelectedProjectId } =
    useAppStore();

  const activeIdRef = useRef<string | null>(null);
  activeIdRef.current = activeId;
  const streamingConvIdRef = useRef<string | null>(null);
  streamingConvIdRef.current = streamingConvId;
  const streaming = streamingConvId !== null && streamingConvId === activeId;
  const bottomRef = useRef<HTMLDivElement>(null);

  const loadConversations = async (selectFirst = false) => {
    const list = await api.listConversations();
    setConversations(list);
    if (selectFirst && list.length > 0 && !activeIdRef.current) {
      setActiveId(list[0].id);
    }
  };

  const loadMessages = async (convId: string) => {
    const msgs = await api.getMessages(convId);
    setMessages(msgs);
  };

  const loadInstalledModels = async () => {
    try {
      const list = await api.listInstalledModels();
      setInstalledModels(list);
    } catch {
      // Ollama may be temporarily offline; keep showing activeModel
    }
  };

  useEffect(() => {
    void loadConversations(true);
    void loadInstalledModels();
    void api
      .getVoiceConfig()
      .then((cfg) => setAutoSpeak(cfg.tts_enabled))
      .catch(() => {});
  }, []);

  const handleSelectModel = async (nextModel: string) => {
    if (!nextModel || nextModel === activeModel || switchingModel) return;
    setSwitchingModel(true);
    setError(null);
    try {
      await api.setSetting("active_model", nextModel);
      await onModelChanged();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setSwitchingModel(false);
    }
  };

  useEffect(() => {
    if (!activeId) {
      setMessages([]);
      return;
    }
    void loadMessages(activeId);
  }, [activeId]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages, streamingText, liveSteps, pendingApproval]);

  useEffect(() => {
    if (!pendingVoiceCommand) return;
    setActiveId(pendingVoiceCommand.conversation_id);
    activeIdRef.current = pendingVoiceCommand.conversation_id;
    streamingConvIdRef.current = pendingVoiceCommand.conversation_id;
    setStreamingConvId(pendingVoiceCommand.conversation_id);
    setStreamingText("");
    setLiveSteps([]);
    setPendingApproval(null);
    void loadConversations(false);
    void loadMessages(pendingVoiceCommand.conversation_id);
    setPendingVoiceCommand(null);
  }, [pendingVoiceCommand, setPendingVoiceCommand]);

  useEffect(() => {
    const unlistenBuilt = subscribeEvent(events.onProjectCreated, (proj) => {
      setRecentBuiltProject(proj);
    });
    const unlistenChat = subscribeEvent(events.onChatEvent, (ev) => {
      if (ev.kind === "done") {
        if (streamingConvIdRef.current === ev.conversation_id) {
          streamingConvIdRef.current = null;
          setStreamingConvId(null);
        }
        if (ev.conversation_id === activeIdRef.current) {
          setStreamingText("");
          setLiveSteps([]);
          setPendingApproval(null);
          void loadMessages(ev.conversation_id);
          void loadConversations(false);
        }
        return;
      }

      if (ev.kind === "error") {
        if (streamingConvIdRef.current === ev.conversation_id) {
          streamingConvIdRef.current = null;
          setStreamingConvId(null);
        }
        if (ev.conversation_id === activeIdRef.current) {
          setError(ev.error ?? "Agent error");
          setStreamingText("");
          setLiveSteps([]);
          setPendingApproval(null);
        }
        return;
      }

      if (
        ev.conversation_id !== activeIdRef.current ||
        streamingConvIdRef.current !== ev.conversation_id
      ) {
        return;
      }

      switch (ev.kind) {
        case "token":
          if (ev.delta) {
            setStreamingText((prev) => prev + ev.delta);
          }
          break;
        case "reset_content":
          setStreamingText("");
          break;
        case "tool_start":
          setLiveSteps((prev) => [
            ...prev,
            {
              id: `${Date.now()}-${prev.length}`,
              toolName: ev.tool_name ?? "tool",
              args: ev.args,
              status: "running",
            },
          ]);
          break;
        case "approval_required":
          if (ev.approval_id && ev.tool_name && ev.risk) {
            setPendingApproval({
              approvalId: ev.approval_id,
              toolName: ev.tool_name,
              args: ev.args,
              risk: ev.risk,
              summary: ev.summary ?? ev.tool_name,
            });
            setLiveSteps((prev) =>
              prev.map((s, idx) =>
                idx === prev.length - 1 ? { ...s, status: "approval" } : s
              )
            );
          }
          break;
        case "tool_result":
          setPendingApproval(null);
          setLiveSteps((prev) =>
            prev.map((s, idx) =>
              idx === prev.length - 1
                ? {
                    ...s,
                    result: ev.result ?? "",
                    status:
                      ev.result === "User denied this action." ? "denied" : "done",
                  }
                : s
            )
          );
          break;
        case "message_done":
          setStreamingText("");
          break;
      }
    });
    return () => {
      unlistenBuilt();
      unlistenChat();
    };
  }, []);

  const handleNewChat = async () => {
    const conv = await api.createConversation();
    setConversations((prev) => [conv, ...prev]);
    setActiveId(conv.id);
    setMessages([]);
    setStreamingText("");
    setLiveSteps([]);
    setPendingApproval(null);
    setError(null);
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        void handleNewChat();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const handleSend = async () => {
    const text = input.trim();
    if (!text || streaming) return;
    setError(null);

    let convId = activeId;
    if (!convId) {
      const conv = await api.createConversation();
      setConversations((prev) => [conv, ...prev]);
      convId = conv.id;
      setActiveId(convId);
      activeIdRef.current = convId;
    }

    setInput("");
    streamingConvIdRef.current = convId;
    setStreamingConvId(convId);
    setStreamingText("");
    setLiveSteps([]);
    setPendingApproval(null);

    setMessages((prev) => [
      ...prev,
      {
        id: `optimistic-${Date.now()}`,
        conversation_id: convId,
        seq: prev.length + 1,
        role: "user",
        content: text,
        tool_calls: null,
        tool_name: null,
        created_at: Math.floor(Date.now() / 1000),
      },
    ]);

    try {
      await api.sendChatMessage(convId, text, autoSpeak);
    } catch (err) {
      setError(normalizeError(err).message);
      streamingConvIdRef.current = null;
      setStreamingConvId(null);
    }
  };

  const handleStop = async () => {
    const targetId = streamingConvIdRef.current ?? activeIdRef.current;
    streamingConvIdRef.current = null;
    setStreamingConvId(null);
    setStreamingText("");
    setLiveSteps([]);
    setPendingApproval(null);
    if (!targetId) return;
    try {
      await api.cancelChat(targetId);
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      if (activeIdRef.current === targetId) {
        void loadMessages(targetId);
      }
    }
  };

  const handleMicToggle = async () => {
    setError(null);
    if (voiceState === "ListeningCommand") {
      await api.stopVoiceListening();
      return;
    }
    try {
      const models = await api.listWhisperModels();
      if (!models.some((m) => m.installed)) {
        setError("No local Whisper speech model installed yet. Opening Voice Settings...");
        onOpenVoiceSettings();
        return;
      }
      await api.startVoiceListening();
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleDeleteConv = async (id: string) => {
    if (streamingConvIdRef.current === id) {
      streamingConvIdRef.current = null;
      setStreamingConvId(null);
      setStreamingText("");
      setLiveSteps([]);
      setPendingApproval(null);
      void api.cancelChat(id).catch(() => {});
    }
    await api.deleteConversation(id);
    const remaining = conversations.filter((c) => c.id !== id);
    setConversations(remaining);
    if (activeId === id) {
      setActiveId(remaining[0]?.id ?? null);
    }
  };

  const handleApprove = async (approvalId: string, editedArgs?: unknown) => {
    try {
      await api.resolveApproval(approvalId, "Approve", editedArgs ?? null);
      setPendingApproval(null);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleDeny = async (approvalId: string) => {
    try {
      await api.resolveApproval(approvalId, "Deny", null);
      setPendingApproval(null);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const matchedInstalled =
    installedModels.find(
      (m) => m.name === activeModel || (activeModel ? m.name === `${activeModel}:latest` : false)
    )?.name ?? "";
  const modelOptions = installedModels.map((m) => ({
    value: m.name,
    label: m.name,
    sublabel: formatBytes(m.size),
  }));

  const renderedMessages = messages.filter((m) => m.role !== "system");

  return (
    <div className="flex h-full w-full overflow-hidden">
      {/* Conversation list */}
      <aside className="flex w-60 shrink-0 flex-col border-r border-border bg-surface/60">
        <div className="flex items-center justify-between border-b border-border px-3.5 py-3">
          <span className="text-xs font-medium text-muted">Conversations</span>
          <button
            type="button"
            onClick={() => void handleNewChat()}
            title="New Chat (Ctrl+N)"
            className="inline-flex items-center gap-1 rounded-lg bg-surface-2 px-2 py-1 text-xs text-text hover:bg-accent/15 hover:text-accent"
          >
            <Plus className="h-3.5 w-3.5" /> New
          </button>
        </div>

        <div className="flex-1 overflow-y-auto p-2 space-y-1">
          {conversations.length === 0 ? (
            <div className="px-2 py-6 text-center text-xs text-muted">
              No conversations yet.
            </div>
          ) : (
            conversations.map((c) => (
              <div
                key={c.id}
                className={`group flex items-center justify-between rounded-xl px-2.5 py-2 text-xs transition-colors ${
                  c.id === activeId
                    ? "bg-surface-2 text-text"
                    : "text-muted hover:bg-surface-2/60 hover:text-text"
                }`}
              >
                <button
                  type="button"
                  onClick={() => setActiveId(c.id)}
                  className="flex-1 truncate text-left"
                >
                  {c.title}
                </button>
                <button
                  type="button"
                  aria-label={`Delete ${c.title}`}
                  onClick={() => void handleDeleteConv(c.id)}
                  className="ml-1 rounded p-1 opacity-0 group-hover:opacity-100 hover:text-red-300"
                >
                  <Trash2 className="h-3 w-3" />
                </button>
              </div>
            ))
          )}
        </div>
      </aside>

      {/* Main chat pane */}
      <div className="flex flex-1 flex-col overflow-hidden">
        <header className="flex items-center justify-between border-b border-border px-6 py-3">
          <div className="text-xs font-medium text-text">
            {conversations.find((c) => c.id === activeId)?.title ?? "New Chat"}
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => {
                const next = !autoSpeak;
                setAutoSpeak(next);
                if (!next) void api.stopSpeaking();
                void api
                  .getVoiceConfig()
                  .then((cfg) => api.setVoiceConfig({ ...cfg, tts_enabled: next }))
                  .catch(() => {});
              }}
              title="Toggle auto-speak replies"
              className={`inline-flex items-center gap-1.5 rounded-full border px-3 py-1 text-[11px] ${
                autoSpeak
                  ? "border-accent/50 bg-accent/15 text-accent"
                  : "border-border bg-surface text-muted hover:text-text"
              }`}
            >
              {autoSpeak ? (
                <Volume2 className="h-3 w-3" />
              ) : (
                <VolumeX className="h-3 w-3" />
              )}
              TTS {autoSpeak ? "On" : "Off"}
            </button>
            <div className="inline-flex items-center gap-1.5 rounded-full border border-border bg-surface px-2.5 py-0.5 text-[11px] text-muted">
              <span>Model:</span>
              <DarkSelect
                compact
                align="right"
                ariaLabel="Select model"
                disabled={streaming || switchingModel || installedModels.length === 0}
                value={matchedInstalled}
                placeholder={installedModels.length === 0 ? "No downloaded models" : "Select model"}
                options={modelOptions}
                onOpen={() => void loadInstalledModels()}
                onChange={(val) => void handleSelectModel(val)}
                className="min-w-[140px] max-w-[200px]"
              />
              <button
                type="button"
                title="Refresh downloaded models"
                onClick={() => void loadInstalledModels()}
                className="rounded p-0.5 text-muted hover:text-text"
              >
                <RefreshCw className="h-3 w-3" />
              </button>
            </div>
          </div>
        </header>

        <div className="flex-1 overflow-y-auto px-6 py-5">
          <div className="mx-auto max-w-3xl space-y-4">
            {renderedMessages.length === 0 && !streaming && (
              <div className="py-16 text-center">
                <h2 className="text-base font-medium text-text">Ask Igris anything</h2>
                <p className="mt-1 text-xs text-muted">
                  Type below, click the mic, or say &ldquo;Hey Igris&rdquo; when background wake
                  word is enabled.
                </p>
              </div>
            )}

            {renderedMessages.map((msg) => {
              if (msg.role === "user") {
                return (
                  <div key={msg.id} className="flex justify-end">
                    <div className="max-w-[80%] rounded-2xl bg-accent/15 px-4 py-2.5 text-sm text-text whitespace-pre-wrap">
                      {msg.content}
                    </div>
                  </div>
                );
              }
              if (msg.role === "tool") {
                return (
                  <ToolStep
                    key={msg.id}
                    step={{
                      id: msg.id,
                      toolName: msg.tool_name ?? "tool",
                      args: {},
                      result: msg.content,
                      status:
                        msg.content === "User denied this action." ? "denied" : "done",
                    }}
                  />
                );
              }
              return (
                <div key={msg.id} className="group space-y-1.5">
                  {msg.tool_calls?.map((tc, i) => (
                    <ToolStep
                      key={`${msg.id}-tc-${i}`}
                      step={{
                        id: `${msg.id}-tc-${i}`,
                        toolName: tc.name,
                        args: tc.arguments,
                        status: "done",
                      }}
                    />
                  ))}
                  {msg.content && (
                    <div className="relative">
                      <Markdown content={msg.content} />
                      <button
                        type="button"
                        aria-label="Speak reply"
                        onClick={() => void api.speakText(msg.content)}
                        className="mt-1 inline-flex items-center gap-1 rounded-lg px-2 py-0.5 text-[11px] text-muted opacity-0 transition-opacity group-hover:opacity-100 hover:bg-surface-2 hover:text-text"
                      >
                        <Volume2 className="h-3 w-3" /> Read aloud
                      </button>
                    </div>
                  )}
                </div>
              );
            })}

            {liveSteps.map((step) => (
              <ToolStep key={step.id} step={step} />
            ))}

            {pendingApproval && (
              <ApprovalCard
                approval={pendingApproval}
                onApprove={(id, edited) => void handleApprove(id, edited)}
                onDeny={(id) => void handleDeny(id)}
              />
            )}

            {streaming && streamingText && <Markdown content={streamingText} />}
            {streaming && !streamingText && !pendingApproval && liveSteps.length === 0 && (
              <div className="text-xs text-muted animate-pulse">Thinking...</div>
            )}

            {error && (
              <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-3 text-xs text-red-200">
                {error}
              </div>
            )}

            <div ref={bottomRef} />
          </div>
        </div>

        <div className="border-t border-border bg-bg p-4 space-y-2">
          {recentBuiltProject && (
            <div className="mx-auto flex max-w-3xl items-center justify-between gap-2 rounded-xl border border-accent/30 bg-accent/10 px-3 py-2 text-xs">
              <div className="flex items-center gap-2 min-w-0">
                <FolderCode className="h-4 w-4 shrink-0 text-accent" />
                <span className="truncate text-text">
                  Project Ready: <strong>{recentBuiltProject.name}</strong> (
                  {recentBuiltProject.template})
                </span>
              </div>
              <button
                type="button"
                onClick={() => {
                  setSelectedProjectId(recentBuiltProject.id);
                  setActiveSection("projects");
                }}
                className="shrink-0 rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-bg hover:opacity-90"
              >
                Open in Projects Studio
              </button>
            </div>
          )}
          <div className="mx-auto flex max-w-3xl items-end gap-2 rounded-2xl border border-border bg-surface p-2">
            <button
              type="button"
              aria-label={
                voiceState === "ListeningCommand" ? "Stop listening" : "Voice input"
              }
              onClick={() => void handleMicToggle()}
              className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-xl transition-colors ${
                voiceState === "ListeningCommand"
                  ? "bg-red-500/20 text-red-300 animate-pulse"
                  : "bg-surface-2 text-muted hover:text-accent"
              }`}
              title="Speak to Igris"
            >
              <Mic className="h-4 w-4" />
            </button>

            <textarea
              value={input}
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  void handleSend();
                }
              }}
              placeholder='Ask Igris anything... or type "build ..." to create a project (Enter to send)'
              rows={2}
              className="flex-1 resize-none bg-transparent px-2 py-1.5 text-sm text-text placeholder:text-muted/60 focus:outline-none"
            />
            {streaming ? (
              <button
                type="button"
                aria-label="Stop generation"
                title="Stop generation"
                onClick={() => void handleStop()}
                className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-red-500/20 text-red-300 hover:bg-red-500/30"
              >
                <Square className="h-4 w-4" />
              </button>
            ) : (
              <button
                type="button"
                aria-label="Send message"
                disabled={!input.trim()}
                onClick={() => void handleSend()}
                className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent text-bg hover:opacity-90 disabled:opacity-40"
              >
                <Send className="h-4 w-4" />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
