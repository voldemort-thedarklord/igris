import { useCallback, useEffect, useMemo, useState } from "react";
import CodeMirror from "@uiw/react-codemirror";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ChevronDown,
  ChevronRight,
  Code2,
  Eye,
  EyeOff,
  FilePlus2,
  Folder,
  FolderOpen,
  Monitor,
  Play,
  Plus,
  RefreshCw,
  Save,
  Search,
  Smartphone,
  Sparkles,
  Square,
  Tablet,
  Terminal,
  Trash2,
  ExternalLink,
  X,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events, subscribeEvent } from "../../lib/events";
import { useAppStore } from "../../lib/store";
import { NewProjectModal } from "./NewProjectModal";
import {
  buildFileTree,
  getFileTypeMeta,
  getTemplateBadgeClass,
  guessTemplateLabelFromPrompt,
  languageExtensions,
  type FileTreeNode,
} from "./projectMeta";
import type { ProjectRecord } from "../../bindings/ProjectRecord";
import type { ProjectFileEntry } from "../../bindings/ProjectFileEntry";
import type { ProjectTemplateInfo } from "../../bindings/ProjectTemplateInfo";

interface LogEntry {
  stream: string;
  line: string;
}

const STARTER_BUILDS = [
  {
    title: "React + TypeScript Kanban",
    stack: "React + TS",
    prompt: "build a sleek kanban task board with drag columns in react with typescript",
  },
  {
    title: "Next.js Developer Portfolio",
    stack: "Next.js",
    prompt: "build a modern dark developer portfolio website in nextjs",
  },
  {
    title: "Python FastAPI Notes API",
    stack: "Python FastAPI",
    prompt: "build a notes rest api with health check and in-memory crud in python fastapi",
  },
  {
    title: "Rust CLI Word Analyzer",
    stack: "Rust",
    prompt: "build a fast text statistics cli tool in rust",
  },
];

