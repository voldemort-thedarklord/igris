import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

const { openBrowserUrlMock } = vi.hoisted(() => ({
  openBrowserUrlMock: vi.fn().mockResolvedValue("https://example.com"),
}));

vi.mock("../lib/api", () => ({
  api: {
    openBrowserUrl: openBrowserUrlMock,
  },
}));

import { Markdown } from "./Markdown";

describe("Markdown", () => {
  it("renders headings and fenced code blocks with copy button", () => {
    const md = "Hello **Igris**\n\n```ts\nconst answer = 42;\n```";
    render(<Markdown content={md} />);

    expect(screen.getByText("Igris")).toBeInTheDocument();
    expect(screen.getByText(/const/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Copy code" })).toBeInTheDocument();
  });

  it("blocks unsafe link schemes and routes http(s) links to external browser", () => {
    const md =
      "[Bad Link](javascript:alert(1)) and [Local File](file:///etc/passwd) and [Docs](https://example.com/docs)";
    render(<Markdown content={md} />);

    expect(screen.queryByRole("link", { name: "Bad Link" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Local File" })).not.toBeInTheDocument();

    const safeLink = screen.getByRole("link", { name: "Docs" });
    expect(safeLink).toHaveAttribute("href", "https://example.com/docs");
    fireEvent.click(safeLink);
    expect(openBrowserUrlMock).toHaveBeenCalledWith("https://example.com/docs");
  });
});
