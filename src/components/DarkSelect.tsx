import { useEffect, useId, useRef, useState } from "react";
import { Check, ChevronDown } from "lucide-react";

export interface DarkSelectOption {
  value: string;
  label: string;
  sublabel?: string;
}

interface DarkSelectProps {
  id?: string;
  ariaLabel?: string;
  value: string;
  options: DarkSelectOption[];
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  compact?: boolean;
  align?: "left" | "right";
  className?: string;
  onOpen?: () => void;
}

export function DarkSelect({
  id,
  ariaLabel,
  value,
  options,
  onChange,
  placeholder = "Select...",
  disabled = false,
  compact = false,
  align = "left",
  className = "",
  onOpen,
}: DarkSelectProps) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const listId = useId();

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const selected = options.find((o) => o.value === value);

  const handleToggle = () => {
    if (disabled) return;
    const next = !open;
    setOpen(next);
    if (next) {
      onOpen?.();
    }
  };

  return (
    <div ref={rootRef} className={`relative ${className}`}>
      <button
        id={id}
        type="button"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        disabled={disabled}
        onClick={handleToggle}
        className={
          compact
            ? "inline-flex w-full items-center justify-between gap-1.5 rounded-lg bg-transparent py-0.5 text-left text-[11px] text-text outline-none transition-colors hover:text-accent disabled:cursor-not-allowed disabled:opacity-50"
            : "flex w-full items-center justify-between gap-2 rounded-xl border border-border bg-surface-2 px-3 py-2 text-left text-xs text-text transition-colors hover:border-[#36363c] disabled:cursor-not-allowed disabled:opacity-50"
        }
      >
        <span className={`truncate ${selected ? "text-text" : "text-muted"}`}>
          {selected ? selected.label : placeholder}
        </span>
        <ChevronDown
          className={`h-3.5 w-3.5 shrink-0 text-muted transition-transform ${
            open ? "rotate-180" : ""
          }`}
        />
      </button>

      {open && (
        <div
          id={listId}
          role="listbox"
          className={`absolute z-50 mt-1.5 max-h-64 min-w-[210px] w-full overflow-y-auto rounded-xl border border-border bg-surface p-1 shadow-2xl ${
            align === "right" ? "right-0" : "left-0"
          }`}
        >
          {options.length === 0 ? (
            <div className="px-3 py-2 text-[11px] text-muted">{placeholder}</div>
          ) : (
            options.map((opt) => {
              const active = opt.value === value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="option"
                  aria-selected={active}
                  onClick={() => {
                    onChange(opt.value);
                    setOpen(false);
                  }}
                  className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-xs transition-colors ${
                    active
                      ? "bg-accent/15 text-accent"
                      : "text-text hover:bg-surface-2"
                  }`}
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium">{opt.label}</div>
                    {opt.sublabel && (
                      <div className="truncate text-[10px] text-muted">{opt.sublabel}</div>
                    )}
                  </div>
                  {active && <Check className="h-3.5 w-3.5 shrink-0 text-accent" />}
                </button>
              );
            })
          )}
        </div>
      )}
    </div>
  );
}
