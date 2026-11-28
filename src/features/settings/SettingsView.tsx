import { ModelsSettings } from "./ModelsSettings";
import type { AppInfo } from "../../bindings/AppInfo";

interface SettingsViewProps {
  appInfo: AppInfo;
  onRefreshAppInfo: () => Promise<void>;
}

export function SettingsView({ appInfo, onRefreshAppInfo }: SettingsViewProps) {
  return (
    <div className="h-full overflow-y-auto p-8">
      <div className="mx-auto max-w-2xl space-y-6">
        <h1 className="text-lg font-medium text-text">Settings</h1>

        <ModelsSettings
          activeModel={appInfo.active_model}
          onActiveChanged={onRefreshAppInfo}
        />

        <section className="rounded-2xl border border-border bg-surface p-5 text-xs space-y-2.5">
          <h2 className="text-sm font-medium text-text">System &amp; Storage</h2>
          <div className="flex justify-between">
            <span className="text-muted">Version</span>
            <span>{appInfo.version}</span>
          </div>
          <div className="flex justify-between">
            <span className="text-muted">Platform</span>
            <span>{appInfo.platform}</span>
          </div>
          <div className="flex justify-between gap-4">
            <span className="text-muted shrink-0">Encrypted SQLite</span>
            <span className="truncate text-right text-muted">{appInfo.db_path}</span>
          </div>
          <div className="flex justify-between gap-4">
            <span className="text-muted shrink-0">Log Directory</span>
            <span className="truncate text-right text-muted">{appInfo.log_dir}</span>
          </div>
        </section>
      </div>
    </div>
  );
}
