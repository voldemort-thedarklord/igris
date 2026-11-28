import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { Sidebar } from "./Sidebar";

describe("Sidebar", () => {
  it("renders all five sections and fires onSelect when clicked", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();

    render(<Sidebar active="chat" onSelect={onSelect} />);

    const expected = ["Chat", "Calendar", "Mail", "Projects", "Settings"];
    for (const label of expected) {
      expect(screen.getByRole("button", { name: label })).toBeInTheDocument();
    }

    expect(screen.getByRole("button", { name: "Chat" })).toHaveAttribute(
      "aria-current",
      "page"
    );

    await user.click(screen.getByRole("button", { name: "Calendar" }));
    expect(onSelect).toHaveBeenCalledWith("calendar");
  });
});
