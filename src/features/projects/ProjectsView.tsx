import { useEffect, useState } from "react";
import CodeMirror from "@uiw/react-codemirror";
import { html } from "@codemirror/lang-html";
import { css } from "@codemirror/lang-css";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { markdown } from "@codemirror/lang-markdown";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ExternalLink,
  FileCode,
  Folder,
  FolderOpen,
  Play,
  Plus,
  RefreshCw,
  Save,
  Square,
  Terminal,
  Trash2,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events } from "../../lib/events";
import { Modal } from "../../components/Modal";
import type { ProjectRecord } from "../../bindings/ProjectRecord";
import type { ProjectFileEntry } from "../../bindings/ProjectFileEntry";

function languageExtensions(filePath: string) {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".html") || lower.endsWith(".htm")) return [html()];
  if (lower.endsWith(".css")) return [css()];
  if (lower.endsWith(".json")) return [json()];
  if (lower.endsWith(".md")) return [markdown()];
  if (
    lower.endsWith(".js") ||
    lower.endsWith(".jsx") ||
    lower.endsWith(".mjs") ||
    lower.endsWith(".ts") ||
    lower.endsWith(".tsx")
  ) {
    return [javascript({ jsx: true, typescript: lower.endsWith(".ts") || lower.endsWith(".tsx") })];
  }
  return [];
}

