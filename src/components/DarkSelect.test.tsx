import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { DarkSelect } from "./DarkSelect";

describe("DarkSelect", () => {
  it("opens dark listbox on click, triggers onOpen, and selects an option", () => {
    const onChange = vi.fn();
    const onOpen = vi.fn();
    render(
      <DarkSelect
        ariaLabel="Select model"
        value="qwen2.5:3b"
        onChange={onChange}
        onOpen={onOpen}
        options={[
          { value: "qwen2.5:3b", label: "qwen2.5:3b", sublabel: "1.9 GB" },
          { value: "qwen2.5:7b", label: "qwen2.5:7b", sublabel: "4.7 GB" },
        ]}
      />
    );

    const trigger = screen.getByRole("button", { name: "Select model" });
    expect(trigger).toHaveTextContent("qwen2.5:3b");

    fireEvent.click(trigger);
    expect(onOpen).toHaveBeenCalledTimes(1);

    const opt = screen.getByRole("option", { name: /qwen2\.5:7b/i });
    fireEvent.click(opt);

    expect(onChange).toHaveBeenCalledWith("qwen2.5:7b");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });
});
