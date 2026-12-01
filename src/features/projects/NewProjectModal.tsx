import { useMemo, useState } from "react";
import { Sparkles, Check } from "lucide-react";
import { Modal } from "../../components/Modal";
import { getTemplateBadgeClass } from "./projectMeta";
import type { ProjectTemplateInfo } from "../../bindings/ProjectTemplateInfo";

interface NewProjectModalProps {
  open: boolean;
  templates: ProjectTemplateInfo[];
  busy: boolean;
  onClose: () => void;
  onCreateBlank: (name: string, templateId: string) => Promise<void>;
  onBuildWithAi: (prompt: string, templateId: string, name: string) => Promise<void>;
}

const CATEGORIES = [
  { id: "all", label: "All Stacks" },
  { id: "web", label: "Web UI" },
  { id: "fullstack", label: "Full-Stack" },
  { id: "backend", label: "Backend / API" },
  { id: "systems", label: "Systems" },
  { id: "general", label: "General" },
] as const;

function slugPreview(name: string): string {
  const s = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return s || "igris-project";
}

export function NewProjectModal({
  open,
  templates,
  busy,
  onClose,
  onCreateBlank,
  onBuildWithAi,
}: NewProjectModalProps) {
  const [category, setCategory] = useState<string>("all");
  const [selectedTemplate, setSelectedTemplate] = useState<string>("react-ts");
  const [name, setName] = useState("");
  const [aiPrompt, setAiPrompt] = useState("");

  const filteredTemplates = useMemo(() => {
    if (category === "all") return templates;
    return templates.filter((t) => t.category === category);
  }, [category, templates]);

  const effectiveTemplate = useMemo(() => {
    if (templates.some((t) => t.id === selectedTemplate)) return selectedTemplate;
    return templates[0]?.id ?? "html";
  }, [selectedTemplate, templates]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || busy) return;
    if (aiPrompt.trim()) {
      await onBuildWithAi(aiPrompt.trim(), effectiveTemplate, name.trim());
    } else {
      await onCreateBlank(name.trim(), effectiveTemplate);
    }
    setName("");
    setAiPrompt("");
  };

  return (
    <Modal open={open} onClose={onClose} title="Create New Project" maxWidthClass="max-w-3xl">
      <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4 text-xs">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div>
            <label className="mb-1 block text-muted" htmlFor="new-proj-name">
              Project name
            </label>
            <input
              id="new-proj-name"
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="e.g. analytics-dashboard"
              className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text focus:outline-none"
            />
          </div>
          <div className="flex flex-col justify-end">
            <div className="rounded-xl border border-border/70 bg-bg/60 px-3 py-2 text-[11px] text-muted">
              Folder slug:{" "}
              <span className="font-mono text-text">{slugPreview(name)}</span>
            </div>
          </div>
        </div>

        <div className="space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="font-medium text-text">Choose Language / Framework</span>
            <div className="flex flex-wrap gap-1">
              {CATEGORIES.map((cat) => (
                <button
                  key={cat.id}
                  type="button"
                  onClick={() => setCategory(cat.id)}
                  className={`rounded-lg px-2.5 py-1 text-[11px] transition-colors ${
                    category === cat.id
                      ? "bg-accent text-bg font-medium"
                      : "bg-surface-2 text-muted hover:text-text"
                  }`}
                >
                  {cat.label}
                </button>
              ))}
            </div>
          </div>

          <div className="grid max-h-64 grid-cols-1 gap-2 overflow-y-auto pr-1 sm:grid-cols-2 lg:grid-cols-3">
            {filteredTemplates.map((t) => {
              const active = effectiveTemplate === t.id;
              return (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setSelectedTemplate(t.id)}
                  className={`flex flex-col justify-between rounded-xl border p-3 text-left transition-all ${
                    active
                      ? "border-accent bg-accent/10 shadow-xs"
                      : "border-border bg-surface-2/60 hover:border-border/80 hover:bg-surface-2"
                  }`}
                >
                  <div>
                    <div className="flex items-center justify-between gap-1.5">
                      <span className="font-medium text-text">{t.label}</span>
                      {active && <Check className="h-3.5 w-3.5 shrink-0 text-accent" />}
                    </div>
                    <div className="mt-1 flex items-center gap-1.5">
                      <span
                        className={`rounded-md border px-1.5 py-0.5 text-[10px] ${getTemplateBadgeClass(
                          t.id
                        )}`}
                      >
                        {t.language}
                      </span>
                    </div>
                    <p className="mt-2 line-clamp-2 text-[11px] text-muted">{t.description}</p>
                  </div>
                </button>
              );
            })}
          </div>
        </div>

        <div className="space-y-1.5 rounded-xl border border-border bg-surface-2/50 p-3">
          <label
            htmlFor="new-proj-ai-prompt"
            className="flex items-center gap-1.5 font-medium text-text"
          >
            <Sparkles className="h-3.5 w-3.5 text-accent" />
            Build with Igris AI <span className="font-normal text-muted">(optional)</span>
          </label>
          <textarea
            id="new-proj-ai-prompt"
            rows={2}
            value={aiPrompt}
            onChange={(e) => setAiPrompt(e.target.value)}
            placeholder="Describe what to generate (e.g. Dark SaaS pricing page with interactive billing toggle). Leave empty to create the clean starter template."
            className="w-full resize-none rounded-xl border border-border bg-bg px-3 py-2 text-xs text-text placeholder:text-muted/60 focus:outline-none"
          />
        </div>

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-xl border border-border px-4 py-2 text-text hover:bg-surface-2 disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={busy || !name.trim()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90 disabled:opacity-50"
          >
            {aiPrompt.trim() ? <Sparkles className="h-3.5 w-3.5" /> : null}
            {busy
              ? "Building project..."
              : aiPrompt.trim()
              ? "Generate with AI"
              : "Create starter project"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
