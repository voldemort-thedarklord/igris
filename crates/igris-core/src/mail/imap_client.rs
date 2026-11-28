use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::mail::store::{
    get_mail_account, mail_secret_user, parse_mime_message, upsert_mail_message,
};
use crate::secrets::{SecretStore, KEYRING_SERVICE};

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
        .map_err(|(e, _)| AppError::new(crate::error::ErrorKind::PermissionDenied, format!("IMAP login failed: {e}")))?;
    let _ = session.logout();
    Ok(())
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
        .map_err(|(e, _)| AppError::new(crate::error::ErrorKind::PermissionDenied, format!("IMAP login failed: {e}")))?;

    let mailbox = session
        .select("INBOX")
        .map_err(|e| AppError::network(format!("Failed to select INBOX: {e}")))?;

    let total = mailbox.exists;
    if total == 0 {
        let _ = session.logout();
        return Ok(0);
    }

    let start = total.saturating_sub(limit.max(1) as u32 - 1).max(1);
    let seq_range = format!("{start}:{total}");
    let fetches = session
        .fetch(seq_range, "(UID FLAGS BODY.PEEK[])")
        .map_err(|e| AppError::network(format!("IMAP fetch failed: {e}")))?;

    let mut count = 0usize;
    for fetch in fetches.iter() {
        let uid = fetch.uid.unwrap_or(fetch.message) as i64;
        let seen = fetch
            .flags()
            .iter()
            .any(|f| matches!(f, imap::types::Flag::Seen));
        if let Some(raw) = fetch.body() {
            if let Ok(parsed) = parse_mime_message(raw) {
                upsert_mail_message(db, &account.id, "INBOX", uid, seen, &parsed)?;
                count += 1;
            }
        }
    }

    let _ = session.logout();
    Ok(count)
}
