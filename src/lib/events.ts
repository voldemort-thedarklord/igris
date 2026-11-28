import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { InstallProgressEvent } from "../bindings/InstallProgressEvent";
import type { PullProgressEvent } from "../bindings/PullProgressEvent";

export const events = {
  onInstallProgress: (cb: (ev: InstallProgressEvent) => void): Promise<UnlistenFn> =>
    listen<InstallProgressEvent>("setup://install-progress", (e) => cb(e.payload)),
  onPullProgress: (cb: (ev: PullProgressEvent) => void): Promise<UnlistenFn> =>
    listen<PullProgressEvent>("ollama://pull-progress", (e) => cb(e.payload)),
};
