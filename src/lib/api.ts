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
import type { MailAccount } from "../bindings/MailAccount";
import type { MailAccountInput } from "../bindings/MailAccountInput";
import type { MailContact } from "../bindings/MailContact";
import type { MailContactInput } from "../bindings/MailContactInput";
import type { MailMessageSummary } from "../bindings/MailMessageSummary";
import type { MailMessageDetail } from "../bindings/MailMessageDetail";
import type { MailDraft } from "../bindings/MailDraft";
import type { SendMailInput } from "../bindings/SendMailInput";
import type { ProjectRecord } from "../bindings/ProjectRecord";
import type { ProjectFileEntry } from "../bindings/ProjectFileEntry";
import type { ProjectTemplateInfo } from "../bindings/ProjectTemplateInfo";
import type { BuildProjectResult } from "../bindings/BuildProjectResult";
import type { ProjectAiMessage } from "../bindings/ProjectAiMessage";
import type { ProjectAiEditResult } from "../bindings/ProjectAiEditResult";
import type { VoiceConfig } from "../bindings/VoiceConfig";
import type { VoiceState } from "../bindings/VoiceState";
import type { AudioDeviceInfo } from "../bindings/AudioDeviceInfo";
import type { WhisperModelInfo } from "../bindings/WhisperModelInfo";
import type { TtsVoiceInfo } from "../bindings/TtsVoiceInfo";
import type { ActiveVoiceDownloads } from "../bindings/ActiveVoiceDownloads";
import type { IntegrationSettings } from "../bindings/IntegrationSettings";
import type { DetectedApp } from "../bindings/DetectedApp";
import type { CustomAppInput } from "../bindings/CustomAppInput";
import type { SpotifyStatus } from "../bindings/SpotifyStatus";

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
  completeSetup: (args: {
    activeModel: string;
    whisperModel?: string;
    ttsVoice?: string;
    enableWakeWord?: boolean;
    enableAutostart?: boolean;
  }) => invoke<void>("complete_setup", args),

  // Chat & Agent (M3)
  listConversations: () => invoke<Conversation[]>("list_conversations"),
  createConversation: (title?: string) => invoke<Conversation>("create_conversation", { title }),
  deleteConversation: (conversationId: string) =>
    invoke<void>("delete_conversation", { conversationId }),
  getMessages: (conversationId: string) => invoke<ChatMessage[]>("get_messages", { conversationId }),
  sendChatMessage: (conversationId: string, content: string, autoSpeak?: boolean) =>
    invoke<void>("send_chat_message", {
      conversationId,
      content,
      autoSpeak: autoSpeak ?? null,
    }),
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

  // Mail (M5)
  testMailAccount: (input: MailAccountInput) =>
    invoke<void>("test_mail_account", { input }),
  saveMailAccount: (input: MailAccountInput) =>
    invoke<MailAccount>("save_mail_account", { input }),
  listMailAccounts: () => invoke<MailAccount[]>("list_mail_accounts"),
  deleteMailAccount: (accountId: string) =>
    invoke<void>("delete_mail_account", { accountId }),
  syncMailInbox: (accountId: string, limit?: number) =>
    invoke<number>("sync_mail_inbox", { accountId, limit }),
  listMailMessages: (
    accountId?: string,
    query?: string,
    limit?: number,
    folder?: string
  ) => invoke<MailMessageSummary[]>("list_mail_messages", { accountId, query, limit, folder }),
  readMailMessage: (id: string) => invoke<MailMessageDetail>("read_mail_message", { id }),
  sendMailMessage: (input: SendMailInput) =>
    invoke<void>("send_mail_message", { input }),
  listMailDrafts: () => invoke<MailDraft[]>("list_mail_drafts"),
  saveMailDraft: (args: {
    accountId: string;
    toAddrs: string;
    cc: string;
    subject: string;
    body: string;
    inReplyTo?: string | null;
  }) => invoke<MailDraft>("save_mail_draft", args),
  deleteMailDraft: (id: string) => invoke<void>("delete_mail_draft", { id }),
  listMailContacts: (query?: string) =>
    invoke<MailContact[]>("list_mail_contacts", { query }),
  saveMailContact: (input: MailContactInput) =>
    invoke<MailContact>("save_mail_contact", { input }),
  deleteMailContact: (contactId: string) =>
    invoke<void>("delete_mail_contact", { contactId }),

  // Projects (M6)
  getWorkspaceDir: () => invoke<string>("get_workspace_dir"),
  setWorkspaceDir: (path: string) => invoke<string>("set_workspace_dir", { path }),
  listProjects: () => invoke<ProjectRecord[]>("list_projects"),
  createProject: (name: string, template: string) =>
    invoke<ProjectRecord>("create_project", { name, template }),
  deleteProject: (projectId: string) => invoke<void>("delete_project", { projectId }),
  listProjectFiles: (projectId: string) =>
    invoke<ProjectFileEntry[]>("list_project_files", { projectId }),
  readProjectFile: (projectId: string, path: string) =>
    invoke<string>("read_project_file", { projectId, path }),
  writeProjectFile: (projectId: string, path: string, content: string) =>
    invoke<void>("write_project_file", { projectId, path, content }),
  runProjectCommand: (projectId: string, command: string) =>
    invoke<number | null>("run_project_command", { projectId, command }),
  stopProjectCommand: (projectId: string) =>
    invoke<void>("stop_project_command", { projectId }),
  startPreview: (projectId: string) => invoke<string>("start_preview", { projectId }),
  listProjectTemplates: () => invoke<ProjectTemplateInfo[]>("list_project_templates"),
  deleteProjectFile: (projectId: string, path: string) =>
    invoke<void>("delete_project_file", { projectId, path }),
  buildProjectWithAi: (
    prompt: string,
    templateOverride?: string | null,
    nameOverride?: string | null
  ) =>
    invoke<BuildProjectResult>("build_project_with_ai", {
      prompt,
      templateOverride: templateOverride ?? null,
      nameOverride: nameOverride ?? null,
    }),
  startProjectTerminal: (projectId: string, cols: number, rows: number) =>
    invoke<boolean>("start_project_terminal", { projectId, cols, rows }),
  writeProjectTerminal: (projectId: string, data: string) =>
    invoke<void>("write_project_terminal", { projectId, data }),
  resizeProjectTerminal: (projectId: string, cols: number, rows: number) =>
    invoke<void>("resize_project_terminal", { projectId, cols, rows }),
  closeProjectTerminal: (projectId: string) =>
    invoke<void>("close_project_terminal", { projectId }),
  projectAiChat: (
    projectId: string,
    instruction: string,
    activeFile: string | null,
    history: ProjectAiMessage[]
  ) =>
    invoke<ProjectAiEditResult>("project_ai_chat", {
      projectId,
      instruction,
      activeFile,
      history,
    }),
  cancelProjectAi: (projectId: string) =>
    invoke<void>("cancel_project_ai", { projectId }),

  // Voice & Wake Word
  getVoiceConfig: () => invoke<VoiceConfig>("get_voice_config"),
  setVoiceConfig: (config: VoiceConfig) =>
    invoke<VoiceConfig>("set_voice_config", { config }),
  getVoiceState: () => invoke<VoiceState>("get_voice_state"),
  listAudioInputs: () => invoke<AudioDeviceInfo[]>("list_audio_inputs"),
  listWhisperModels: () => invoke<WhisperModelInfo[]>("list_whisper_models"),
  downloadWhisperModel: (modelId: string) =>
    invoke<void>("download_whisper_model", { modelId }),
  cancelWhisperDownload: () => invoke<void>("cancel_whisper_download"),
  getActiveVoiceDownloads: () => invoke<ActiveVoiceDownloads>("get_active_voice_downloads"),
  startVoiceListening: () => invoke<void>("start_voice_listening"),
  stopVoiceListening: () => invoke<void>("stop_voice_listening"),
  speakText: (text: string) => invoke<void>("speak_text", { text }),
  stopSpeaking: () => invoke<void>("stop_speaking"),
  toggleWakeWord: (enabled: boolean) =>
    invoke<VoiceConfig>("toggle_wake_word", { enabled }),
  getRecommendedWhisperModel: () => invoke<string>("get_recommended_whisper_model"),
  listTtsVoices: () => invoke<TtsVoiceInfo[]>("list_tts_voices"),
  downloadTtsVoice: (voiceId: string) => invoke<void>("download_tts_voice", { voiceId }),
  cancelTtsDownload: () => invoke<void>("cancel_tts_download"),

  // OS File System, Browser, Spotify & Third-Party Apps / Editors
  getIntegrationSettings: () => invoke<IntegrationSettings>("get_integration_settings"),
  setIntegrationSettings: (config: IntegrationSettings) =>
    invoke<IntegrationSettings>("set_integration_settings", { config }),
  listConnectedApps: () => invoke<DetectedApp[]>("list_connected_apps"),
  saveCustomApp: (input: CustomAppInput) => invoke<DetectedApp>("save_custom_app", { input }),
  deleteCustomApp: (id: string) => invoke<void>("delete_custom_app", { id }),
  launchConnectedApp: (appQuery: string, targetPath?: string) =>
    invoke<DetectedApp>("launch_connected_app", {
      appQuery,
      targetPath: targetPath ?? null,
    }),
  openBrowserUrl: (url: string, browser?: string) =>
    invoke<string>("open_browser_url", { url, browser: browser ?? null }),
  getSpotifyStatus: () => invoke<SpotifyStatus>("get_spotify_status"),
  controlSpotify: (action: string, query?: string, volume?: number) =>
    invoke<unknown>("control_spotify", {
      action,
      query: query ?? null,
      volume: volume ?? null,
    }),
};
