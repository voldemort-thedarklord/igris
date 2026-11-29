import { useEffect, useState } from "react";
import { Check, Download, RefreshCw, Trash2 } from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { events } from "../../lib/events";
import { formatBytes } from "../../lib/format";
import { ProgressBar } from "../../components/ProgressBar";
import { Modal } from "../../components/Modal";
import { DarkSelect } from "../../components/DarkSelect";
import type { InstalledModel } from "../../bindings/InstalledModel";
import type { CatalogModel } from "../../bindings/CatalogModel";

interface ModelsSettingsProps {
  activeModel: string | null;
  onActiveChanged: () => Promise<void>;
}

export function ModelsSettings({ activeModel, onActiveChanged }: ModelsSettingsProps) {
  const [models, setModels] = useState<InstalledModel[]>([]);
  const [catalog, setCatalog] = useState<CatalogModel[]>([]);
  const [pullTag, setPullTag] = useState("qwen2.5:3b");
  const [pulling, setPulling] = useState(false);
  const [pullStatus, setPullStatus] = useState("");
  const [pullPct, setPullPct] = useState<number | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = async () => {
    setError(null);
    try {
      const [inst, cat] = await Promise.all([
        api.listInstalledModels(),
        api.getModelCatalog(),
      ]);
      setModels(inst);
      setCatalog(cat);
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  useEffect(() => {
    void refresh();
    let unlisten: (() => void) | undefined;
    void events
      .onPullProgress((ev) => {
        setPullStatus(ev.status);
        if (ev.completed !== null && ev.total && ev.total > 0) {
          setPullPct((ev.completed / ev.total) * 100);
        } else {
          setPullPct(null);
        }
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => unlisten?.();
  }, []);

  const handleSetActive = async (name: string) => {
    await api.setSetting("active_model", name);
    await onActiveChanged();
  };

  const handlePull = async () => {
    const tag = pullTag.trim();
    if (!tag) return;
    setPulling(true);
    setError(null);
    setPullPct(null);
    setPullStatus(`Pulling ${tag}...`);
    try {
      await api.pullModel(tag);
      await refresh();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setPulling(false);
    }
  };

  const handleDelete = async () => {
    if (!deleteTarget) return;
    try {
      await api.deleteModel(deleteTarget);
      setDeleteTarget(null);
      await refresh();
      await onActiveChanged();
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  return (
    <section className="rounded-2xl border border-border bg-surface p-5 space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="text-sm font-medium text-text">Local Models</h2>
          <p className="text-xs text-muted">
            Switch, download, or remove Ollama models stored on your machine.
          </p>
        </div>
        <button
          type="button"
          onClick={() => void refresh()}
          className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
        >
          <RefreshCw className="h-3.5 w-3.5" />
          Refresh
        </button>
      </div>

      {error && (
        <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-3 text-xs text-red-200">
          {error}
        </div>
      )}

      <div className="space-y-2">
        {models.length === 0 ? (
          <p className="text-xs text-muted">No installed Ollama models detected.</p>
        ) : (
          models.map((m) => {
            const isActive = activeModel === m.name;
            return (
              <div
                key={m.name}
                className="flex items-center justify-between rounded-xl border border-border bg-surface-2 px-4 py-3 text-xs"
              >
                <div>
                  <div className="flex items-center gap-2">
                    <span className="font-medium text-text">{m.name}</span>
                    {isActive && (
                      <span className="rounded-full bg-accent/20 px-2 py-0.5 text-[10px] font-medium text-accent">
                        Active
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 text-muted">
                    {formatBytes(m.size)}
                    {m.parameter_size ? ` · ${m.parameter_size}` : ""}
                    {m.quantization_level ? ` · ${m.quantization_level}` : ""}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  {!isActive && (
                    <button
                      type="button"
                      onClick={() => void handleSetActive(m.name)}
                      className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-text hover:bg-bg"
                    >
                      <Check className="h-3 w-3" /> Use
                    </button>
                  )}
                  <button
                    type="button"
                    aria-label={`Delete ${m.name}`}
                    onClick={() => setDeleteTarget(m.name)}
                    className="rounded-lg p-1.5 text-muted hover:bg-red-500/15 hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

      <div className="border-t border-border pt-4 space-y-3">
        {catalog.length > 0 && (
          <div className="flex items-center gap-2 text-xs">
            <span className="text-muted shrink-0">Catalog:</span>
            <DarkSelect
              ariaLabel="Pick recommended Ollama model"
              value={catalog.some((c) => c.tag === pullTag) ? pullTag : ""}
              placeholder="Pick from catalog..."
              onChange={(val) => setPullTag(val)}
              options={catalog.map((c) => ({
                value: c.tag,
                label: c.label,
                sublabel: `${c.tag} · ${formatBytes(c.approx_size_bytes)}`,
              }))}
              className="flex-1"
            />
          </div>
        )}
        <div className="flex gap-2">
          <input
            type="text"
            value={pullTag}
            onChange={(e) => setPullTag(e.target.value)}
            placeholder="Model tag (e.g. qwen2.5:7b)"
            className="flex-1 rounded-xl border border-border bg-surface-2 px-3 py-2 text-xs text-text"
          />
          {pulling ? (
            <button
              type="button"
              onClick={() => void api.cancelPull()}
              className="rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2"
            >
              Cancel
            </button>
          ) : (
            <button
              type="button"
              onClick={() => void handlePull()}
              className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-4 py-2 text-xs font-medium text-bg hover:opacity-90"
            >
              <Download className="h-3.5 w-3.5" /> Pull
            </button>
          )}
        </div>

        {pulling && <ProgressBar value={pullPct} label={pullStatus} />}
      </div>

      <Modal
        open={Boolean(deleteTarget)}
        onClose={() => setDeleteTarget(null)}
        title="Delete local model"
      >
        <p className="text-xs text-muted">
          Are you sure you want to remove <code>{deleteTarget}</code> from Ollama? You can
          re-download it anytime.
        </p>
        <div className="mt-5 flex justify-end gap-2">
          <button
            type="button"
            onClick={() => setDeleteTarget(null)}
            className="rounded-xl border border-border px-4 py-2 text-xs text-text hover:bg-surface-2"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={() => void handleDelete()}
            className="rounded-xl bg-red-500 px-4 py-2 text-xs font-medium text-white hover:opacity-90"
          >
            Delete
          </button>
        </div>
      </Modal>
    </section>
  );
}
