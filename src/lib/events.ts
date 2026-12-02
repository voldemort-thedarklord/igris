import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { InstallProgressEvent } from "../bindings/InstallProgressEvent";
import type { PullProgressEvent } from "../bindings/PullProgressEvent";
import type { ChatEvent } from "../bindings/ChatEvent";
import type { DueReminder } from "../bindings/DueReminder";
import type { ProjectCommandOutputEvent } from "../bindings/ProjectCommandOutputEvent";
import type { ProjectTerminalOutputEvent } from "../bindings/ProjectTerminalOutputEvent";
import type { ProjectAiStreamEvent } from "../bindings/ProjectAiStreamEvent";
import type { ProjectRecord } from "../bindings/ProjectRecord";
import type { ProjectBuildProgressEvent } from "../bindings/ProjectBuildProgressEvent";
import type { VoiceEvent } from "../bindings/VoiceEvent";
import type { VoiceModelProgressEvent } from "../bindings/VoiceModelProgressEvent";

export interface VoiceCommandEvent {
  conversation_id: string;
  transcript: string;
}

export function subscribeEvent<T>(
  register: (cb: (ev: T) => void) => Promise<UnlistenFn>,
  cb: (ev: T) => void
): () => void {
  let active = true;
  let unlisten: UnlistenFn | undefined;
  void register((ev) => {
    if (active) cb(ev);
  }).then((fn) => {
    if (!active) {
      fn();
    } else {
      unlisten = fn;
    }
  });
  return () => {
    active = false;
    unlisten?.();
  };
}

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
  onProjectCreated: (cb: (ev: ProjectRecord) => void): Promise<UnlistenFn> =>
    listen<ProjectRecord>("projects://created", (e) => cb(e.payload)),
  onProjectBuildProgress: (
    cb: (ev: ProjectBuildProgressEvent) => void
  ): Promise<UnlistenFn> =>
    listen<ProjectBuildProgressEvent>("projects://build-progress", (e) => cb(e.payload)),
  onProjectTerminalOutput: (
    cb: (ev: ProjectTerminalOutputEvent) => void
  ): Promise<UnlistenFn> =>
    listen<ProjectTerminalOutputEvent>("projects://terminal-output", (e) => cb(e.payload)),
  onProjectAiEvent: (cb: (ev: ProjectAiStreamEvent) => void): Promise<UnlistenFn> =>
    listen<ProjectAiStreamEvent>("projects://ai-event", (e) => cb(e.payload)),
  onVoiceEvent: (cb: (ev: VoiceEvent) => void): Promise<UnlistenFn> =>
    listen<VoiceEvent>("voice://event", (e) => cb(e.payload)),
  onVoiceModelProgress: (
    cb: (ev: VoiceModelProgressEvent) => void
  ): Promise<UnlistenFn> =>
    listen<VoiceModelProgressEvent>("voice://model-progress", (e) => cb(e.payload)),
  onTtsProgress: (
    cb: (ev: VoiceModelProgressEvent) => void
  ): Promise<UnlistenFn> =>
    listen<VoiceModelProgressEvent>("voice://tts-progress", (e) => cb(e.payload)),
  onVoiceCommand: (cb: (ev: VoiceCommandEvent) => void): Promise<UnlistenFn> =>
    listen<VoiceCommandEvent>("voice://command", (e) => cb(e.payload)),
};
