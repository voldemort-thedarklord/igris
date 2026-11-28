import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ApprovalCard } from "./ApprovalCard";

describe("ApprovalCard", () => {
  const sample = {
    approvalId: "ap-1",
    toolName: "write_note",
    args: { title: "Groceries", body: "Milk" },
    risk: "LowSideEffect" as const,
    summary: 'Save note "Groceries"',
  };

  it("handles Approve, Edit JSON validation, and Deny callbacks", async () => {
    const user = userEvent.setup();
    const onApprove = vi.fn();
    const onDeny = vi.fn();

    render(<ApprovalCard approval={sample} onApprove={onApprove} onDeny={onDeny} />);

    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(onApprove).toHaveBeenCalledWith("ap-1");

    await user.click(screen.getByRole("button", { name: "Edit" }));
    const box = screen.getByLabelText("Edit arguments JSON");
    fireEvent.change(box, {
      target: { value: JSON.stringify({ title: "Updated", body: "Eggs" }) },
    });
    await user.click(screen.getByRole("button", { name: "Save & Approve" }));
    expect(onApprove).toHaveBeenCalledWith("ap-1", { title: "Updated", body: "Eggs" });

    await user.click(screen.getByRole("button", { name: "Deny" }));
    expect(onDeny).toHaveBeenCalledWith("ap-1");
  });
});
