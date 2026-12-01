import { create } from "zustand";
import type { AppInfo } from "../bindings/AppInfo";
import type { AppError } from "../bindings/AppError";

export type NavSection = "chat" | "calendar" | "mail" | "projects" | "settings";

export interface PendingVoiceCommand {
  conversation_id: string;
  transcript: string;
  seq: number;
}

interface AppStoreState {
  activeSection: NavSection;
  setActiveSection: (section: NavSection) => void;
  selectedProjectId: string | null;
  setSelectedProjectId: (id: string | null) => void;
  appInfo: AppInfo | null;
  setAppInfo: (info: AppInfo | null) => void;
  dbError: AppError | null;
  setDbError: (err: AppError | null) => void;
  pendingVoiceCommand: PendingVoiceCommand | null;
  setPendingVoiceCommand: (cmd: PendingVoiceCommand | null) => void;
}

export const useAppStore = create<AppStoreState>((set) => ({
  activeSection: "chat",
  setActiveSection: (activeSection) => set({ activeSection }),
  selectedProjectId: null,
  setSelectedProjectId: (selectedProjectId) => set({ selectedProjectId }),
  appInfo: null,
  setAppInfo: (appInfo) => set({ appInfo }),
  dbError: null,
  setDbError: (dbError) => set({ dbError }),
  pendingVoiceCommand: null,
  setPendingVoiceCommand: (pendingVoiceCommand) => set({ pendingVoiceCommand }),
}));
