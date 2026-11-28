import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { VoiceBar } from "./VoiceBar";

describe("VoiceBar", () => {
  it("hides when disabled and shows wake status + actions when listening", async () => {
    const user = userEvent.setup();
    const onStopListening = vi.fn();
    const onStopSpeaking = vi.fn();
    const onToggleWake = vi.fn();
    const onOpenVoiceSettings = vi.fn();

    const { rerender } = render(
      <VoiceBar
        state="Disabled"
        wakeWord="hey igris"
        lastTranscript={null}
        message={null}
        onStopListening={onStopListening}
        onStopSpeaking={onStopSpeaking}
        onToggleWake={onToggleWake}
        onOpenVoiceSettings={onOpenVoiceSettings}
      />
    );
    expect(screen.queryByRole("region", { name: "Voice status" })).not.toBeInTheDocument();

    rerender(
      <VoiceBar
        state="ListeningWakeWord"
        wakeWord="hey igris"
        lastTranscript={null}
        message={null}
        onStopListening={onStopListening}
        onStopSpeaking={onStopSpeaking}
        onToggleWake={onToggleWake}
        onOpenVoiceSettings={onOpenVoiceSettings}
      />
    );
    expect(screen.getByText(/Listening in background for "hey igris"/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Mute wake" }));
    expect(onToggleWake).toHaveBeenCalledTimes(1);

    rerender(
      <VoiceBar
        state="ListeningCommand"
        wakeWord="hey igris"
        lastTranscript="what time is it"
        message={null}
        onStopListening={onStopListening}
        onStopSpeaking={onStopSpeaking}
        onToggleWake={onToggleWake}
        onOpenVoiceSettings={onOpenVoiceSettings}
      />
    );
    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(onStopListening).toHaveBeenCalledTimes(1);
  });
});