export function ProjectsView() {
  const [workspaceDir, setWorkspaceDir] = useState("");
  const [projects, setProjects] = useState<ProjectRecord[]>([]);
  const [activeProj, setActiveProj] = useState<ProjectRecord | null>(null);
  const [files, setFiles] = useState<ProjectFileEntry[]>([]);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [editorContent, setEditorContent] = useState("");
  const [savedContent, setSavedContent] = useState("");
  const [logs, setLogs] = useState<string[]>([]);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewNonce, setPreviewNonce] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const [newOpen, setNewOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const [newTemplate, setNewTemplate] = useState<"html" | "react-vite" | "nextjs">("html");

  const isDirty = selectedFile !== null && editorContent !== savedContent;

  const refreshProjects = async () => {
    const [ws, list] = await Promise.all([api.getWorkspaceDir(), api.listProjects()]);
    setWorkspaceDir(ws);
    setProjects(list);
    if (!activeProj && list.length > 0) {
      setActiveProj(list[0]);
    }
  };

  useEffect(() => {
    void refreshProjects();
  }, []);

  useEffect(() => {
    if (!activeProj) {
      setFiles([]);
      setSelectedFile(null);
      setEditorContent("");
      setSavedContent("");
      setPreviewUrl(null);
      return;
    }
    setPreviewUrl(null);
    setError(null);
    void api.listProjectFiles(activeProj.id).then((list) => {
      setFiles(list);
      const firstFile = list.find((f) => !f.is_dir);
      if (firstFile) {
        void handleOpenFile(activeProj.id, firstFile.path);
      } else {
        setSelectedFile(null);
        setEditorContent("");
        setSavedContent("");
      }
    });
  }, [activeProj?.id]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void events
      .onProjectCommandOutput((ev) => {
        if (activeProj && ev.project_id !== activeProj.id) return;
        setLogs((prev) => [...prev.slice(-199), `[${ev.stream}] ${ev.line}`]);
        if (ev.dev_url) {
          setPreviewUrl(ev.dev_url);
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  }, [activeProj?.id]);

  const handleOpenFile = async (projectId: string, path: string) => {
    setError(null);
    const content = await api.readProjectFile(projectId, path);
    setSelectedFile(path);
    setEditorContent(content);
    setSavedContent(content);
  };

  const handleSaveFile = async () => {
    if (!activeProj || !selectedFile) return;
    setError(null);
    await api.writeProjectFile(activeProj.id, selectedFile, editorContent);
    setSavedContent(editorContent);
    setPreviewNonce((n) => n + 1);
  };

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
  }, [activeProj, selectedFile, editorContent]);

  const handleCreateProject = async () => {
    if (!newName.trim()) return;
    setError(null);
    try {
      const created = await api.createProject(newName.trim(), newTemplate);
      setNewOpen(false);
      setNewName("");
      await refreshProjects();
      setActiveProj(created);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleChangeWorkspace = async () => {
    const picked = await openDialog({ directory: true, multiple: false });
    if (typeof picked === "string" && picked) {
      const updated = await api.setWorkspaceDir(picked);
      setWorkspaceDir(updated);
    }
  };

  const handleRunCmd = async (command: string) => {
    if (!activeProj) return;
    setError(null);
    setLogs((prev) => [...prev, `$ ${command}`]);
    try {
      await api.runProjectCommand(activeProj.id, command);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const handleStartPreview = async () => {
    if (!activeProj) return;
    setError(null);
    try {
      const url = await api.startPreview(activeProj.id);
      setPreviewUrl(url);
      setPreviewNonce((n) => n + 1);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Top workspace & command bar */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border px-5 py-3 text-xs">
        <div className="flex items-center gap-2 min-w-0">
          <button
            type="button"
            onClick={() => void handleChangeWorkspace()}
            title="Change workspace folder"
            className="inline-flex items-center gap-1.5 rounded-xl border border-border px-2.5 py-1.5 text-muted hover:bg-surface-2 hover:text-text"
          >
            <FolderOpen className="h-3.5 w-3.5" /> Workspace
          </button>
          <span className="truncate text-[11px] text-muted">{workspaceDir}</span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {activeProj && (
            <>
              {activeProj.template !== "html" && (
                <>
                  <button
                    type="button"
                    onClick={() => void handleRunCmd("npm install")}
                    className="rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
                  >
                    npm install
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRunCmd("npm run dev")}
                    className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
                  >
                    <Play className="h-3 w-3" /> npm run dev
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRunCmd("npm run build")}
                    className="rounded-lg border border-border px-2.5 py-1 text-text hover:bg-surface-2"
                  >
                    npm run build
                  </button>
                  <button
                    type="button"
                    onClick={() => void api.stopProjectCommand(activeProj.id)}
                    className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-red-300 hover:bg-red-500/10"
                  >
                    <Square className="h-3 w-3" /> Stop
                  </button>
                </>
              )}
              {activeProj.template === "html" && (
                <button
                  type="button"
                  onClick={() => void handleStartPreview()}
                  className="inline-flex items-center gap-1 rounded-lg bg-accent px-3 py-1 font-medium text-bg hover:opacity-90"
                >
                  <Play className="h-3 w-3" /> Start Preview
                </button>
              )}
            </>
          )}
          <button
            type="button"
            onClick={() => setNewOpen(true)}
            className="inline-flex items-center gap-1 rounded-xl bg-accent px-3 py-1.5 font-medium text-bg hover:opacity-90"
          >
            <Plus className="h-3.5 w-3.5" /> New project
          </button>
        </div>
      </header>

      {error && (
        <div className="border-b border-red-500/30 bg-red-500/10 px-5 py-2 text-xs text-red-200">
          {error}
        </div>
      )}

      <div className="flex flex-1 overflow-hidden">
        {/* Projects & file tree */}
        <aside className="flex w-64 shrink-0 flex-col border-r border-border bg-surface/60">
          <div className="border-b border-border p-2 space-y-1 max-h-44 overflow-y-auto">
            {projects.length === 0 ? (
              <div className="p-3 text-xs text-muted">No projects yet.</div>
            ) : (
              projects.map((p) => (
                <div
                  key={p.id}
                  className={`group flex items-center justify-between rounded-xl px-2.5 py-1.5 text-xs ${
                    activeProj?.id === p.id
                      ? "bg-surface-2 text-text"
                      : "text-muted hover:bg-surface-2/60"
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => setActiveProj(p)}
                    className="flex-1 truncate text-left"
                  >
                    <span className="font-medium">{p.name}</span>
                    <span className="ml-1.5 text-[10px] text-muted">({p.template})</span>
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
                    className="rounded p-1 opacity-0 group-hover:opacity-100 hover:text-red-300"
                  >
                    <Trash2 className="h-3 w-3" />
                  </button>
                </div>
              ))
            )}
          </div>

          <div className="flex-1 overflow-y-auto p-2 space-y-0.5 text-xs">
            <div className="px-2 py-1 text-[10px] font-medium uppercase tracking-wider text-muted">
              Files
            </div>
            {files.map((f) => (
              <button
                key={f.path}
                type="button"
                disabled={f.is_dir}
                onClick={() => activeProj && void handleOpenFile(activeProj.id, f.path)}
                className={`flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left ${
                  selectedFile === f.path
                    ? "bg-accent/15 text-accent"
                    : f.is_dir
                    ? "text-muted/80 cursor-default"
                    : "text-muted hover:bg-surface-2 hover:text-text"
                }`}
              >
                {f.is_dir ? (
                  <Folder className="h-3.5 w-3.5 shrink-0" />
                ) : (
                  <FileCode className="h-3.5 w-3.5 shrink-0" />
                )}
                <span className="truncate">{f.path}</span>
              </button>
            ))}
          </div>
        </aside>

        {/* CodeMirror editor + terminal */}
        <div className="flex flex-1 flex-col overflow-hidden border-r border-border">
          <div className="flex items-center justify-between border-b border-border px-4 py-2 text-xs">
            <span className="font-mono text-muted">
              {selectedFile ?? "No file selected"}
              {isDirty ? " • modified" : ""}
            </span>
            {selectedFile && (
              <button
                type="button"
                disabled={!isDirty}
                onClick={() => void handleSaveFile()}
                className="inline-flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-bg hover:opacity-90 disabled:opacity-40"
              >
                <Save className="h-3 w-3" /> Save (Ctrl+S)
              </button>
            )}
          </div>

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
                Create or select a project file to edit.
              </div>
            )}
          </div>

          <div className="h-36 shrink-0 border-t border-border bg-bg flex flex-col">
            <div className="flex items-center justify-between border-b border-border px-3 py-1 text-[11px] text-muted">
              <span className="inline-flex items-center gap-1.5">
                <Terminal className="h-3 w-3" /> Command Output
              </span>
              <button
                type="button"
                onClick={() => setLogs([])}
                className="hover:text-text"
              >
                Clear
              </button>
            </div>
            <pre className="flex-1 overflow-y-auto p-2.5 font-mono text-[11px] text-muted">
              {logs.length === 0 ? "Ready." : logs.join("\n")}
            </pre>
          </div>
        </div>

        {/* Live preview pane */}
        <div className="flex w-[38%] shrink-0 flex-col overflow-hidden bg-surface">
          <div className="flex items-center justify-between border-b border-border px-3 py-2 text-xs">
            <span className="truncate text-muted">
              {previewUrl ?? "Preview"}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                disabled={!previewUrl}
                onClick={() => setPreviewNonce((n) => n + 1)}
                title="Reload preview"
                className="rounded-lg p-1 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-40"
              >
                <RefreshCw className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                disabled={!previewUrl}
                onClick={() => previewUrl && void openUrl(previewUrl)}
                title="Open in browser"
                className="rounded-lg p-1 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-40"
              >
                <ExternalLink className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          {previewUrl ? (
            <iframe
              key={`${previewUrl}-${previewNonce}`}
              src={previewUrl}
              title="Project Preview"
              className="flex-1 w-full bg-white"
            />
          ) : (
            <div className="flex flex-1 items-center justify-center p-6 text-center text-xs text-muted">
              {activeProj?.template === "html"
                ? 'Click "Start Preview" to view your HTML site.'
                : 'Run "npm install" then "npm run dev" to preview your app.'}
            </div>
          )}
        </div>
      </div>

      <Modal open={newOpen} onClose={() => setNewOpen(false)} title="New Web Project">
        <div className="space-y-4 text-xs">
          <div>
            <label className="mb-1 block text-muted" htmlFor="proj-name">
              Project name
            </label>
            <input
              id="proj-name"
              type="text"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder="my-landing-page"
              className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
          </div>

          <div>
            <span className="mb-1.5 block text-muted">Template</span>
            <div className="grid grid-cols-3 gap-2">
              {(
                [
                  { id: "html", label: "HTML/CSS/JS" },
                  { id: "react-vite", label: "React + Vite" },
                  { id: "nextjs", label: "Next.js" },
                ] as const
              ).map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setNewTemplate(t.id)}
                  className={`rounded-xl border px-3 py-2.5 text-center ${
                    newTemplate === t.id
                      ? "border-accent bg-accent/15 text-accent"
                      : "border-border bg-surface-2 text-muted hover:text-text"
                  }`}
                >
                  {t.label}
                </button>
              ))}
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setNewOpen(false)}
              className="rounded-xl border border-border px-4 py-2 text-text hover:bg-surface-2"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => void handleCreateProject()}
              className="rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90"
            >
              Create project
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
