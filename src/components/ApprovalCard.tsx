import { useState } from "react";
import { Check, Pencil, ShieldAlert, X } from "lucide-react";
import type { ToolRisk } from "../bindings/ToolRisk";

export interface PendingApproval {
  approvalId: string;
  toolName: string;
  args: unknown;
  risk: ToolRisk;
  summary: string;
}

interface ApprovalCardProps {
  approval: PendingApproval;
  onApprove: (approvalId: string, editedArgs?: unknown) => void;
  onDeny: (approvalId: string) => void;
}

export function ApprovalCard({ approval, onApprove, onDeny }: ApprovalCardProps) {
  const [editing, setEditing] = useState(false);
  const [draftJson, setDraftJson] = useState(() =>
    JSON.stringify(approval.args ?? {}, null, 2)
  );
  const [jsonError, setJsonError] = useState<string | null>(null);

  const handleApprove = () => {
    if (!editing) {
      onApprove(approval.approvalId);
      return;
    }
    try {
      const parsed = JSON.parse(draftJson);
      setJsonError(null);
      onApprove(approval.approvalId, parsed);
    } catch (err) {
      setJsonError(err instanceof Error ? err.message : "Invalid JSON");
    }
  };

  return (
    <div
      role="region"
      aria-label={`Approval required for ${approval.toolName}`}
      className="my-2 rounded-2xl border border-amber-500/40 bg-surface p-4 text-xs"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-start gap-2.5">
          <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-amber-300" />
          <div>
            <div className="flex items-center gap-2">
              <span className="font-medium text-text">{approval.summary}</span>
              <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[10px] font-medium text-amber-300">
                {approval.risk}
              </span>
            </div>
            <div className="mt-0.5 text-muted">
              Tool: <code>{approval.toolName}</code>
            </div>
          </div>
        </div>
      </div>

      {editing ? (
        <div className="mt-3 space-y-1.5">
          <textarea
            aria-label="Edit arguments JSON"
            value={draftJson}
            onChange={(e) => setDraftJson(e.target.value)}
            rows={5}
            className="w-full rounded-xl border border-border bg-bg p-2.5 font-mono text-[11px] text-text"
          />
          {jsonError && <div className="text-[11px] text-red-300">{jsonError}</div>}
        </div>
      ) : (
        <pre className="mt-3 max-h-36 overflow-auto rounded-xl bg-bg p-2.5 font-mono text-[11px] text-muted">
          {JSON.stringify(approval.args ?? {}, null, 2)}
        </pre>
      )}

      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={handleApprove}
          className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-3.5 py-1.5 text-xs font-medium text-bg hover:opacity-90"
        >
          <Check className="h-3.5 w-3.5" />
          {editing ? "Save & Approve" : "Approve"}
        </button>
        <button
          type="button"
          onClick={() => {
            setEditing((e) => !e);
            setJsonError(null);
          }}
          className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
        >
          <Pencil className="h-3.5 w-3.5" />
          {editing ? "Cancel edit" : "Edit"}
        </button>
        <button
          type="button"
          onClick={() => onDeny(approval.approvalId)}
          className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-red-300 hover:bg-red-500/10"
        >
          <X className="h-3.5 w-3.5" />
          Deny
        </button>
      </div>
    </div>
  );
}
