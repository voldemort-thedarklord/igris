import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ChatView } from "./ChatView";

const mockCancelChat = vi.fn();
const mockSendChatMessage = vi.fn();
const mockCreateConversation = vi.fn();
const mockListConversations = vi.fn();
const mockGetMessages = vi.fn();
const mockListInstalledModels = vi.fn();
const mockGetVoiceConfig = vi.fn();

vi.mock("../../lib/api", () => ({
  api: {
    listConversations: (...args: unknown[]) => mockListConversations(...args),
    createConversation: (...args: unknown[]) => mockCreateConversation(...args),
    getMessages: (...args: unknown[]) => mockGetMessages(...args),
    listInstalledModels: (...args: unknown[]) => mockListInstalledModels(...args),
    getVoiceConfig: (...args: unknown[]) => mockGetVoiceConfig(...args),
    sendChatMessage: (...args: unknown[]) => mockSendChatMessage(...args),
    cancelChat: (...args: unknown[]) => mockCancelChat(...args),
    deleteConversation: vi.fn().mockResolvedValue(undefined),
    setSetting: vi.fn().mockResolvedValue(undefined),
    setVoiceConfig: vi.fn().mockResolvedValue(undefined),
    stopSpeaking: vi.fn().mockResolvedValue(undefined),
    speakText: vi.fn().mockResolvedValue(undefined),
    resolveApproval: vi.fn().mockResolvedValue(undefined),
    listWhisperModels: vi.fn().mockResolvedValue([]),
    startVoiceListening: vi.fn().mockResolvedValue(undefined),
    stopVoiceListening: vi.fn().mockResolvedValue(undefined),
  },
  normalizeError: (err: unknown) => ({
    kind: "Internal",
    message: err instanceof Error ? err.message : String(err),
  }),
}));

vi.mock("../../lib/events", () => ({
  events: {
    onProjectCreated: vi.fn().mockResolvedValue(() => {}),
    onChatEvent: vi.fn().mockResolvedValue(() => {}),
  },
  subscribeEvent: () => () => {},
}));

describe("ChatView Stop button", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Element.prototype.scrollIntoView = vi.fn();
    mockListConversations.mockResolvedValue([
      {
        id: "conv-1",
        title: "Test Chat",
        created_at: 1,
        updated_at: 1,
      },
    ]);
    mockGetMessages.mockResolvedValue([]);
    mockListInstalledModels.mockResolvedValue([
      {
        name: "qwen2.5:3b",
        size: 1024,
        modified_at: "",
        parameter_size: null,
        quantization_level: null,
      },
    ]);
    mockGetVoiceConfig.mockResolvedValue({ tts_enabled: false });
    mockCreateConversation.mockResolvedValue({
      id: "conv-new",
      title: "New Chat",
      created_at: 2,
      updated_at: 2,
    });
    mockSendChatMessage.mockResolvedValue(undefined);
    mockCancelChat.mockResolvedValue(undefined);
  });

  it("calls cancelChat and restores Send button immediately when Stop is clicked", async () => {
    const user = userEvent.setup();

    render(
      <ChatView
        activeModel="qwen2.5:3b"
        voiceState="Disabled"
        onOpenVoiceSettings={vi.fn()}
        onModelChanged={vi.fn().mockResolvedValue(undefined)}
      />
    );

    const textarea = await screen.findByPlaceholderText(/Ask Igris anything/i);
    await user.type(textarea, "hello igris");

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
    });

    await user.click(screen.getByRole("button", { name: "Send message" }));

    expect(mockSendChatMessage).toHaveBeenCalledWith("conv-1", "hello igris", false);

    const stopButton = await screen.findByRole("button", { name: "Stop generation" });
    await user.click(stopButton);

    expect(mockCancelChat).toHaveBeenCalledWith("conv-1");
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Send message" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Stop generation" })).not.toBeInTheDocument();
    });
  });
});
