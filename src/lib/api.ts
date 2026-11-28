import { invoke } from "@tauri-apps/api/core";
import type { AppInfo } from "../bindings/AppInfo";
import type { AppError } from "../bindings/AppError";
import type { OllamaStatus } from "../bindings/OllamaStatus";
import type { HardwareInfo } from "../bindings/HardwareInfo";
import type { ModelRecommendation } from "../bindings/ModelRecommendation";
import type { CatalogModel } from "../bindings/CatalogModel";
import type { DiskCheckResult } from "../bindings/DiskCheckResult";
import type { InstalledModel } from "../bindings/InstalledModel";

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
};
