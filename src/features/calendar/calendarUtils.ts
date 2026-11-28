import {
  addDays,
  endOfMonth,
  endOfWeek,
  isSameDay,
  isSameMonth,
  startOfMonth,
  startOfWeek,
} from "date-fns";

export interface MonthCell {
  date: Date;
  inCurrentMonth: boolean;
  isToday: boolean;
}

/**
 * Generates a fixed 6-week (42-day) Monday-first month grid for the month containing `anchor`.
 */
export function buildMonthGrid(anchor: Date, today: Date = new Date()): MonthCell[] {
  const monthStart = startOfMonth(anchor);
  const monthEnd = endOfMonth(anchor);
  const gridStart = startOfWeek(monthStart, { weekStartsOn: 1 });
  const cells: MonthCell[] = [];

  for (let i = 0; i < 42; i++) {
    const date = addDays(gridStart, i);
    cells.push({
      date,
      inCurrentMonth: isSameMonth(date, anchor) && date <= monthEnd && date >= monthStart,
      isToday: isSameDay(date, today),
    });
  }
  return cells;
}

export function buildWeekDays(anchor: Date): Date[] {
  const start = startOfWeek(anchor, { weekStartsOn: 1 });
  return Array.from({ length: 7 }, (_, i) => addDays(start, i));
}

export function getMonthRangeUnix(anchor: Date): { start: number; end: number } {
  const gridStart = startOfWeek(startOfMonth(anchor), { weekStartsOn: 1 });
  const gridEnd = endOfWeek(addDays(gridStart, 41), { weekStartsOn: 1 });
  return {
    start: Math.floor(gridStart.getTime() / 1000),
    end: Math.floor(gridEnd.getTime() / 1000),
  };
}

export function toLocalDateTimeInput(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(
    d.getHours()
  )}:${pad(d.getMinutes())}`;
}

export function fromLocalDateTimeInput(value: string): number {
  const ms = new Date(value).getTime();
  return Math.floor((Number.isNaN(ms) ? Date.now() : ms) / 1000);
}
