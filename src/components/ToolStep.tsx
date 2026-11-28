import { useState } from "react";
import { CheckCircle2, ChevronDown, ChevronRight, Loader2, ShieldAlert, Wrench } from "lucide-react";

export interface ToolStepData {
  id: string;
  toolName: string;
  args: unknown;
  result?: string;
  status: "running" | "approval" | "done" | "denied";
}

export function ToolStep({ step }: { step: ToolStepData }) {
  const [open, setOpen] = useState(false);

  return (
    <div className="my-1.5 rounded-xl border border-border bg-surface-2/70 text-xs">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="flex w-full items-center justify-between px-3 py-2 text-left hover:bg-surface-2"
      >
        <div className="flex items-center gap-2">
          {open ? (
            <ChevronDown className="h-3.5 w-3.5 text-muted" />
          ) : (
            <ChevronRight className="h-3.5 w-3.5 text-muted" />
          )}
          <Wrench className="h-3.5 w-3.5 text-accent" />
          <span className="font-medium text-text">{step.toolName}</span>
        </div>
        <span className="inline-flex items-center gap-1 text-[11px] text-muted">
          {step.status === "running" && (
            <>
              <Loader2 className="h-3 w-3 animate-spin text-accent" /> Running
            </>
          )}
          {step.status === "approval" && (
            <>
              <ShieldAlert className="h-3 w-3 text-amber-300" /> Needs approval
            </>
          )}
          {step.status === "done" && (
            <>
              <CheckCircle2 className="h-3 w-3 text-emerald-400" /> Done
            </>
          )}
          {step.status === "denied" && (
            <span className="text-red-300">Denied</span>
          )}
        </span>
      </button>

      {open && (
        <div className="space-y-2 border-t border-border px-3 py-2.5 text-[11px]">
          <div>
            <div className="mb-1 text-muted">Arguments</div>
            <pre className="overflow-x-auto rounded-lg bg-bg p-2 text-text">
              {JSON.stringify(step.args ?? {}, null, 2)}
            </pre>
          </div>
          {step.result !== undefined && (
            <div>
              <div className="mb-1 text-muted">Result</div>
              <pre className="max-h-48 overflow-auto rounded-lg bg-bg p-2 whitespace-pre-wrap text-muted">
                {step.result}
              </pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
