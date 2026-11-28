import { useEffect, useState } from "react";
import {
  addDays,
  addMonths,
  addWeeks,
  format,
  isSameDay,
  startOfDay,
  subDays,
  subMonths,
  subWeeks,
} from "date-fns";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  ChevronLeft,
  ChevronRight,
  Download,
  ExternalLink,
  Plus,
  RefreshCw,
  Upload,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { buildMonthGrid, buildWeekDays, getMonthRangeUnix } from "./calendarUtils";
import { EventModal } from "./EventModal";
import type { CalendarEvent } from "../../bindings/CalendarEvent";
import type { CalendarOccurrence } from "../../bindings/CalendarOccurrence";
import type { EventInput } from "../../bindings/EventInput";
import type { WindowsCalendarSyncStatus } from "../../bindings/WindowsCalendarSyncStatus";

type CalendarMode = "month" | "week" | "day";

export function CalendarView() {
  const [mode, setMode] = useState<CalendarMode>("month");
  const [anchor, setAnchor] = useState<Date>(() => new Date());
  const [occurrences, setOccurrences] = useState<CalendarOccurrence[]>([]);
  const [modalOpen, setModalOpen] = useState(false);
  const [editingEvent, setEditingEvent] = useState<CalendarEvent | null>(null);
  const [defaultStartSec, setDefaultStartSec] = useState(() =>
    Math.floor(Date.now() / 1000)
  );
  const [syncStatus, setSyncStatus] = useState<WindowsCalendarSyncStatus | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const loadOccurrences = async () => {
    const { start, end } = getMonthRangeUnix(anchor);
    const list = await api.listCalendarEvents(start - 86400 * 7, end + 86400 * 7);
    setOccurrences(list);
  };

  useEffect(() => {
    void loadOccurrences();
  }, [anchor]);

  const stepPrev = () => {
    setAnchor((d) =>
      mode === "month" ? subMonths(d, 1) : mode === "week" ? subWeeks(d, 1) : subDays(d, 1)
    );
  };

  const stepNext = () => {
    setAnchor((d) =>
      mode === "month" ? addMonths(d, 1) : mode === "week" ? addWeeks(d, 1) : addDays(d, 1)
    );
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (modalOpen) return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "ArrowLeft") stepPrev();
      else if (e.key === "ArrowRight") stepNext();
      else if (e.key.toLowerCase() === "t") setAnchor(new Date());
      else if (e.key.toLowerCase() === "m") setMode("month");
      else if (e.key.toLowerCase() === "w") setMode("week");
      else if (e.key.toLowerCase() === "d") setMode("day");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [mode, modalOpen]);

  const openCreateAt = (date: Date) => {
    const d = startOfDay(date);
    d.setHours(9, 0, 0, 0);
    setEditingEvent(null);
    setDefaultStartSec(Math.floor(d.getTime() / 1000));
    setModalOpen(true);
  };

  const handleSave = async (input: EventInput, existingId?: string) => {
    if (existingId) {
      await api.updateCalendarEvent(existingId, input);
    } else {
      await api.createCalendarEvent(input);
    }
    await loadOccurrences();
  };

  const handleDelete = async (id: string) => {
    await api.deleteCalendarEvent(id);
    await loadOccurrences();
  };

  const handleExportIcs = async () => {
    try {
      const path = await saveDialog({
        defaultPath: "igris-calendar.ics",
        filters: [{ name: "iCalendar", extensions: ["ics"] }],
      });
      if (typeof path === "string" && path) {
        await api.exportCalendarIcs(path);
        setStatusMsg(`Exported calendar to ${path}`);
      }
    } catch (err) {
      setStatusMsg(normalizeError(err).message);
    }
  };

  const handleImportIcs = async () => {
    try {
      const path = await openDialog({
        multiple: false,
        filters: [{ name: "iCalendar", extensions: ["ics"] }],
      });
      if (typeof path === "string" && path) {
        const count = await api.importCalendarIcs(path);
        setStatusMsg(`Imported ${count} event(s).`);
        await loadOccurrences();
      }
    } catch (err) {
      setStatusMsg(normalizeError(err).message);
    }
  };

  const handleWinSync = async () => {
    try {
      const s = await api.syncWindowsCalendar();
      setSyncStatus(s);
      setStatusMsg(s.message);
      await loadOccurrences();
    } catch (err) {
      setStatusMsg(normalizeError(err).message);
    }
  };

  const handleOpenWinCal = async () => {
    try {
      await api.openInWindowsCalendar();
    } catch (err) {
      setStatusMsg(normalizeError(err).message);
    }
  };

  const occurrencesOnDay = (day: Date) =>
    occurrences.filter((o) => isSameDay(new Date(o.occurrence_start * 1000), day));

  const monthCells = buildMonthGrid(anchor);
  const weekDays = buildWeekDays(anchor);

  return (
    <div className="flex h-full flex-col overflow-hidden">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border px-6 py-3">
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setAnchor(new Date())}
            className="rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
          >
            Today
          </button>
          <button
            type="button"
            aria-label="Previous"
            onClick={stepPrev}
            className="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text"
          >
            <ChevronLeft className="h-4 w-4" />
          </button>
          <button
            type="button"
            aria-label="Next"
            onClick={stepNext}
            className="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text"
          >
            <ChevronRight className="h-4 w-4" />
          </button>
          <h1 className="ml-1 text-sm font-medium text-text">
            {mode === "day"
              ? format(anchor, "EEEE, MMM d, yyyy")
              : format(anchor, "MMMM yyyy")}
          </h1>
        </div>

        <div className="flex items-center gap-2">
          <div className="flex rounded-xl border border-border bg-surface p-0.5 text-xs">
            {(["month", "week", "day"] as const).map((m) => (
              <button
                key={m}
                type="button"
                onClick={() => setMode(m)}
                className={`rounded-lg px-3 py-1 capitalize transition-colors ${
                  mode === m ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
                }`}
              >
                {m}
              </button>
            ))}
          </div>

          <button
            type="button"
            onClick={() => openCreateAt(anchor)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-3.5 py-1.5 text-xs font-medium text-bg hover:opacity-90"
          >
            <Plus className="h-3.5 w-3.5" /> New event
          </button>
        </div>
      </header>

      {/* Windows Calendar & ICS bar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-surface/50 px-6 py-2 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => void handleImportIcs()}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <Upload className="h-3 w-3" /> Import .ics
          </button>
          <button
            type="button"
            onClick={() => void handleExportIcs()}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <Download className="h-3 w-3" /> Export .ics
          </button>
          <button
            type="button"
            onClick={() => void handleOpenWinCal()}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <ExternalLink className="h-3 w-3" /> Open in Windows Calendar
          </button>
          <button
            type="button"
            onClick={() => void handleWinSync()}
            className="inline-flex items-center gap-1 rounded-lg border border-border px-2.5 py-1 text-muted hover:bg-surface-2 hover:text-text"
          >
            <RefreshCw className="h-3 w-3" /> Sync Windows Calendar
          </button>
        </div>
        {(statusMsg || syncStatus) && (
          <span className="truncate text-[11px] text-muted">
            {statusMsg ?? syncStatus?.message}
          </span>
        )}
      </div>

      <div className="flex-1 overflow-y-auto p-4">
        {mode === "month" && (
          <div className="flex h-full flex-col">
            <div className="grid grid-cols-7 pb-2 text-center text-[11px] font-medium text-muted">
              {["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map((d) => (
                <div key={d}>{d}</div>
              ))}
            </div>
            <div className="grid flex-1 grid-cols-7 grid-rows-6 gap-1">
              {monthCells.map((cell) => {
                const dayOccs = occurrencesOnDay(cell.date);
                return (
                  <div
                    key={cell.date.toISOString()}
                    onDoubleClick={() => openCreateAt(cell.date)}
                    className={`flex flex-col rounded-xl border border-border p-1.5 text-xs transition-colors ${
                      cell.inCurrentMonth ? "bg-surface/70" : "bg-bg/40 opacity-50"
                    } ${cell.isToday ? "ring-1 ring-accent" : ""}`}
                  >
                    <div className="mb-1 flex items-center justify-between">
                      <span
                        className={`text-[11px] ${
                          cell.isToday ? "font-semibold text-accent" : "text-muted"
                        }`}
                      >
                        {cell.date.getDate()}
                      </span>
                    </div>
                    <div className="space-y-1 overflow-y-auto">
                      {dayOccs.slice(0, 3).map((o) => (
                        <button
                          key={`${o.event.id}-${o.occurrence_start}`}
                          type="button"
                          onClick={() => {
                            setEditingEvent(o.event);
                            setModalOpen(true);
                          }}
                          className="block w-full truncate rounded px-1.5 py-0.5 text-left text-[11px] text-bg font-medium"
                          style={{ backgroundColor: o.event.color || "#7C9CFF" }}
                        >
                          {!o.event.all_day &&
                            `${format(new Date(o.occurrence_start * 1000), "HH:mm")} `}
                          {o.event.title}
                        </button>
                      ))}
                      {dayOccs.length > 3 && (
                        <div className="text-[10px] text-muted">
                          +{dayOccs.length - 3} more
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {mode === "week" && (
          <div className="grid h-full grid-cols-7 gap-2">
            {weekDays.map((day) => {
              const dayOccs = occurrencesOnDay(day);
              return (
                <div
                  key={day.toISOString()}
                  onDoubleClick={() => openCreateAt(day)}
                  className="flex flex-col rounded-xl border border-border bg-surface p-2.5 text-xs"
                >
                  <div className="mb-2 border-b border-border pb-1.5 font-medium text-text">
                    {format(day, "EEE d")}
                  </div>
                  <div className="space-y-1.5 overflow-y-auto">
                    {dayOccs.map((o) => (
                      <button
                        key={`${o.event.id}-${o.occurrence_start}`}
                        type="button"
                        onClick={() => {
                          setEditingEvent(o.event);
                          setModalOpen(true);
                        }}
                        className="w-full rounded-lg border border-border bg-surface-2 p-2 text-left hover:border-accent/50"
                      >
                        <div className="flex items-center gap-1.5">
                          <span
                            className="h-2 w-2 rounded-full"
                            style={{ backgroundColor: o.event.color }}
                          />
                          <span className="truncate font-medium text-text">
                            {o.event.title}
                          </span>
                        </div>
                        <div className="mt-0.5 text-[11px] text-muted">
                          {o.event.all_day
                            ? "All day"
                            : `${format(new Date(o.occurrence_start * 1000), "HH:mm")} – ${format(
                                new Date(o.occurrence_end * 1000),
                                "HH:mm"
                              )}`}
                        </div>
                      </button>
                    ))}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {mode === "day" && (
          <div className="mx-auto max-w-2xl space-y-2">
            {occurrencesOnDay(anchor).length === 0 ? (
              <div className="rounded-2xl border border-border bg-surface p-8 text-center text-xs text-muted">
                No events scheduled for {format(anchor, "MMMM d, yyyy")}.
              </div>
            ) : (
              occurrencesOnDay(anchor).map((o) => (
                <button
                  key={`${o.event.id}-${o.occurrence_start}`}
                  type="button"
                  onClick={() => {
                    setEditingEvent(o.event);
                    setModalOpen(true);
                  }}
                  className="flex w-full items-start justify-between rounded-2xl border border-border bg-surface p-4 text-left hover:border-accent/50"
                >
                  <div>
                    <div className="flex items-center gap-2">
                      <span
                        className="h-2.5 w-2.5 rounded-full"
                        style={{ backgroundColor: o.event.color }}
                      />
                      <span className="text-sm font-medium text-text">
                        {o.event.title}
                      </span>
                    </div>
                    {o.event.notes && (
                      <p className="mt-1 text-xs text-muted">{o.event.notes}</p>
                    )}
                  </div>
                  <div className="text-xs text-muted">
                    {o.event.all_day
                      ? "All day"
                      : `${format(new Date(o.occurrence_start * 1000), "HH:mm")} – ${format(
                          new Date(o.occurrence_end * 1000),
                          "HH:mm"
                        )}`}
                  </div>
                </button>
              ))
            )}
          </div>
        )}
      </div>

      <EventModal
        open={modalOpen}
        initialEvent={editingEvent}
        defaultStartSec={defaultStartSec}
        onClose={() => setModalOpen(false)}
        onSave={handleSave}
        onDelete={handleDelete}
      />
    </div>
  );
}
