import {
  Calendar,
  FolderCode,
  Mail,
  MessageSquare,
  Settings,
  Sparkles,
} from "lucide-react";
import type { NavSection } from "../lib/store";

interface SidebarProps {
  active: NavSection;
  onSelect: (section: NavSection) => void;
}

const NAV_ITEMS: { id: NavSection; label: string; shortcut: string; icon: typeof MessageSquare }[] = [
  { id: "chat", label: "Chat", shortcut: "Ctrl+1", icon: MessageSquare },
  { id: "calendar", label: "Calendar", shortcut: "Ctrl+2", icon: Calendar },
  { id: "mail", label: "Mail", shortcut: "Ctrl+3", icon: Mail },
  { id: "projects", label: "Projects", shortcut: "Ctrl+4", icon: FolderCode },
  { id: "settings", label: "Settings", shortcut: "Ctrl+5", icon: Settings },
];

export function Sidebar({ active, onSelect }: SidebarProps) {
  return (
    <aside
      aria-label="Primary Navigation"
      className="flex h-full w-16 shrink-0 flex-col items-center justify-between border-r border-border bg-surface py-4 select-none"
    >
      <div className="flex flex-col items-center gap-6">
        <div
          className="flex h-9 w-9 items-center justify-center rounded-xl bg-accent/15 text-accent"
          title="Igris"
        >
          <Sparkles className="h-4 w-4" />
        </div>

        <nav className="flex flex-col items-center gap-2">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const isActive = active === item.id;
            return (
              <button
                key={item.id}
                type="button"
                aria-label={item.label}
                aria-current={isActive ? "page" : undefined}
                title={`${item.label} (${item.shortcut})`}
                onClick={() => onSelect(item.id)}
                className={`group relative flex h-10 w-10 items-center justify-center rounded-xl transition-colors duration-150 ease-out ${
                  isActive
                    ? "bg-accent/15 text-accent"
                    : "text-muted hover:bg-surface-2 hover:text-text"
                }`}
              >
                <Icon className="h-[18px] w-[18px]" strokeWidth={1.8} />
                {isActive && (
                  <span className="absolute left-0 h-5 w-0.5 rounded-r bg-accent" />
                )}
              </button>
            );
          })}
        </nav>
      </div>

      <div className="text-[10px] font-medium tracking-wider text-muted/70">
        LOCAL
      </div>
    </aside>
  );
}