export function ProjectsView() {
  const { selectedProjectId, setSelectedProjectId } = useAppStore();

  const [workspaceDir, setWorkspaceDir] = useState("");
  const [templates, setTemplates] = useState<ProjectTemplateInfo[]>([]);
  const [projects, setProjects] = useState<ProjectRecord[]>([]);
  const [projectSearch, setProjectSearch] = useState("");
  const [activeProj, setActiveProj] = useState<ProjectRecord | null>(null);
  const [preferredEditorId, setPreferredEditorId] = useState<string>("vscode");

  const [files, setFiles] = useState<ProjectFileEntry[]>([]);
  const [expandedDirs, setExpandedDirs] = useState<Record<string, boolean>>({});
  const [openTabs, setOpenTabs] = useState<string[]>([]);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [editorContent, setEditorContent] = useState("");
  const [savedContent, setSavedContent] = useState("");

  const [creatingFile, setCreatingFile] = useState(false);
  const [newFilePath, setNewFilePath] = useState("");

  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [terminalOpen, setTerminalOpen] = useState(true);
  const [customCmd, setCustomCmd] = useState("");
  const [runningCmd, setRunningCmd] = useState<string | null>(null);

  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewNonce, setPreviewNonce] = useState(0);
  const [showPreview, setShowPreview] = useState(true);
  const [viewport, setViewport] = useState<"desktop" | "tablet" | "mobile">("desktop");

  const [aiCommand, setAiCommand] = useState("");
  const [buildingAi, setBuildingAi] = useState(false);
  const [buildProgress, setBuildProgress] = useState<string | null>(null);

  const [newOpen, setNewOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const isDirty = selectedFile !== null && editorContent !== savedContent;

  const templateMap = useMemo(() => {
    const map = new Map<string, ProjectTemplateInfo>();
    for (const t of templates) map.set(t.id, t);
    return map;
  }, [templates]);

  const activeTemplateInfo = activeProj ? templateMap.get(activeProj.template) : undefined;
  const shouldShowPreview =
    showPreview && (Boolean(previewUrl) || Boolean(activeTemplateInfo?.supports_preview));

  const filteredProjects = useMemo(() => {
    const q = projectSearch.trim().toLowerCase();
    if (!q) return projects;
    return projects.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.template.toLowerCase().includes(q) ||
        p.rel_path.toLowerCase().includes(q)
    );
  }, [projects, projectSearch]);

  const fileTree = useMemo(() => buildFileTree(files), [files]);

  const handleOpenFile = useCallback(async (projectId: string, path: string) => {
    setError(null);
    try {
      const content = await api.readProjectFile(projectId, path);
      setSelectedFile(path);
      setEditorContent(content);
      setSavedContent(content);
      setOpenTabs((prev) => (prev.includes(path) ? prev : [...prev, path]));
    } catch (err) {
      setError(normalizeError(err).message);
    }
  }, []);

  const refreshProjectFiles = useCallback(
    async (proj: ProjectRecord, preserveSelection = true) => {
      try {
        const list = await api.listProjectFiles(proj.id);
        setFiles(list);
        const dirState: Record<string, boolean> = {};
        for (const entry of list) {
          if (entry.is_dir) dirState[entry.path] = true;
        }
        setExpandedDirs((prev) => ({ ...dirState, ...prev }));

        if (!preserveSelection || !selectedFile || !list.some((f) => f.path === selectedFile)) {
          const preferred = templateMap.get(proj.template)?.entry_file;
          const pick =
            (preferred && list.find((f) => !f.is_dir && f.path === preferred)) ??
            list.find((f) => !f.is_dir);
          if (pick) {
            setOpenTabs([pick.path]);
            await handleOpenFile(proj.id, pick.path);
          } else {
            setOpenTabs([]);
            setSelectedFile(null);
            setEditorContent("");
            setSavedContent("");
          }
        }
      } catch (err) {
        setError(normalizeError(err).message);
      }
    },
    [handleOpenFile, selectedFile, templateMap]
  );

  const refreshProjects = useCallback(
    async (preferId?: string) => {
      const [ws, list] = await Promise.all([api.getWorkspaceDir(), api.listProjects()]);
      setWorkspaceDir(ws);
      setProjects(list);
      if (preferId) {
        const match = list.find((p) => p.id === preferId);
        if (match) {
          setActiveProj(match);
          return;
        }
      }
      setActiveProj((prev) => {
        if (prev && list.some((p) => p.id === prev.id)) return prev;
        return list[0] ?? null;
      });
    },
    []
  );

  useEffect(() => {
    void api
      .listProjectTemplates()
      .then(setTemplates)
      .catch(() => {});
    void Promise.all([api.getIntegrationSettings(), api.listConnectedApps()])
      .then(([cfg, appList]) => {
        if (cfg.default_code_editor && cfg.default_code_editor !== "auto") {
          setPreferredEditorId(cfg.default_code_editor);
        } else {
          const firstEd = appList.find((a) => a.category === "editor");
          if (firstEd) setPreferredEditorId(firstEd.id);
        }
      })
      .catch(() => {});
    void refreshProjects(selectedProjectId ?? undefined);
  }, []);

  useEffect(() => {
    if (!selectedProjectId) return;
    const match = projects.find((p) => p.id === selectedProjectId);
    if (match) {
      setActiveProj(match);
      setSelectedProjectId(null);
    } else {
      void refreshProjects(selectedProjectId).then(() => setSelectedProjectId(null));
    }
  }, [selectedProjectId, projects, refreshProjects, setSelectedProjectId]);

  useEffect(() => {
    if (!activeProj) {
      setFiles([]);
      setOpenTabs([]);
      setSelectedFile(null);
      setEditorContent("");
      setSavedContent("");
      setPreviewUrl(null);
      return;
    }
    setPreviewUrl(null);
    setError(null);
    setOpenTabs([]);
    setSelectedFile(null);
    setShowPreview(templateMap.get(activeProj.template)?.supports_preview ?? true);
    void refreshProjectFiles(activeProj, false);
  }, [activeProj?.id]);

  useEffect(() => {
    const unlistenOut = subscribeEvent(events.onProjectCommandOutput, (ev) => {
      if (activeProj && ev.project_id !== activeProj.id) return;
      setLogs((prev) => [...prev.slice(-249), { stream: ev.stream, line: ev.line }]);
      if (ev.dev_url) {
        setPreviewUrl(ev.dev_url);
        setShowPreview(true);
      }
      if (ev.exited) {
        setRunningCmd(null);
      }
    });
    const unlistenCreated = subscribeEvent(events.onProjectCreated, (proj) => {
      void refreshProjects(proj.id).then(() => {
        setActiveProj(proj);
      });
    });
    const unlistenBuild = subscribeEvent(events.onProjectBuildProgress, (ev) => {
      setBuildProgress(ev.message);
      if (ev.stage === "done") {
        setTimeout(() => setBuildProgress(null), 3000);
      }
    });
    return () => {
      unlistenOut();
      unlistenCreated();
      unlistenBuild();
    };
  }, [activeProj?.id, refreshProjects]);

  const handleSaveFile = useCallback(async () => {
    if (!activeProj || !selectedFile) return;
    setError(null);
    try {
      await api.writeProjectFile(activeProj.id, selectedFile, editorContent);
      setSavedContent(editorContent);
      setPreviewNonce((n) => n + 1);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  }, [activeProj, selectedFile, editorContent]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        if (selectedFile) {
          e.preventDefault();
          void handleSaveFile();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectedFile, handleSaveFile]);

  const handleCreateProject = async (name: string, templateId: string) => {
    setError(null);
    try {
      const created = await api.createProject(name, templateId);
      setNewOpen(false);
      await refreshProjects(created.id);
      setActiveProj(created);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleBuildWithAi = async (
    prompt: string,
    templateOverride?: string,
    nameOverride?: string
  ) => {
    if (!prompt.trim() || buildingAi) return;
    setError(null);
    setBuildingAi(true);
    setBuildProgress("Initializing AI project builder...");
    try {
      const result = await api.buildProjectWithAi(
        prompt.trim(),
        templateOverride ?? null,
        nameOverride ?? null
      );
      setNewOpen(false);
      setAiCommand("");
      await refreshProjects(result.project.id);
      setActiveProj(result.project);
      await refreshProjectFiles(result.project, false);
      if (result.preview_url) {
        setPreviewUrl(result.preview_url);
        setShowPreview(true);
      }
      setLogs((prev) => [
        ...prev,
        {
          stream: "system",
          line: `AI built "${result.project.name}" (${result.written_files.length} generated files)`,
        },
      ]);
    } catch (err) {
      setError(normalizeError(err).message);
      setBuildProgress(null);
    } finally {
      setBuildingAi(false);
    }
  };

  const handleCreateFile = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!activeProj || !newFilePath.trim()) return;
    const clean = newFilePath.trim().replace(/^\/+/, "");
    setError(null);
    try {
      await api.writeProjectFile(activeProj.id, clean, "");
      setNewFilePath("");
      setCreatingFile(false);
      await refreshProjectFiles(activeProj, true);
      await handleOpenFile(activeProj.id, clean);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleDeleteFile = async (filePath: string) => {
    if (!activeProj) return;
    setError(null);
    try {
      await api.deleteProjectFile(activeProj.id, filePath);
      const remainingTabs = openTabs.filter((t) => t !== filePath);
      setOpenTabs(remainingTabs);
      if (selectedFile === filePath) {
        const nextTab = remainingTabs[remainingTabs.length - 1] ?? null;
        if (nextTab) {
          await handleOpenFile(activeProj.id, nextTab);
        } else {
          setSelectedFile(null);
          setEditorContent("");
          setSavedContent("");
        }
      }
      await refreshProjectFiles(activeProj, true);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleCloseTab = (tabPath: string) => {
    const remaining = openTabs.filter((t) => t !== tabPath);
    setOpenTabs(remaining);
    if (selectedFile === tabPath) {
      const next = remaining[remaining.length - 1];
      if (next && activeProj) {
        void handleOpenFile(activeProj.id, next);
      } else {
        setSelectedFile(null);
        setEditorContent("");
        setSavedContent("");
      }
    }
  };

  const handleChangeWorkspace = async () => {
    const picked = await openDialog({ directory: true, multiple: false });
    if (typeof picked === "string" && picked) {
      const updated = await api.setWorkspaceDir(picked);
      setWorkspaceDir(updated);
      await refreshProjects();
    }
  };

  const handleOpenInEditor = async () => {
    if (!activeProj || !workspaceDir) return;
    setError(null);
    const sep = workspaceDir.includes("\\") ? "\\" : "/";
    const fullPath = `${workspaceDir.replace(/[\\/]+$/, "")}${sep}${activeProj.rel_path}`;
    try {
      await api.launchConnectedApp(preferredEditorId, fullPath);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleRunCmd = async (command: string) => {
    const trimmed = command.trim();
    if (!activeProj || !trimmed) return;
    setError(null);
    setTerminalOpen(true);
    setRunningCmd(trimmed);
    setLogs((prev) => [...prev, { stream: "cmd", line: `$ ${trimmed}` }]);
    try {
      await api.runProjectCommand(activeProj.id, trimmed);
    } catch (err) {
      setError(normalizeError(err).message);
      setRunningCmd(null);
    }
  };

  const handleStartPreview = async () => {
    if (!activeProj) return;
    setError(null);
    try {
      const url = await api.startPreview(activeProj.id);
      setPreviewUrl(url);
      setShowPreview(true);
      setPreviewNonce((n) => n + 1);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const renderTree = (nodes: FileTreeNode[], depth = 0) =>
    nodes.map((node) => {
      if (node.isDir) {
        const open = expandedDirs[node.path] ?? true;
        return (
          <div key={node.path}>
            <button
              type="button"
              onClick={() =>
                setExpandedDirs((prev) => ({ ...prev, [node.path]: !open }))
              }
              style={{ paddingLeft: `${8 + depth * 12}px` }}
              className="flex w-full items-center gap-1.5 rounded-lg py-1 pr-2 text-left text-muted hover:bg-surface-2/70 hover:text-text"
            >
              {open ? (
                <ChevronDown className="h-3 w-3 shrink-0" />
              ) : (
                <ChevronRight className="h-3 w-3 shrink-0" />
              )}
              <Folder className="h-3.5 w-3.5 shrink-0 text-accent/80" />
              <span className="truncate font-medium">{node.name}</span>
            </button>
            {open && renderTree(node.children, depth + 1)}
          </div>
        );
      }

      const meta = getFileTypeMeta(node.path);
      const active = selectedFile === node.path;
      return (
        <div
          key={node.path}
          style={{ paddingLeft: `${8 + depth * 12}px` }}
          className={`group flex items-center justify-between gap-1 rounded-lg py-1 pr-1.5 ${
            active
              ? "bg-accent/15 text-text"
              : "text-muted hover:bg-surface-2/70 hover:text-text"
          }`}
        >
          <button
            type="button"
            onClick={() => activeProj && void handleOpenFile(activeProj.id, node.path)}
            className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
          >
            <span className={`w-7 shrink-0 font-mono text-[9px] font-semibold ${meta.colorClass}`}>
              {meta.badge}
            </span>
            <span className="truncate">{node.name}</span>
          </button>
          <button
            type="button"
            aria-label={`Delete ${node.path}`}
            onClick={() => void handleDeleteFile(node.path)}
            className="rounded p-0.5 opacity-0 transition-opacity group-hover:opacity-100 hover:text-red-300"
          >
            <Trash2 className="h-3 w-3" />
          </button>
        </div>
      );
    });

  const activeFileMeta = selectedFile ? getFileTypeMeta(selectedFile) : null;
  const lineCount = selectedFile ? editorContent.split("\n").length : 0;

  return (
    <div className="flex h-full flex-col overflow-hidden bg-bg">
      {/* Studio Top Header */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border bg-surface/80 px-4 py-2.5 text-xs">
        <div className="flex min-w-0 items-center gap-2.5">
          <button
            type="button"
            onClick={() => void handleChangeWorkspace()}
            title={workspaceDir || "Change workspace folder"}
            className="inline-flex items-center gap-1.5 rounded-xl border border-border bg-surface-2 px-2.5 py-1.5 text-text hover:border-accent/40"
          >
            <FolderOpen className="h-3.5 w-3.5 text-accent" /> Workspace
          </button>
          <span className="hidden max-w-[220px] truncate font-mono text-[11px] text-muted md:inline">
            {workspaceDir}
          </span>
          {activeProj && (
            <>
              <span className="text-border">/</span>
              <span className="truncate font-semibold text-text">{activeProj.name}</span>
              <span
                className={`rounded-md border px-2 py-0.5 text-[10px] font-medium ${getTemplateBadgeClass(
                  activeProj.template
                )}`}
              >
                {activeTemplateInfo?.label ?? activeProj.template}
              </span>
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {activeProj && (
            <>
              <button
                type="button"
                onClick={() => void handleOpenInEditor()}
                className="inline-flex items-center gap-1.5 rounded-xl border border-border bg-surface-2 px-2.5 py-1.5 text-text hover:border-accent/40"
              >
                <Code2 className="h-3.5 w-3.5 text-accent" /> Open in Editor
              </button>
              <button
                type="button"
                onClick={() => setShowPreview((s) => !s)}
                className={`inline-flex items-center gap-1.5 rounded-xl border px-2.5 py-1.5 ${
                  shouldShowPreview
                    ? "border-accent/40 bg-accent/10 text-accent"
                    : "border-border bg-surface-2 text-muted hover:text-text"
                }`}
              >
                {shouldShowPreview ? <Eye className="h-3.5 w-3.5" /> : <EyeOff className="h-3.5 w-3.5" />}
                Preview
              </button>
            </>
          )}
          <button
            type="button"
            onClick={() => setNewOpen(true)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-3 py-1.5 font-medium text-bg hover:opacity-90"
          >
            <Plus className="h-3.5 w-3.5" /> New Project
          </button>
        </div>
      </header>

      {/* AI Build Bar */}
      <div className="border-b border-border bg-surface/40 px-4 py-2 text-xs">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void handleBuildWithAi(aiCommand);
          }}
          className="flex flex-wrap items-center gap-2"
        >
          <div className="flex flex-1 min-w-[260px] items-center gap-2 rounded-xl border border-border bg-bg px-3 py-1.5 focus-within:border-accent">
            <Sparkles className="h-3.5 w-3.5 shrink-0 text-accent" />
            <input
              type="text"
              value={aiCommand}
              onChange={(e) => setAiCommand(e.target.value)}
              disabled={buildingAi}
              placeholder='Try: "build a habit tracker in react", "build a notes api in python fastapi", "build a json formatter in rust"...'
              className="flex-1 bg-transparent text-xs text-text placeholder:text-muted/60 focus:outline-none"
            />
            {aiCommand.trim() && (
              <span className="shrink-0 rounded-md border border-accent/30 bg-accent/10 px-2 py-0.5 text-[10px] text-accent">
                {guessTemplateLabelFromPrompt(aiCommand)}
              </span>
            )}
          </div>
          <button
            type="submit"
            disabled={buildingAi || !aiCommand.trim()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-3.5 py-1.5 font-medium text-bg hover:opacity-90 disabled:opacity-50"
          >
            <Sparkles className="h-3.5 w-3.5" />
            {buildingAi ? "Building..." : "Build with AI"}
          </button>
          {buildProgress && (
            <span className="text-[11px] text-accent animate-pulse">{buildProgress}</span>
          )}
        </form>
      </div>

      {error && (
        <div className="flex items-center justify-between border-b border-red-500/30 bg-red-500/10 px-4 py-2 text-xs text-red-200">
          <span>{error}</span>
          <button type="button" onClick={() => setError(null)} className="hover:text-white">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {/* Main Studio Body */}
      <div className="flex flex-1 overflow-hidden">
        {/* Left Explorer Sidebar */}
        <aside className="flex w-64 shrink-0 flex-col border-r border-border bg-surface/60">
          <div className="border-b border-border p-2.5 space-y-2">
            <div className="flex items-center gap-1.5 rounded-lg border border-border bg-bg px-2 py-1 text-xs">
              <Search className="h-3 w-3 shrink-0 text-muted" />
              <input
                type="text"
                value={projectSearch}
                onChange={(e) => setProjectSearch(e.target.value)}
                placeholder="Filter projects..."
                className="w-full bg-transparent text-[11px] text-text placeholder:text-muted/60 focus:outline-none"
              />
            </div>

            <div className="max-h-40 space-y-1 overflow-y-auto">
              {filteredProjects.length === 0 ? (
                <div className="px-2 py-3 text-center text-[11px] text-muted">
                  {projects.length === 0 ? "No projects yet." : "No matching projects."}
                </div>
              ) : (
                filteredProjects.map((p) => {
                  const isActive = activeProj?.id === p.id;
                  return (
                    <div
                      key={p.id}
                      className={`group flex items-center justify-between rounded-xl px-2.5 py-1.5 text-xs ${
                        isActive
                          ? "bg-surface-2 text-text ring-1 ring-border"
                          : "text-muted hover:bg-surface-2/60 hover:text-text"
                      }`}
                    >
                      <button
                        type="button"
                        onClick={() => setActiveProj(p)}
                        className="flex min-w-0 flex-1 items-center justify-between gap-2 text-left"
                      >
                        <span className="truncate font-medium">{p.name}</span>
                        <span
                          className={`shrink-0 rounded border px-1.5 py-0.5 text-[9px] ${getTemplateBadgeClass(
                            p.template
                          )}`}
                        >
                          {p.template}
                        </span>
                      </button>
                      <button
                        type="button"
                        aria-label={`Remove project ${p.name}`}
                        onClick={() =>
                          void api.deleteProject(p.id).then(() => {
                            if (activeProj?.id === p.id) setActiveProj(null);
                            void refreshProjects();
                          })
                        }
                        className="ml-1 rounded p-1 opacity-0 group-hover:opacity-100 hover:text-red-300"
                      >
                        <Trash2 className="h-3 w-3" />
                      </button>
                    </div>
                  );
                })
              )}
            </div>
          </div>

          {/* File Explorer Header */}
          <div className="flex items-center justify-between border-b border-border/60 px-3 py-1.5 text-[10px] font-medium uppercase tracking-wider text-muted">
            <span>Explorer</span>
            {activeProj && (
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  title="New file"
                  onClick={() => setCreatingFile((v) => !v)}
                  className="rounded p-1 hover:bg-surface-2 hover:text-text"
                >
                  <FilePlus2 className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  title="Refresh files"
                  onClick={() => void refreshProjectFiles(activeProj, true)}
                  className="rounded p-1 hover:bg-surface-2 hover:text-text"
                >
                  <RefreshCw className="h-3 w-3" />
                </button>
              </div>
            )}
          </div>

          {creatingFile && activeProj && (
            <form onSubmit={(e) => void handleCreateFile(e)} className="border-b border-border p-2">
              <input
                type="text"
                autoFocus
                value={newFilePath}
                onChange={(e) => setNewFilePath(e.target.value)}
                placeholder="src/utils.ts"
                className="w-full rounded-lg border border-accent/60 bg-bg px-2.5 py-1 text-xs text-text focus:outline-none"
              />
            </form>
          )}

          <div className="flex-1 overflow-y-auto p-1.5 text-xs">
            {activeProj ? (
              renderTree(fileTree)
            ) : (
              <div className="p-3 text-[11px] text-muted">Select or build a project above.</div>
            )}
          </div>
        </aside>

        {/* Center Code Studio or Empty Welcome */}
        {!activeProj ? (
          <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
            <div className="max-w-2xl space-y-5">
              <div className="inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs text-accent">
                <Sparkles className="h-3.5 w-3.5" /> Multi-Language Projects Studio
              </div>
              <h2 className="text-xl font-semibold text-text">
                Build &amp; Run Projects in 12 Languages
              </h2>
              <p className="text-xs text-muted">
                Pick a starter below, type <code className="text-text">build ...</code> in Chat or
                the AI Build bar above, or open the template wizard for HTML, React, TypeScript,
                Next.js, Vue 3, Node.js, Python, FastAPI, Rust, Go, Java, or C++.
              </p>

              <div className="grid grid-cols-1 gap-3 text-left sm:grid-cols-2">
                {STARTER_BUILDS.map((s) => (
                  <button
                    key={s.title}
                    type="button"
                    disabled={buildingAi}
                    onClick={() => {
                      setAiCommand(s.prompt);
                      void handleBuildWithAi(s.prompt);
                    }}
                    className="rounded-2xl border border-border bg-surface p-3.5 transition-colors hover:border-accent/50 hover:bg-surface-2 disabled:opacity-50"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-text">{s.title}</span>
                      <span className="rounded border border-accent/30 bg-accent/10 px-1.5 py-0.5 text-[10px] text-accent">
                        {s.stack}
                      </span>
                    </div>
                    <p className="mt-1.5 text-[11px] text-muted">{s.prompt}</p>
                  </button>
                ))}
              </div>

              <div>
                <button
                  type="button"
                  onClick={() => setNewOpen(true)}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-border bg-surface-2 px-4 py-2 text-xs font-medium text-text hover:border-accent/40"
                >
                  <Plus className="h-3.5 w-3.5 text-accent" /> Open Template Wizard
                </button>
              </div>
            </div>
          </div>
        ) : (
          <div className="flex flex-1 flex-col overflow-hidden border-r border-border">
            {/* Multi-tab bar + Editor metadata */}
            <div className="flex items-center justify-between border-b border-border bg-surface/70 px-2 text-xs">
              <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto py-1">
                {openTabs.length === 0 ? (
                  <span className="px-2 py-1 text-muted">No open files</span>
                ) : (
                  openTabs.map((tab) => {
                    const tabMeta = getFileTypeMeta(tab);
                    const active = selectedFile === tab;
                    const tabName = tab.split("/").pop() ?? tab;
                    return (
                      <div
                        key={tab}
                        className={`group flex items-center gap-1.5 rounded-lg px-2.5 py-1 ${
                          active
                            ? "bg-bg text-text border border-border"
                            : "text-muted hover:bg-surface-2 hover:text-text"
                        }`}
                      >
                        <button
                          type="button"
                          onClick={() => void handleOpenFile(activeProj.id, tab)}
                          className="flex items-center gap-1.5"
                        >
                          <span className={`font-mono text-[9px] font-semibold ${tabMeta.colorClass}`}>
                            {tabMeta.badge}
                          </span>
                          <span className="max-w-[140px] truncate">{tabName}</span>
                          {active && isDirty && <span className="text-accent">•</span>}
                        </button>
                        <button
                          type="button"
                          aria-label={`Close ${tab}`}
                          onClick={() => handleCloseTab(tab)}
                          className="rounded p-0.5 opacity-60 hover:bg-surface-2 hover:opacity-100"
                        >
                          <X className="h-2.5 w-2.5" />
                        </button>
                      </div>
                    );
                  })
                )}
              </div>

              <div className="flex shrink-0 items-center gap-2 pl-2">
                {activeFileMeta && (
                  <span className="hidden text-[11px] text-muted sm:inline">
                    {activeFileMeta.languageName} · {lineCount} lines
                  </span>
                )}
                {selectedFile && (
                  <button
                    type="button"
                    disabled={!isDirty}
                    onClick={() => void handleSaveFile()}
                    className="inline-flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-bg hover:opacity-90 disabled:opacity-40"
                  >
                    <Save className="h-3 w-3" /> Save
                  </button>
                )}
              </div>
            </div>

            {selectedFile && (
              <div className="border-b border-border/50 bg-[#0d1117] px-3 py-1 font-mono text-[10px] text-muted/80">
                {selectedFile}
              </div>
            )}

            {/* CodeMirror 6 Editor */}
            <div className="flex-1 overflow-auto bg-[#0d1117]">
              {selectedFile ? (
                <CodeMirror
                  value={editorContent}
                  height="100%"
                  theme="dark"
                  extensions={languageExtensions(selectedFile)}
                  onChange={(val) => setEditorContent(val)}
                />
              ) : (
                <div className="flex h-full items-center justify-center text-xs text-muted">
                  Select a file from Explorer or create a new one.
                </div>
              )}
            </div>

            {/* Integrated Multi-Language Terminal & Quick Actions */}
            <div
              className={`flex shrink-0 flex-col border-t border-border bg-bg ${
                terminalOpen ? "h-48" : "h-9"
              }`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-surface/60 px-3 py-1 text-[11px]">
                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => setTerminalOpen((o) => !o)}
                    className="inline-flex items-center gap-1 font-medium text-text"
                  >
                    <Terminal className="h-3.5 w-3.5 text-accent" />
                    Runner
                    {runningCmd && (
                      <span className="ml-1 rounded bg-emerald-500/15 px-1.5 py-0.5 text-[9px] text-emerald-300">
                        running
                      </span>
                    )}
                  </button>

                  {activeProj.template === "html" ? (
                    <button
                      type="button"
                      onClick={() => void handleStartPreview()}
                      className="inline-flex items-center gap-1 rounded-md bg-accent px-2 py-0.5 text-[10px] font-medium text-bg hover:opacity-90"
                    >
                      <Play className="h-2.5 w-2.5" /> Start Preview
                    </button>
                  ) : (
                    activeTemplateInfo?.quick_commands.map((cmd) => (
                      <button
                        key={cmd}
                        type="button"
                        onClick={() => void handleRunCmd(cmd)}
                        className="rounded-md border border-border bg-surface-2 px-2 py-0.5 font-mono text-[10px] text-text hover:border-accent/40"
                      >
                        {cmd}
                      </button>
                    ))
                  )}

                  {activeProj.template !== "html" && (
                    <button
                      type="button"
                      onClick={() => {
                        void api.stopProjectCommand(activeProj.id);
                        setRunningCmd(null);
                      }}
                      className="inline-flex items-center gap-1 rounded-md border border-border px-2 py-0.5 text-[10px] text-red-300 hover:bg-red-500/10"
                    >
                      <Square className="h-2.5 w-2.5" /> Stop
                    </button>
                  )}
                </div>

                <button
                  type="button"
                  onClick={() => setLogs([])}
                  className="text-muted hover:text-text"
                >
                  Clear
                </button>
              </div>

              {terminalOpen && (
                <>
                  <div className="flex-1 overflow-y-auto p-2.5 font-mono text-[11px] leading-relaxed">
                    {logs.length === 0 ? (
                      <div className="text-muted/70">
                        Ready. Click a quick command above or enter an allow-listed command below
                        (npm, node, python3, pip, pytest, uvicorn, cargo, go, javac, java, g++).
                      </div>
                    ) : (
                      logs.map((entry, idx) => (
                        <div
                          key={idx}
                          className={
                            entry.stream === "cmd"
                              ? "text-accent"
                              : entry.stream === "stderr"
                              ? "text-red-300"
                              : entry.stream === "system"
                              ? "text-emerald-300"
                              : "text-text/90"
                          }
                        >
                          {entry.line}
                        </div>
                      ))
                    )}
                  </div>
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (!customCmd.trim()) return;
                      const toRun = customCmd.trim();
                      setCustomCmd("");
                      void handleRunCmd(toRun);
                    }}
                    className="flex items-center gap-2 border-t border-border/70 px-3 py-1"
                  >
                    <span className="font-mono text-[11px] text-accent">$</span>
                    <input
                      type="text"
                      value={customCmd}
                      onChange={(e) => setCustomCmd(e.target.value)}
                      placeholder="Run command (e.g. python3 main.py, cargo run, npm run build)..."
                      className="flex-1 bg-transparent font-mono text-[11px] text-text placeholder:text-muted/50 focus:outline-none"
                    />
                    <button
                      type="submit"
                      disabled={!customCmd.trim()}
                      className="rounded-md border border-border px-2 py-0.5 text-[10px] text-text hover:bg-surface-2 disabled:opacity-40"
                    >
                      Run
                    </button>
                  </form>
                </>
              )}
            </div>
          </div>
        )}

        {/* Right Live Preview Panel */}
        {activeProj && shouldShowPreview && (
          <div className="flex w-[38%] min-w-[300px] shrink-0 flex-col overflow-hidden bg-surface">
            <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-1.5 text-xs">
              <div className="flex min-w-0 flex-1 items-center gap-1.5 rounded-lg border border-border bg-bg px-2.5 py-1">
                <span className="h-2 w-2 shrink-0 rounded-full bg-emerald-400" />
                <span className="truncate font-mono text-[11px] text-muted">
                  {previewUrl ?? "No active server"}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  title="Desktop viewport"
                  onClick={() => setViewport("desktop")}
                  className={`rounded p-1 ${
                    viewport === "desktop" ? "bg-surface-2 text-accent" : "text-muted hover:text-text"
                  }`}
                >
                  <Monitor className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  title="Tablet viewport"
                  onClick={() => setViewport("tablet")}
                  className={`rounded p-1 ${
                    viewport === "tablet" ? "bg-surface-2 text-accent" : "text-muted hover:text-text"
                  }`}
                >
                  <Tablet className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  title="Mobile viewport"
                  onClick={() => setViewport("mobile")}
                  className={`rounded p-1 ${
                    viewport === "mobile" ? "bg-surface-2 text-accent" : "text-muted hover:text-text"
                  }`}
                >
                  <Smartphone className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  disabled={!previewUrl}
                  onClick={() => setPreviewNonce((n) => n + 1)}
                  title="Reload preview"
                  className="rounded p-1 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-40"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  disabled={!previewUrl}
                  onClick={() => previewUrl && void openUrl(previewUrl)}
                  title="Open in external browser"
                  className="rounded p-1 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-40"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => setShowPreview(false)}
                  title="Hide preview"
                  className="rounded p-1 text-muted hover:bg-surface-2 hover:text-text"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>

            {previewUrl ? (
              <div className="flex flex-1 justify-center overflow-auto bg-[#0b0b0c] p-2">
                <iframe
                  key={`${previewUrl}-${previewNonce}`}
                  src={previewUrl}
                  title="Project Preview"
                  className={`h-full rounded-lg border border-border bg-white shadow-lg transition-all ${
                    viewport === "mobile"
                      ? "w-[390px]"
                      : viewport === "tablet"
                      ? "w-[768px]"
                      : "w-full"
                  }`}
                />
              </div>
            ) : (
              <div className="flex flex-1 items-center justify-center p-6 text-center text-xs text-muted">
                {activeProj.template === "html"
                  ? 'Click "Start Preview" in the Runner bar to view your HTML site.'
                  : `Run "${
                      activeTemplateInfo?.quick_commands[0] ?? "npm install"
                    }" then start the dev server to launch live preview.`}
              </div>
            )}
          </div>
        )}
      </div>

      <NewProjectModal
        open={newOpen}
        templates={templates}
        busy={buildingAi}
        onClose={() => setNewOpen(false)}
        onCreateBlank={handleCreateProject}
        onBuildWithAi={(prompt, tmpl, name) => handleBuildWithAi(prompt, tmpl, name)}
      />
    </div>
  );
}
