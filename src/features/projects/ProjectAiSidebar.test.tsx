import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectAiSidebar } from "./ProjectAiSidebar";
import type { ProjectRecord } from "../../bindings/ProjectRecord";

const mockProjectAiChat = vi.fn();
const mockCancelProjectAi = vi.fn();

vi.mock("../../lib/api", () => ({
  api: {
    projectAiChat: (...args: unknown[]) => mockProjectAiChat(...args),
    cancelProjectAi: (...args: unknown[]) => mockCancelProjectAi(...args),
  },
  normalizeError: (err: unknown) => ({
    kind: "Internal",
    message: err instanceof Error ? err.message : String(err),
  }),
}));

vi.mock("../../lib/events", () => ({
  events: {
    onProjectAiEvent: vi.fn().mockResolvedValue(() => {}),
  },
  subscribeEvent: () => () => {},
}));

const PROJ_A: ProjectRecord = {
  id: "proj-a",
  name: "Calculator",
  template: "java",
  rel_path: "calculator",
  created_at: 1,
};

const PROJ_B: ProjectRecord = {
  id: "proj-b",
  name: "NotesAPI",
  template: "python-fastapi",
  rel_path: "notes-api",
  created_at: 2,
};

describe("ProjectAiSidebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => {
        store.set(k, v);
      },
      removeItem: (k: string) => {
        store.delete(k);
      },
      clear: () => {
        store.clear();
      },
    });
    Element.prototype.scrollIntoView = vi.fn();
  });

  it("shows project context, directly edits files via projectAiChat, and isolates per-project history", async () => {
    const user = userEvent.setup();
    const onOpenFile = vi.fn();
    const onFilesChanged = vi.fn().mockResolvedValue(undefined);

    mockProjectAiChat.mockResolvedValueOnce({
      reply: "Added scientific mode buttons cleanly.",
      written_files: ["src/Calculator.java"],
      deleted_files: [],
      summary: "Updated 1 file: src/Calculator.java.",
    });

    const { rerender } = render(
      <ProjectAiSidebar
        project={PROJ_A}
        activeFile="src/Calculator.java"
        fileCount={4}
        onOpenFile={onOpenFile}
        onFilesChanged={onFilesChanged}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByText("Calculator")).toBeInTheDocument();
    expect(screen.getByText("4 files in context")).toBeInTheDocument();
    expect(screen.getByText("src/Calculator.java")).toBeInTheDocument();

    const input = screen.getByPlaceholderText(/Ask Project AI to edit src\/Calculator\.java/i);
    await user.type(input, "Add square root button");
    await user.click(screen.getByRole("button", { name: "Send Project AI request" }));

    await waitFor(() => {
      expect(mockProjectAiChat).toHaveBeenCalledWith(
        "proj-a",
        "Add square root button",
        "src/Calculator.java",
        []
      );
    });

    await waitFor(() => {
      expect(onFilesChanged).toHaveBeenCalledWith(["src/Calculator.java"], []);
    });

    expect(
      await screen.findByText("Added scientific mode buttons cleanly.")
    ).toBeInTheDocument();

    const editedChip = await screen.findByRole("button", {
      name: /Edited src\/Calculator\.java/i,
    });
    await user.click(editedChip);
    expect(onOpenFile).toHaveBeenCalledWith("src/Calculator.java");

    // Switching projects switches to clean history for PROJ_B
    rerender(
      <ProjectAiSidebar
        project={PROJ_B}
        activeFile="main.py"
        fileCount={2}
        onOpenFile={onOpenFile}
        onFilesChanged={onFilesChanged}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByText("NotesAPI")).toBeInTheDocument();
    expect(
      screen.queryByText("Added scientific mode buttons cleanly.")
    ).not.toBeInTheDocument();

    // Switching back restores PROJ_A history
    rerender(
      <ProjectAiSidebar
        project={PROJ_A}
        activeFile="src/Calculator.java"
        fileCount={4}
        onOpenFile={onOpenFile}
        onFilesChanged={onFilesChanged}
        onClose={vi.fn()}
      />
    );
    expect(
      screen.getByText("Added scientific mode buttons cleanly.")
    ).toBeInTheDocument();
  });
});
