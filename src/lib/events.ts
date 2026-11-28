import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { InstallProgressEvent } from "../bindings/InstallProgressEvent";
import type { PullProgressEvent } from "../bindings/PullProgressEvent";
import type { ChatEvent } from "../bindings/ChatEvent";
import type { DueReminder } from "../bindings/DueReminder";
import type { ProjectCommandOutputEvent } from "../bindings/ProjectCommandOutputEvent";

export const events = {
  onInstallProgress: (cb: (ev: InstallProgressEvent) => void): Promise<UnlistenFn> =>
    listen<InstallProgressEvent>("setup://install-progress", (e) => cb(e.payload)),
  onPullProgress: (cb: (ev: PullProgressEvent) => void): Promise<UnlistenFn> =>
    listen<PullProgressEvent>("ollama://pull-progress", (e) => cb(e.payload)),
  onChatEvent: (cb: (ev: ChatEvent) => void): Promise<UnlistenFn> =>
    listen<ChatEvent>("chat://event", (e) => cb(e.payload)),
  onCalendarReminder: (cb: (ev: DueReminder) => void): Promise<UnlistenFn> =>
    listen<DueReminder>("calendar://reminder", (e) => cb(e.payload)),
  onProjectCommandOutput: (
    cb: (ev: ProjectCommandOutputEvent) => void
  ): Promise<UnlistenFn> =>
    listen<ProjectCommandOutputEvent>("projects://command-output", (e) => cb(e.payload)),
};
