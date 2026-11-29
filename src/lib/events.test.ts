import { describe, expect, it, vi } from "vitest";
import { subscribeEvent } from "./events";

describe("subscribeEvent", () => {
  it("cleans up leaked listener and blocks callbacks if unmounted before register resolves", async () => {
    const unlisten = vi.fn();
    const cb = vi.fn();
    let capturedHandler: ((ev: string) => void) | undefined;
    let resolveRegister!: (fn: () => void) => void;

    const register = (handler: (ev: string) => void) => {
      capturedHandler = handler;
      return new Promise<() => void>((resolve) => {
        resolveRegister = resolve;
      });
    };

    const cleanup = subscribeEvent(register, cb);
    cleanup();
    resolveRegister(unlisten);
    await Promise.resolve();

    expect(unlisten).toHaveBeenCalledTimes(1);
    capturedHandler?.("late-event");
    expect(cb).not.toHaveBeenCalled();
  });

  it("delivers events while active and unlistens on cleanup after resolve", async () => {
    const unlisten = vi.fn();
    const cb = vi.fn();
    let capturedHandler: ((ev: string) => void) | undefined;

    const register = async (handler: (ev: string) => void) => {
      capturedHandler = handler;
      return unlisten;
    };

    const cleanup = subscribeEvent(register, cb);
    await Promise.resolve();

    capturedHandler?.("hello");
    expect(cb).toHaveBeenCalledWith("hello");

    cleanup();
    expect(unlisten).toHaveBeenCalledTimes(1);
    capturedHandler?.("after-cleanup");
    expect(cb).toHaveBeenCalledTimes(1);
  });
});
