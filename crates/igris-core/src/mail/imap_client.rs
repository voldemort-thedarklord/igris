use std::io::{Read, Write};

use imap::types::NameAttribute;

use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::mail::store::{
    get_mail_account, mail_secret_user, parse_mime_message, upsert_mail_message,
};
use crate::secrets::{SecretStore, KEYRING_SERVICE};

const SENT_FALLBACKS: &[&str] = &[
    "[Gmail]/Sent Mail",
    "Sent",
    "Sent Items",
    "Sent Messages",
    "Sent Mail",
    "INBOX.Sent",
];

const SPAM_FALLBACKS: &[&str] = &[
    "[Gmail]/Spam",
    "Spam",
    "Junk",
    "Junk Email",
    "Bulk Mail",
    "INBOX.Spam",
    "INBOX.Junk",
];

/// Selects the matching IMAP mailbox by RFC 6154 SPECIAL-USE attribute first (e.g. `\\Sent`, `\\Junk`),
/// falling back to known Gmail / Outlook / IMAP folder names.
pub fn pick_special_folder(
    mailboxes: &[(String, Vec<String>, bool)],
    attr: &str,
    fallbacks: &[&str],
) -> Option<String> {
    for (name, attrs, no_select) in mailboxes {
        if *no_select {
            continue;
        }
        if attrs.iter().any(|a| a.eq_ignore_ascii_case(attr)) {
            return Some(name.clone());
        }
    }

    for candidate in fallbacks {
        if let Some((name, _, _)) = mailboxes
            .iter()
            .find(|(n, _, ns)| !*ns && n.eq_ignore_ascii_case(candidate))
        {
            return Some(name.clone());
        }
    }

    None
}

pub fn test_imap_connection(
    host: &str,
    port: u16,
    username: &str,
    password: &str,
) -> AppResult<()> {
    let tls = native_tls::TlsConnector::builder()
        .build()
        .map_err(|e| AppError::network(format!("TLS init failed: {e}")))?;
    let client = imap::connect((host, port), host, &tls)
        .map_err(|e| AppError::network(format!("IMAP connect failed: {e}")))?;
    let mut session = client
        .login(username, password)
        .map_err(|(e, _)| {
            AppError::new(
                crate::error::ErrorKind::PermissionDenied,
                format!("IMAP login failed: {e}"),
            )
        })?;
    let _ = session.logout();
    Ok(())
}

fn sync_single_folder<T: Read + Write>(
    session: &mut imap::Session<T>,
    db: &Database,
    account_id: &str,
    remote_folder: &str,
    canonical_folder: &str,
    limit: usize,
) -> AppResult<usize> {
    let mailbox = session
        .select(remote_folder)
        .map_err(|e| AppError::network(format!("Failed to select {remote_folder}: {e}")))?;

    let total = mailbox.exists;
    if total == 0 {
        return Ok(0);
    }

    let start = total.saturating_sub(limit.max(1) as u32 - 1).max(1);
    let seq_range = format!("{start}:{total}");
    let fetches = session
        .fetch(seq_range, "(UID FLAGS BODY.PEEK[])")
        .map_err(|e| AppError::network(format!("IMAP fetch failed in {remote_folder}: {e}")))?;

    let mut count = 0usize;
    for fetch in fetches.iter() {
        let uid = fetch.uid.unwrap_or(fetch.message) as i64;
        let seen = fetch
            .flags()
            .iter()
            .any(|f| matches!(f, imap::types::Flag::Seen));
        if let Some(raw) = fetch.body() {
            if let Ok(parsed) = parse_mime_message(raw) {
                upsert_mail_message(db, account_id, canonical_folder, uid, seen, &parsed)?;
                count += 1;
            }
        }
    }

    Ok(count)
}

pub fn sync_inbox_blocking(
    db: &Database,
    secrets: &dyn SecretStore,
    account_id: &str,
    limit: usize,
) -> AppResult<usize> {
    let account = get_mail_account(db, account_id)?;
    let password = secrets
        .get_secret(KEYRING_SERVICE, &mail_secret_user(&account.id))?
        .ok_or_else(|| AppError::secret("Mail password not found in OS credential store."))?;

    let tls = native_tls::TlsConnector::builder()
        .build()
        .map_err(|e| AppError::network(format!("TLS init failed: {e}")))?;
    let client = imap::connect((account.imap_host.as_str(), account.imap_port), &account.imap_host, &tls)
        .map_err(|e| AppError::network(format!("IMAP connect failed: {e}")))?;
    let mut session = client
        .login(&account.username, &password)
        .map_err(|(e, _)| {
            AppError::new(
                crate::error::ErrorKind::PermissionDenied,
                format!("IMAP login failed: {e}"),
            )
        })?;

    let mut total_synced = sync_single_folder(
        &mut session,
        db,
        &account.id,
        "INBOX",
        "INBOX",
        limit,
    )?;

    if let Ok(names) = session.list(None, Some("*")) {
        let mailboxes: Vec<(String, Vec<String>, bool)> = names
            .iter()
            .map(|entry| {
                let mut no_select = false;
                let mut attrs = Vec::new();
                for a in entry.attributes() {
                    match a {
                        NameAttribute::NoSelect => no_select = true,
                        NameAttribute::Custom(c) => attrs.push(c.as_ref().to_string()),
                        _ => {}
                    }
                }
                (entry.name().to_string(), attrs, no_select)
            })
            .collect();

        let sub_limit = limit.min(50);

        if let Some(sent_folder) = pick_special_folder(&mailboxes, "\\Sent", SENT_FALLBACKS) {
            match sync_single_folder(
                &mut session,
                db,
                &account.id,
                &sent_folder,
                "SENT",
                sub_limit,
            ) {
                Ok(n) => total_synced += n,
                Err(err) => {
                    tracing::warn!(folder = %sent_folder, error = %err.message, "Sent folder sync failed");
                }
            }
        }

        if let Some(spam_folder) = pick_special_folder(&mailboxes, "\\Junk", SPAM_FALLBACKS) {
            match sync_single_folder(
                &mut session,
                db,
                &account.id,
                &spam_folder,
                "SPAM",
                sub_limit,
            ) {
                Ok(n) => total_synced += n,
                Err(err) => {
                    tracing::warn!(folder = %spam_folder, error = %err.message, "Spam folder sync failed");
                }
            }
        }
    }

    let _ = session.logout();
    Ok(total_synced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_gmail_outlook_and_fallback_sent_spam_folders() {
        let gmail = vec![
            ("INBOX".into(), vec![], false),
            ("[Gmail]".into(), vec![], true),
            ("[Gmail]/Sent Mail".into(), vec!["\\Sent".into()], false),
            ("[Gmail]/Spam".into(), vec!["\\Junk".into()], false),
        ];
        assert_eq!(
            pick_special_folder(&gmail, "\\Sent", SENT_FALLBACKS).as_deref(),
            Some("[Gmail]/Sent Mail")
        );
        assert_eq!(
            pick_special_folder(&gmail, "\\Junk", SPAM_FALLBACKS).as_deref(),
            Some("[Gmail]/Spam")
        );

        let outlook_no_attrs = vec![
            ("INBOX".into(), vec![], false),
            ("Sent Items".into(), vec![], false),
            ("Junk Email".into(), vec![], false),
        ];
        assert_eq!(
            pick_special_folder(&outlook_no_attrs, "\\Sent", SENT_FALLBACKS).as_deref(),
            Some("Sent Items")
        );
        assert_eq!(
            pick_special_folder(&outlook_no_attrs, "\\Junk", SPAM_FALLBACKS).as_deref(),
            Some("Junk Email")
        );
    }
}
