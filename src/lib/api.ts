import { invoke } from "@tauri-apps/api/core";
import type { AppInfo } from "../bindings/AppInfo";
import type { AppError } from "../bindings/AppError";
import type { OllamaStatus } from "../bindings/OllamaStatus";
import type { HardwareInfo } from "../bindings/HardwareInfo";
import type { ModelRecommendation } from "../bindings/ModelRecommendation";
import type { CatalogModel } from "../bindings/CatalogModel";
import type { DiskCheckResult } from "../bindings/DiskCheckResult";
import type { InstalledModel } from "../bindings/InstalledModel";
import type { Conversation } from "../bindings/Conversation";
import type { ChatMessage } from "../bindings/ChatMessage";
import type { ApprovalDecision } from "../bindings/ApprovalDecision";
import type { MemoryItem } from "../bindings/MemoryItem";
import type { CalendarEvent } from "../bindings/CalendarEvent";
import type { CalendarOccurrence } from "../bindings/CalendarOccurrence";
import type { EventInput } from "../bindings/EventInput";
import type { WindowsCalendarSyncStatus } from "../bindings/WindowsCalendarSyncStatus";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function normalizeError(err: unknown): AppError {
  if (typeof err === "object" && err !== null && "kind" in err && "message" in err) {
    return err as AppError;
  }
  if (err instanceof Error) {
    return { kind: "Internal", message: err.message };
  }
  return { kind: "Internal", message: String(err) };
}

export const api = {
  getAppInfo: () => invoke<AppInfo>("get_app_info"),
  resetLocalDatabase: () => invoke<void>("reset_local_database"),
  logFrontend: (level: "info" | "warn" | "error" | "debug", message: string) =>
    invoke<void>("log_frontend", { level, message }),
  getSetting: <T = unknown>(key: string) => invoke<T | null>("get_setting", { key }),
  setSetting: (key: string, value: unknown) => invoke<void>("set_setting", { key, value }),

  // Setup & Ollama (M2)
  checkOllamaStatus: () => invoke<OllamaStatus>("check_ollama_status"),
  startOllama: () => invoke<OllamaStatus>("start_ollama"),
  installOllama: () => invoke<OllamaStatus>("install_ollama"),
  getHardwareInfo: () => invoke<HardwareInfo>("get_hardware_info"),
  getModelRecommendation: () => invoke<ModelRecommendation>("get_model_recommendation"),
  getModelCatalog: () => invoke<CatalogModel[]>("get_model_catalog"),
  checkDiskForModel: (model: string) => invoke<DiskCheckResult>("check_disk_for_model", { model }),
  listInstalledModels: () => invoke<InstalledModel[]>("list_installed_models"),
  pullModel: (model: string) => invoke<void>("pull_model", { model }),
  cancelPull: () => invoke<void>("cancel_pull"),
  deleteModel: (model: string) => invoke<void>("delete_model", { model }),
  completeSetup: (activeModel: string) => invoke<void>("complete_setup", { activeModel }),

  // Chat & Agent (M3)
  listConversations: () => invoke<Conversation[]>("list_conversations"),
  createConversation: (title?: string) => invoke<Conversation>("create_conversation", { title }),
  deleteConversation: (conversationId: string) =>
    invoke<void>("delete_conversation", { conversationId }),
  getMessages: (conversationId: string) => invoke<ChatMessage[]>("get_messages", { conversationId }),
  sendChatMessage: (conversationId: string, content: string) =>
    invoke<void>("send_chat_message", { conversationId, content }),
  cancelChat: (conversationId: string) => invoke<void>("cancel_chat", { conversationId }),
  resolveApproval: (
    approvalId: string,
    decision: ApprovalDecision,
    editedArgs: unknown | null = null
  ) => invoke<void>("resolve_approval", { approvalId, decision, editedArgs }),

  // Memory (M3)
  listMemories: () => invoke<MemoryItem[]>("list_memories"),
  deleteMemory: (id: string) => invoke<void>("delete_memory", { id }),
  clearMemories: () => invoke<void>("clear_memories"),

  // Calendar (M4)
  listCalendarEvents: (rangeStart: number, rangeEnd: number) =>
    invoke<CalendarOccurrence[]>("list_calendar_events", { rangeStart, rangeEnd }),
  createCalendarEvent: (input: EventInput) =>
    invoke<CalendarEvent>("create_calendar_event", { input }),
  updateCalendarEvent: (id: string, input: EventInput) =>
    invoke<CalendarEvent>("update_calendar_event", { id, input }),
  deleteCalendarEvent: (id: string) => invoke<void>("delete_calendar_event", { id }),
  exportCalendarIcs: (filePath: string) =>
    invoke<void>("export_calendar_ics", { filePath }),
  importCalendarIcs: (filePath: string) =>
    invoke<number>("import_calendar_ics", { filePath }),
  openInWindowsCalendar: () => invoke<void>("open_in_windows_calendar"),
  syncWindowsCalendar: () =>
    invoke<WindowsCalendarSyncStatus>("sync_windows_calendar"),
};
