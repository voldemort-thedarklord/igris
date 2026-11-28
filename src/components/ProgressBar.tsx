interface ProgressBarProps {
  value: number | null;
  label?: string;
  sublabel?: string;
}

export function ProgressBar({ value, label, sublabel }: ProgressBarProps) {
  const pct = value !== null ? Math.max(0, Math.min(100, Math.round(value))) : null;

  return (
    <div className="space-y-1.5">
      {(label || sublabel) && (
        <div className="flex items-center justify-between text-xs">
          <span className="text-text">{label}</span>
          <span className="text-muted">{sublabel ?? (pct !== null ? `${pct}%` : "Working...")}</span>
        </div>
      )}
      <div className="h-2 w-full overflow-hidden rounded-full bg-surface-2">
        {pct !== null ? (
          <div
            className="h-full rounded-full bg-accent transition-[width] duration-150 ease-out"
            style={{ width: `${pct}%` }}
          />
        ) : (
          <div className="h-full w-1/3 animate-pulse rounded-full bg-accent/70" />
        )}
      </div>
    </div>
  );
}
