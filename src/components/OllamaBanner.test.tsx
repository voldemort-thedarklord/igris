import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { OllamaBanner } from "./OllamaBanner";

describe("OllamaBanner", () => {
  it("hides when running and calls onStart when stopped", async () => {
    const user = userEvent.setup();
    const onStart = vi.fn();

    const { rerender } = render(
      <OllamaBanner running={true} starting={false} error={null} onStart={onStart} />
    );
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    rerender(
      <OllamaBanner running={false} starting={false} error={null} onStart={onStart} />
    );
    expect(screen.getByRole("status")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Start Ollama" }));
    expect(onStart).toHaveBeenCalledTimes(1);
  });
});
