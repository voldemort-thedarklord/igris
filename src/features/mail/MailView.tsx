import { useEffect, useState } from "react";
import { format } from "date-fns";
import {
  FileText,
  Mail,
  PenSquare,
  Plus,
  RefreshCw,
  Reply,
  Search,
  Send,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  UserPlus,
  Users,
} from "lucide-react";
import { api, normalizeError } from "../../lib/api";
import { Modal } from "../../components/Modal";
import { DarkSelect } from "../../components/DarkSelect";
import type { MailAccount } from "../../bindings/MailAccount";
import type { MailAccountInput } from "../../bindings/MailAccountInput";
import type { MailContact } from "../../bindings/MailContact";
import type { MailMessageSummary } from "../../bindings/MailMessageSummary";
import type { MailMessageDetail } from "../../bindings/MailMessageDetail";
import type { MailDraft } from "../../bindings/MailDraft";

function parseNameAndEmail(raw: string): { name: string; email: string } {
  const angleMatch = raw.match(/^\s*"?([^"<]*?)"?\s*<([^>]+)>\s*$/);
  if (angleMatch) {
    const name = angleMatch[1].trim();
    const email = angleMatch[2].trim();
    return { name: name || email.split("@")[0] || "", email };
  }
  const clean = raw.trim();
  return { name: clean.split("@")[0] || "", email: clean };
}

type ProviderPreset = "gmail" | "outlook" | "custom";

const PRESETS: Record<
  ProviderPreset,
  { imapHost: string; imapPort: number; smtpHost: string; smtpPort: number; security: string }
> = {
  gmail: {
    imapHost: "imap.gmail.com",
    imapPort: 993,
    smtpHost: "smtp.gmail.com",
    smtpPort: 465,
    security: "tls",
  },
  outlook: {
    imapHost: "outlook.office365.com",
    imapPort: 993,
    smtpHost: "smtp-mail.outlook.com",
    smtpPort: 587,
    security: "starttls",
  },
  custom: {
    imapHost: "",
    imapPort: 993,
    smtpHost: "",
    smtpPort: 465,
    security: "tls",
  },
};

