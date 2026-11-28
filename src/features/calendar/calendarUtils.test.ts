import { describe, expect, it } from "vitest";
import { buildMonthGrid } from "./calendarUtils";

describe("buildMonthGrid", () => {
  it("produces 42 days (6 weeks) with correct Monday-first leading days", () => {
    // November 2026 starts on Sunday Nov 1 -> Monday-first grid starts Mon Oct 26
    const anchor = new Date(2026, 10, 15);
    const grid = buildMonthGrid(anchor, new Date(2026, 10, 28));

    expect(grid).toHaveLength(42);
    expect(grid[0].date.getFullYear()).toBe(2026);
    expect(grid[0].date.getMonth()).toBe(9); // October
    expect(grid[0].date.getDate()).toBe(26);
    expect(grid[0].inCurrentMonth).toBe(false);

    const nov1 = grid.find(
      (c) => c.date.getMonth() === 10 && c.date.getDate() === 1
    );
    expect(nov1?.inCurrentMonth).toBe(true);

    const todayCell = grid.find((c) => c.isToday);
    expect(todayCell?.date.getDate()).toBe(28);
  });
});
