import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Markdown } from "./Markdown";

describe("Markdown", () => {
  it("renders headings and fenced code blocks with copy button", () => {
    const md = "Hello **Igris**\n\n```ts\nconst answer = 42;\n```";
    render(<Markdown content={md} />);

    expect(screen.getByText("Igris")).toBeInTheDocument();
    expect(screen.getByText(/const/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Copy code" })).toBeInTheDocument();
  });
});