export function MailView() {
  const [accounts, setAccounts] = useState<MailAccount[]>([]);
  const [selectedAccountId, setSelectedAccountId] = useState<string | null>(null);
  const [tab, setTab] = useState<"inbox" | "sent" | "spam" | "drafts" | "contacts">("inbox");
  const [inboxMessages, setInboxMessages] = useState<MailMessageSummary[]>([]);
  const [sentMessages, setSentMessages] = useState<MailMessageSummary[]>([]);
  const [spamMessages, setSpamMessages] = useState<MailMessageSummary[]>([]);
  const [drafts, setDrafts] = useState<MailDraft[]>([]);
  const [contacts, setContacts] = useState<MailContact[]>([]);
  const [selectedMsg, setSelectedMsg] = useState<MailMessageDetail | null>(null);
  const [search, setSearch] = useState("");
  const [syncing, setSyncing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);

  // Save contact modal
  const [contactOpen, setContactOpen] = useState(false);
  const [contactName, setContactName] = useState("");
  const [contactEmail, setContactEmail] = useState("");
  const [contactNotes, setContactNotes] = useState("");
  const [savingContact, setSavingContact] = useState(false);

  // Add account modal
  const [addOpen, setAddOpen] = useState(false);
  const [preset, setPreset] = useState<ProviderPreset>("gmail");
  const [accForm, setAccForm] = useState<MailAccountInput>({
    name: "",
    email: "",
    imap_host: PRESETS.gmail.imapHost,
    imap_port: PRESETS.gmail.imapPort,
    smtp_host: PRESETS.gmail.smtpHost,
    smtp_port: PRESETS.gmail.smtpPort,
    smtp_security: PRESETS.gmail.security,
    username: "",
    password: "",
  });
  const [testingConn, setTestingConn] = useState(false);
  const [connOk, setConnOk] = useState(false);

  // Compose modal
  const [composeOpen, setComposeOpen] = useState(false);
  const [composeTo, setComposeTo] = useState("");
  const [composeCc, setComposeCc] = useState("");
  const [composeSubject, setComposeSubject] = useState("");
  const [composeBody, setComposeBody] = useState("");
  const [composeInReplyTo, setComposeInReplyTo] = useState<string | null>(null);
  const [sending, setSending] = useState(false);

  const loadAll = async () => {
    const accs = await api.listMailAccounts();
    setAccounts(accs);
    const activeAcc = selectedAccountId ?? accs[0]?.id ?? null;
    if (!selectedAccountId && activeAcc) setSelectedAccountId(activeAcc);
    const [inbox, sent, spam, drs, cnts] = await Promise.all([
      api.listMailMessages(activeAcc ?? undefined, search || undefined, 100, "INBOX"),
      api.listMailMessages(activeAcc ?? undefined, search || undefined, 100, "SENT"),
      api.listMailMessages(activeAcc ?? undefined, search || undefined, 100, "SPAM"),
      api.listMailDrafts(),
      api.listMailContacts(),
    ]);
    setInboxMessages(inbox);
    setSentMessages(sent);
    setSpamMessages(spam);
    setDrafts(drs);
    setContacts(cnts);
  };

  useEffect(() => {
    void loadAll();
  }, [selectedAccountId]);

  const handleSearchSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (tab === "contacts") {
      const cnts = await api.listMailContacts(search || undefined);
      setContacts(cnts);
      return;
    }
    const folder = tab === "sent" ? "SENT" : tab === "spam" ? "SPAM" : "INBOX";
    const msgs = await api.listMailMessages(
      selectedAccountId ?? undefined,
      search || undefined,
      100,
      folder
    );
    if (folder === "SENT") setSentMessages(msgs);
    else if (folder === "SPAM") setSpamMessages(msgs);
    else setInboxMessages(msgs);
  };

  const handleSync = async () => {
    if (!selectedAccountId) return;
    setSyncing(true);
    setError(null);
    try {
      const count = await api.syncMailInbox(selectedAccountId, 100);
      setStatus(`Synced ${count} message(s) across Inbox, Sent & Spam.`);
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setSyncing(false);
    }
  };

  const handleOpenMessage = async (id: string) => {
    setError(null);
    const detail = await api.readMailMessage(id);
    setSelectedMsg(detail);
    const markSeen = (prev: MailMessageSummary[]) =>
      prev.map((m) => (m.id === id ? { ...m, seen: true } : m));
    setInboxMessages(markSeen);
    setSentMessages(markSeen);
    setSpamMessages(markSeen);
  };

  const handlePresetChange = (next: ProviderPreset) => {
    setPreset(next);
    const p = PRESETS[next];
    setConnOk(false);
    setAccForm((f) => ({
      ...f,
      imap_host: p.imapHost,
      imap_port: p.imapPort,
      smtp_host: p.smtpHost,
      smtp_port: p.smtpPort,
      smtp_security: p.security,
    }));
  };

  const handleTestAccount = async () => {
    setTestingConn(true);
    setError(null);
    setConnOk(false);
    try {
      await api.testMailAccount({
        ...accForm,
        username: accForm.username || accForm.email,
      });
      setConnOk(true);
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setTestingConn(false);
    }
  };

  const handleSaveAccount = async () => {
    setError(null);
    try {
      const created = await api.saveMailAccount({
        ...accForm,
        username: accForm.username || accForm.email,
      });
      setAddOpen(false);
      setSelectedAccountId(created.id);
      setAccForm((f) => ({ ...f, password: "" }));
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    }
  };

  const openCompose = (replyTo?: MailMessageDetail) => {
    if (replyTo) {
      setComposeTo(replyTo.from_addr);
      setComposeSubject(
        replyTo.subject.toLowerCase().startsWith("re:")
          ? replyTo.subject
          : `Re: ${replyTo.subject}`
      );
      setComposeBody(`\n\n--- On ${format(new Date(replyTo.date_ts * 1000), "PPp")}, ${replyTo.from_addr} wrote:\n> ${replyTo.body_text.replace(/\n/g, "\n> ")}`);
      setComposeInReplyTo(replyTo.message_id);
    } else {
      setComposeTo("");
      setComposeCc("");
      setComposeSubject("");
      setComposeBody("");
      setComposeInReplyTo(null);
    }
    setComposeOpen(true);
  };

  const handleSend = async () => {
    if (!selectedAccountId) return;
    setSending(true);
    setError(null);
    try {
      await api.sendMailMessage({
        account_id: selectedAccountId,
        to: composeTo,
        cc: composeCc || null,
        subject: composeSubject,
        body: composeBody,
        in_reply_to: composeInReplyTo,
      });
      setComposeOpen(false);
      setStatus("Email sent.");
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setSending(false);
    }
  };

  const openContactModal = (prefillName = "", prefillEmail = "", prefillNotes = "") => {
    setError(null);
    setContactName(prefillName);
    setContactEmail(prefillEmail);
    setContactNotes(prefillNotes);
    setContactOpen(true);
  };

  const handleSaveContact = async () => {
    setSavingContact(true);
    setError(null);
    try {
      const saved = await api.saveMailContact({
        name: contactName,
        email: contactEmail,
        notes: contactNotes.trim() ? contactNotes.trim() : null,
      });
      setContactOpen(false);
      setStatus(`Saved contact ${saved.name} <${saved.email}>.`);
      await loadAll();
    } catch (err) {
      setError(normalizeError(err).message);
    } finally {
      setSavingContact(false);
    }
  };

  const handleSaveDraft = async () => {
    if (!selectedAccountId) return;
    await api.saveMailDraft({
      accountId: selectedAccountId,
      toAddrs: composeTo,
      cc: composeCc,
      subject: composeSubject,
      body: composeBody,
      inReplyTo: composeInReplyTo,
    });
    setComposeOpen(false);
    await loadAll();
  };

  return (
    <div className="flex h-full overflow-hidden">
      {/* Left account & folder column */}
      <aside className="flex w-60 shrink-0 flex-col border-r border-border bg-surface/60">
        <div className="flex items-center justify-between border-b border-border px-3.5 py-3">
          <span className="text-xs font-medium text-muted">Accounts</span>
          <button
            type="button"
            onClick={() => {
              setError(null);
              setConnOk(false);
              setAddOpen(true);
            }}
            className="inline-flex items-center gap-1 rounded-lg bg-surface-2 px-2 py-1 text-xs text-text hover:bg-accent/15 hover:text-accent"
          >
            <Plus className="h-3.5 w-3.5" /> Add
          </button>
        </div>

        <div className="p-2 space-y-1">
          {accounts.length === 0 ? (
            <div className="px-2 py-4 text-xs text-muted">
              No accounts connected. Credentials are stored only in OS Credential Manager.
            </div>
          ) : (
            accounts.map((acc) => (
              <div
                key={acc.id}
                className={`group flex items-center justify-between rounded-xl px-2.5 py-2 text-xs ${
                  acc.id === selectedAccountId
                    ? "bg-surface-2 text-text"
                    : "text-muted hover:bg-surface-2/60"
                }`}
              >
                <button
                  type="button"
                  onClick={() => setSelectedAccountId(acc.id)}
                  className="flex-1 truncate text-left"
                >
                  <div className="truncate font-medium">{acc.name}</div>
                  <div className="truncate text-[10px] text-muted">{acc.email}</div>
                </button>
                <button
                  type="button"
                  aria-label={`Remove ${acc.email}`}
                  onClick={() =>
                    void api.deleteMailAccount(acc.id).then(() => {
                      if (selectedAccountId === acc.id) setSelectedAccountId(null);
                      void loadAll();
                    })
                  }
                  className="ml-1 rounded p-1 opacity-0 group-hover:opacity-100 hover:text-red-300"
                >
                  <Trash2 className="h-3 w-3" />
                </button>
              </div>
            ))
          )}
        </div>

        <div className="mt-2 border-t border-border p-2 space-y-1 text-xs">
          <button
            type="button"
            onClick={() => setTab("inbox")}
            className={`flex w-full items-center gap-2 rounded-xl px-3 py-2 ${
              tab === "inbox" ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
            }`}
          >
            <Mail className="h-3.5 w-3.5" /> Inbox ({inboxMessages.length})
          </button>
          <button
            type="button"
            onClick={() => setTab("sent")}
            className={`flex w-full items-center gap-2 rounded-xl px-3 py-2 ${
              tab === "sent" ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
            }`}
          >
            <Send className="h-3.5 w-3.5" /> Sent ({sentMessages.length})
          </button>
          <button
            type="button"
            onClick={() => setTab("spam")}
            className={`flex w-full items-center gap-2 rounded-xl px-3 py-2 ${
              tab === "spam" ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
            }`}
          >
            <ShieldAlert className="h-3.5 w-3.5" /> Spam ({spamMessages.length})
          </button>
          <button
            type="button"
            onClick={() => setTab("drafts")}
            className={`flex w-full items-center gap-2 rounded-xl px-3 py-2 ${
              tab === "drafts" ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
            }`}
          >
            <FileText className="h-3.5 w-3.5" /> Drafts ({drafts.length})
          </button>
          <button
            type="button"
            onClick={() => setTab("contacts")}
            className={`flex w-full items-center gap-2 rounded-xl px-3 py-2 ${
              tab === "contacts" ? "bg-accent/15 text-accent" : "text-muted hover:text-text"
            }`}
          >
            <Users className="h-3.5 w-3.5" /> Contacts ({contacts.length})
          </button>
        </div>
      </aside>

      {/* Message list */}
      <div className="flex w-80 shrink-0 flex-col border-r border-border">
        <div className="flex items-center gap-2 border-b border-border p-3">
          <form onSubmit={(e) => void handleSearchSubmit(e)} className="relative flex-1">
            <Search className="absolute top-2 left-2.5 h-3.5 w-3.5 text-muted" />
            <input
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={
                tab === "contacts"
                  ? "Search contacts..."
                  : tab === "sent"
                  ? "Search sent..."
                  : tab === "spam"
                  ? "Search spam..."
                  : "Search cached mail..."
              }
              className="w-full rounded-xl border border-border bg-surface-2 py-1.5 pr-2 pl-8 text-xs text-text"
            />
          </form>
          {tab === "contacts" ? (
            <button
              type="button"
              onClick={() => openContactModal()}
              title="Add contact"
              className="inline-flex items-center gap-1 rounded-xl bg-accent px-2.5 py-1.5 text-xs font-medium text-bg hover:opacity-90"
            >
              <UserPlus className="h-3.5 w-3.5" /> Add
            </button>
          ) : (
            <>
              <button
                type="button"
                disabled={!selectedAccountId || syncing}
                onClick={() => void handleSync()}
                title="Sync Inbox, Sent & Spam"
                className="rounded-xl border border-border p-1.5 text-text hover:bg-surface-2 disabled:opacity-40"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${syncing ? "animate-spin" : ""}`} />
              </button>
              <button
                type="button"
                disabled={!selectedAccountId}
                onClick={() => openCompose()}
                title="Compose"
                className="rounded-xl bg-accent p-1.5 text-bg hover:opacity-90 disabled:opacity-40"
              >
                <PenSquare className="h-3.5 w-3.5" />
              </button>
            </>
          )}
        </div>

        {(error || status) && (
          <div
            className={`border-b border-border px-3 py-2 text-[11px] ${
              error ? "bg-red-500/10 text-red-200" : "bg-surface text-muted"
            }`}
          >
            {error ?? status}
          </div>
        )}

        <div className="flex-1 overflow-y-auto divide-y divide-border">
          {tab === "inbox" || tab === "sent" || tab === "spam" ? (
            (() => {
              const activeList =
                tab === "sent"
                  ? sentMessages
                  : tab === "spam"
                  ? spamMessages
                  : inboxMessages;
              const emptyText =
                tab === "sent"
                  ? "No sent messages yet. Send an email or click Sync."
                  : tab === "spam"
                  ? "No spam messages cached. Click Sync to check Spam/Junk."
                  : "No cached messages. Connect an account and click Sync.";

              return (
                <>
                  {tab === "spam" && (
                    <div className="border-b border-amber-500/20 bg-amber-500/10 px-3.5 py-2 text-[11px] text-amber-200">
                      Spam folder — remote images &amp; links are stripped; messages here are
                      untrusted.
                    </div>
                  )}
                  {activeList.length === 0 ? (
                    <div className="p-6 text-center text-xs text-muted">{emptyText}</div>
                  ) : (
                    activeList.map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        onClick={() => void handleOpenMessage(m.id)}
                        className={`block w-full px-3.5 py-3 text-left text-xs transition-colors hover:bg-surface-2 ${
                          selectedMsg?.id === m.id ? "bg-surface-2" : ""
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span
                            className={`truncate ${
                              m.seen ? "text-muted" : "font-semibold text-text"
                            }`}
                          >
                            {tab === "sent"
                              ? `To: ${m.to_addrs || "(unknown)"}`
                              : m.from_addr || "(unknown)"}
                          </span>
                          <span className="shrink-0 text-[10px] text-muted">
                            {format(new Date(m.date_ts * 1000), "MMM d")}
                          </span>
                        </div>
                        <div
                          className={`mt-0.5 truncate ${
                            m.seen ? "text-text" : "font-semibold text-text"
                          }`}
                        >
                          {m.subject}
                        </div>
                        <div className="mt-0.5 truncate text-[11px] text-muted">{m.snippet}</div>
                      </button>
                    ))
                  )}
                </>
              );
            })()
          ) : tab === "drafts" ? (
            drafts.length === 0 ? (
              <div className="p-6 text-center text-xs text-muted">No drafts saved.</div>
            ) : (
              drafts.map((d) => (
                <div key={d.id} className="flex items-start justify-between gap-2 p-3.5 text-xs">
                  <button
                    type="button"
                    onClick={() => {
                      setComposeTo(d.to_addrs);
                      setComposeCc(d.cc);
                      setComposeSubject(d.subject);
                      setComposeBody(d.body);
                      setComposeInReplyTo(d.in_reply_to);
                      setComposeOpen(true);
                    }}
                    className="flex-1 text-left"
                  >
                    <div className="font-medium text-text">{d.subject || "(no subject)"}</div>
                    <div className="text-[11px] text-muted">To: {d.to_addrs}</div>
                  </button>
                  <button
                    type="button"
                    onClick={() => void api.deleteMailDraft(d.id).then(loadAll)}
                    className="p-1 text-muted hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              ))
            )
          ) : contacts.length === 0 ? (
            <div className="p-6 text-center text-xs text-muted space-y-2">
              <div>No contacts saved yet.</div>
              <div className="text-[11px]">
                Save a name and email address so you can say &ldquo;send email to John&rdquo;.
              </div>
            </div>
          ) : (
            contacts
              .filter((c) => {
                const q = search.trim().toLowerCase();
                if (!q) return true;
                return (
                  c.name.toLowerCase().includes(q) ||
                  c.email.toLowerCase().includes(q) ||
                  c.notes.toLowerCase().includes(q)
                );
              })
              .map((c) => (
                <div
                  key={c.id}
                  className="flex items-start justify-between gap-2 p-3.5 text-xs hover:bg-surface-2/50"
                >
                  <button
                    type="button"
                    onClick={() => openContactModal(c.name, c.email, c.notes)}
                    className="min-w-0 flex-1 text-left"
                  >
                    <div className="truncate font-medium text-text">{c.name}</div>
                    <div className="truncate text-[11px] text-muted">{c.email}</div>
                    {c.notes && (
                      <div className="mt-0.5 truncate text-[10px] text-muted/80">{c.notes}</div>
                    )}
                  </button>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      disabled={!selectedAccountId}
                      title={`Email ${c.name}`}
                      onClick={() => {
                        setComposeTo(c.email);
                        setComposeCc("");
                        setComposeSubject("");
                        setComposeBody("");
                        setComposeInReplyTo(null);
                        setComposeOpen(true);
                      }}
                      className="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-accent disabled:opacity-40"
                    >
                      <Send className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      aria-label={`Delete contact ${c.name}`}
                      onClick={() => void api.deleteMailContact(c.id).then(loadAll)}
                      className="rounded-lg p-1.5 text-muted hover:text-red-300"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              ))
          )}
        </div>
      </div>

      {/* Reader pane */}
      <div className="flex flex-1 flex-col overflow-hidden">
        {selectedMsg ? (
          <>
            <header className="flex items-start justify-between gap-4 border-b border-border px-6 py-4">
              <div>
                <div className="flex items-center gap-2">
                  <h2 className="text-base font-medium text-text">{selectedMsg.subject}</h2>
                  {selectedMsg.folder.toUpperCase() === "SPAM" && (
                    <span className="rounded-full bg-amber-500/20 px-2 py-0.5 text-[10px] font-medium text-amber-300">
                      Spam
                    </span>
                  )}
                </div>
                <div className="mt-1 text-xs text-muted">
                  From: <span className="text-text">{selectedMsg.from_addr}</span> · To:{" "}
                  {selectedMsg.to_addrs}
                </div>
                <div className="mt-0.5 text-[11px] text-muted">
                  {format(new Date(selectedMsg.date_ts * 1000), "PPpp")}
                </div>
              </div>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => {
                    const rawAddr =
                      selectedMsg.folder.toUpperCase() === "SENT"
                        ? selectedMsg.to_addrs.split(",")[0] ?? selectedMsg.to_addrs
                        : selectedMsg.from_addr;
                    const parsed = parseNameAndEmail(rawAddr);
                    openContactModal(parsed.name, parsed.email);
                  }}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
                >
                  <UserPlus className="h-3.5 w-3.5" /> Save contact
                </button>
                <button
                  type="button"
                  onClick={() => openCompose(selectedMsg)}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-border px-3 py-1.5 text-xs text-text hover:bg-surface-2"
                >
                  <Reply className="h-3.5 w-3.5" /> Reply
                </button>
              </div>
            </header>
            <div className="flex-1 overflow-y-auto p-6">
              <pre className="whitespace-pre-wrap font-sans text-sm leading-relaxed text-text">
                {selectedMsg.body_text}
              </pre>
            </div>
          </>
        ) : (
          <div className="flex flex-1 items-center justify-center text-xs text-muted">
            Select a message to read (HTML remote content is stripped for privacy).
          </div>
        )}
      </div>

      {/* Add account modal */}
      <Modal open={addOpen} onClose={() => setAddOpen(false)} title="Connect Mail Account">
        <div className="space-y-3 text-xs">
          <div className="flex gap-2">
            {(["gmail", "outlook", "custom"] as const).map((p) => (
              <button
                key={p}
                type="button"
                onClick={() => handlePresetChange(p)}
                className={`rounded-xl border px-3 py-1.5 capitalize ${
                  preset === p
                    ? "border-accent bg-accent/15 text-accent"
                    : "border-border text-muted hover:text-text"
                }`}
              >
                {p}
              </button>
            ))}
          </div>

          <input
            type="text"
            placeholder="Display name (e.g. Work)"
            value={accForm.name}
            onChange={(e) => setAccForm({ ...accForm, name: e.target.value })}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="email"
            placeholder="Email address"
            value={accForm.email}
            onChange={(e) => setAccForm({ ...accForm, email: e.target.value })}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="password"
            placeholder="App password (stored in OS Credential Manager)"
            value={accForm.password}
            onChange={(e) => setAccForm({ ...accForm, password: e.target.value })}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />

          <div className="grid grid-cols-2 gap-2">
            <input
              type="text"
              placeholder="IMAP host"
              value={accForm.imap_host}
              onChange={(e) => setAccForm({ ...accForm, imap_host: e.target.value })}
              className="rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
            <input
              type="number"
              placeholder="IMAP port"
              value={accForm.imap_port}
              onChange={(e) => setAccForm({ ...accForm, imap_port: Number(e.target.value) })}
              className="rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
            <input
              type="text"
              placeholder="SMTP host"
              value={accForm.smtp_host}
              onChange={(e) => setAccForm({ ...accForm, smtp_host: e.target.value })}
              className="rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
            <input
              type="number"
              placeholder="SMTP port"
              value={accForm.smtp_port}
              onChange={(e) => setAccForm({ ...accForm, smtp_port: Number(e.target.value) })}
              className="rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
            />
          </div>

          {connOk && (
            <div className="flex items-center gap-1.5 text-emerald-400">
              <ShieldCheck className="h-4 w-4" /> IMAP &amp; SMTP connection verified.
            </div>
          )}

          <div className="flex items-center justify-between pt-2">
            <button
              type="button"
              disabled={testingConn}
              onClick={() => void handleTestAccount()}
              className="rounded-xl border border-border px-3.5 py-2 text-text hover:bg-surface-2 disabled:opacity-50"
            >
              {testingConn ? "Testing..." : "Test connection"}
            </button>
            <button
              type="button"
              onClick={() => void handleSaveAccount()}
              className="rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90"
            >
              Save account
            </button>
          </div>
        </div>
      </Modal>

      {/* Compose / Reply modal */}
      <Modal
        open={composeOpen}
        onClose={() => setComposeOpen(false)}
        title={composeInReplyTo ? "Reply" : "Compose Email"}
        maxWidthClass="max-w-xl"
      >
        <div className="space-y-3 text-xs">
          {contacts.length > 0 && (
            <DarkSelect
              ariaLabel="Pick saved contact"
              value={contacts.some((c) => c.email === composeTo) ? composeTo : ""}
              placeholder="Pick from saved contacts..."
              onChange={(val) => setComposeTo(val)}
              options={contacts.map((c) => ({
                value: c.email,
                label: c.name,
                sublabel: c.email,
              }))}
            />
          )}
          <input
            type="text"
            placeholder="To (email address or saved contact name)"
            value={composeTo}
            onChange={(e) => setComposeTo(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="text"
            placeholder="CC (optional)"
            value={composeCc}
            onChange={(e) => setComposeCc(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="text"
            placeholder="Subject"
            value={composeSubject}
            onChange={(e) => setComposeSubject(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <textarea
            rows={8}
            placeholder="Message body..."
            value={composeBody}
            onChange={(e) => setComposeBody(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <div className="flex justify-between pt-2">
            <button
              type="button"
              onClick={() => void handleSaveDraft()}
              className="rounded-xl border border-border px-4 py-2 text-text hover:bg-surface-2"
            >
              Save draft
            </button>
            <button
              type="button"
              disabled={sending || !composeTo.trim()}
              onClick={() => void handleSend()}
              className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90 disabled:opacity-40"
            >
              <Send className="h-3.5 w-3.5" /> {sending ? "Sending..." : "Send"}
            </button>
          </div>
        </div>
      </Modal>

      {/* Save contact modal */}
      <Modal
        open={contactOpen}
        onClose={() => setContactOpen(false)}
        title="Save Contact"
      >
        <div className="space-y-3 text-xs">
          <input
            type="text"
            placeholder="Name (e.g. Mom, John Smith)"
            value={contactName}
            onChange={(e) => setContactName(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="email"
            placeholder="Email address"
            value={contactEmail}
            onChange={(e) => setContactEmail(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <input
            type="text"
            placeholder="Notes (optional)"
            value={contactNotes}
            onChange={(e) => setContactNotes(e.target.value)}
            className="w-full rounded-xl border border-border bg-surface-2 px-3 py-2 text-text"
          />
          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setContactOpen(false)}
              className="rounded-xl border border-border px-4 py-2 text-text hover:bg-surface-2"
            >
              Cancel
            </button>
            <button
              type="button"
              disabled={savingContact || !contactName.trim() || !contactEmail.trim()}
              onClick={() => void handleSaveContact()}
              className="rounded-xl bg-accent px-4 py-2 font-medium text-bg hover:opacity-90 disabled:opacity-40"
            >
              {savingContact ? "Saving..." : "Save contact"}
            </button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
