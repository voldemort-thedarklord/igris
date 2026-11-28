import { useEffect, useState } from "react";
import { Trash2 } from "lucide-react";
import { Modal } from "../../components/Modal";
import { fromLocalDateTimeInput, toLocalDateTimeInput } from "./calendarUtils";
import type { CalendarEvent } from "../../bindings/CalendarEvent";
import type { EventInput } from "../../bindings/EventInput";

const COLOR_SWATCHES = [
  "#7C9CFF",
  "#4ADE80",
  "#FBBF24",
  "#F87171",
  "#C084FC",
  "#38BDF8",
];

const REMINDER_OPTIONS = [
  { label: "5 min", value: 5 },
  { label: "10 min", value: 10 },
  { label: "15 min", value: 15 },
  { label: "30 min", value: 30 },
  { label: "1 hour", value: 60 },
  { label: "1 day", value: 1440 },
];

const REPEAT_PRESETS = [
  { label: "Does not repeat", value: "" },
  { label: "Daily", value: "FREQ=DAILY" },
  { label: "Weekly", value: "FREQ=WEEKLY" },
  { label: "Monthly", value: "FREQ=MONTHLY" },
  { label: "Yearly", value: "FREQ=YEARLY" },
];

interface EventModalProps {
  open: boolean;
  initialEvent: CalendarEvent | null;
  defaultStartSec: number;
  onClose: () => void;
  onSave: (input: EventInput, existingId?: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}

export function EventModal({
  open,
  initialEvent,
  defaultStartSec,
  onClose,
  onSave,
  onDelete,
}: EventModalProps) {
  const [title, setTitle] = useState("");
  const [startStr, setStartStr] = useState("");
  const [endStr, setEndStr] = useState("");
  const [allDay, setAllDay] = useState(false);
  const [notes, setNotes] = useState("");
  const [color, setColor] = useState(COLOR_SWATCHES[0]);
  const [reminders, setReminders] = useState<number[]>([15]);
  const [rrule, setRrule] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setConfirmDelete(false);
    setError(null);
    if (initialEvent) {
      setTitle(initialEvent.title);
      setStartStr(toLocalDateTimeInput(initialEvent.start_ts));
      setEndStr(toLocalDateTimeInput(initialEvent.end_ts));
      setAllDay(initialEvent.all_day);
      setNotes(initialEvent.notes);
      setColor(initialEvent.color || COLOR_SWATCHES[0]);
      setReminders(initialEvent.reminders);
      setRrule(initialEvent.rrule ?? "");
    } else {
      setTitle("");
      setStartStr(toLocalDateTimeInput(defaultStartSec));
      setEndStr(toLocalDateTimeInput(defaultStartSec + 3600));
      setAllDay(false);
      setNotes("");
      setColor(COLOR_SWATCHES[0]);
      setReminders([15]);
      setRrule("");
    }
  }, [open, initialEvent, defaultStartSec]);

  const toggleReminder = (mins: number) => {
    setReminders((prev) =>
      prev.includes(mins) ? prev.filter((m) => m !== mins) : [...prev, mins].sort((a, b) => a - b)
    );
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim()) {
      setError("Title is required.");
      return;
    }
    const start_ts = fromLocalDateTimeInput(startStr);
    const end_ts = fromLocalDateTimeInput(endStr);
    if (end_ts < start_ts) {
      setError("End time must be after start time.");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave(
        {
          title: title.trim(),
          notes,
          start_ts,
          end_ts,
          all_day: allDay,
          color,
          reminders,
          rrule: rrule.trim() ? rrule.trim() : null,
        },
        initialEvent?.id
      );
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={initialEvent ? "Edit Event" : "New Event"}
    >
      <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4 text-xs">
        {error && (
          <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-2.5 text-red-200">
            {error}
          </div>
        )}

        <div>
          <label className="mb-1 block text-muted" htmlFor="ev-title">
            Title
          </label>
          <input
            id="ev-title"
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="Event title"
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
        </div>

        <div className="grid grid-cols-2 gap-3">
          <div>
            <label className="mb-1 block text-muted" htmlFor="ev-start">
              Start
            </label>
            <input
              id="ev-start"
              type="datetime-local"
              value={startStr}
              onChange={(e) => setStartStr(e.target.value)}
              className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
          </div>
          <div>
            <label className="mb-1 block text-muted" htmlFor="ev-end">
              End
            </label>
            <input
              id="ev-end"
              type="datetime-local"
              value={endStr}
              onChange={(e) => setEndStr(e.target.value)}
              className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
          </div>
        </div>

        <label className="flex items-center gap-2 text-text">
          <input
            type="checkbox"
            checked={allDay}
            onChange={(e) => setAllDay(e.target.checked)}
            className="accent-[#7C9CFF]"
          />
          All-day event
        </label>

        <div>
          <span className="mb-1.5 block text-muted">Color</span>
          <div className="flex gap-2">
            {COLOR_SWATCHES.map((c) => (
              <button
                key={c}
                type="button"
                aria-label={`Color ${c}`}
                onClick={() => setColor(c)}
                className={`h-6 w-6 rounded-full border-2 transition-transform ${
                  color === c ? "scale-110 border-white" : "border-transparent"
                }`}
                style={{ backgroundColor: c }}
              />
            ))}
          </div>
        </div>

        <div>
          <span className="mb-1.5 block text-muted">Reminders</span>
          <div className="flex flex-wrap gap-1.5">
            {REMINDER_OPTIONS.map((opt) => {
              const active = reminders.includes(opt.value);
              return (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => toggleReminder(opt.value)}
                  className={`rounded-lg border px-2.5 py-1 ${
                    active
                      ? "border-accent bg-accent/15 text-accent"
                      : "border-border bg-surface-2 text-muted hover:text-text"
                  }`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>

        <div>
          <label className="mb-1 block text-muted" htmlFor="ev-repeat">
            Repeat
          </label>
          <select
            id="ev-repeat"
            value={REPEAT_PRESETS.some((p) => p.value === rrule) ? rrule : "__custom__"}
            onChange={(e) => {
              if (e.target.value !== "__custom__") setRrule(e.target.value);
            }}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          >
            {REPEAT_PRESETS.map((p) => (
              <option key={p.value} value={p.value}>
                {p.label}
              </option>
            ))}
            {!REPEAT_PRESETS.some((p) => p.value === rrule) && (
              <option value="__custom__">Custom ({rrule})</option>
            )}
          </select>
        </div>

        <div>
          <label className="mb-1 block text-muted" htmlFor="ev-notes">
            Notes
          </label>
          <textarea
            id="ev-notes"
            value={notes}
            onChange={(e) => setNotes(e.target.value)}
            rows={3}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
        </div>

        <div className="flex items-center justify-between pt-2">
          <div>
            {initialEvent && !confirmDelete && (
              <button
                type="button"
                onClick={() => setConfirmDelete(true)}
                className="inline-flex items-center gap-1 rounded-xl border border-border px-3 py-2 text-red-300 hover:bg-red-500/10"
              >
                <Trash2 className="h-3.5 w-3.5" /> Delete
              </button>
            )}
            {initialEvent && confirmDelete && (
              <button
                type="button"
                onClick={() => void onDelete(initialEvent.id).then(onClose)}
                className="rounded-xl bg-red-500 px-3 py-2 font-medium text-white hover:opacity-90"
              >
                Confirm delete
              </button>
            )}
          </div>

          <div className="flex gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-xl border border-border px-4 py-2 text-text hover:bg-surface-2"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={saving}
              className="rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90 disabled:opacity-50"
            >
              {saving ? "Saving..." : "Save"}
            </button>
          </div>
        </div>
      </form>
    </Modal>
  );
}
