use igris_core::error::AppError;
use igris_core::mail::imap_client::{sync_inbox_blocking, test_imap_connection};
use igris_core::mail::smtp::{send_smtp_message, test_smtp_connection};
use igris_core::mail::store::{
    delete_mail_account as core_delete_account, delete_mail_contact as core_delete_contact,
    delete_mail_draft as core_delete_draft, get_mail_account,
    list_mail_accounts as core_list_accounts, list_mail_contacts as core_list_contacts,
    list_mail_drafts as core_list_drafts, list_mail_messages as core_list_messages,
    mail_secret_user, read_mail_detail, record_local_sent_message, resolve_recipient_or_contact,
    save_mail_account as core_save_account, save_mail_contact as core_save_contact,
    save_mail_draft as core_save_draft, MailAccount, MailAccountInput, MailContact,
    MailContactInput, MailDraft, MailMessageDetail, MailMessageSummary, SendMailInput,
};
use igris_core::secrets::KEYRING_SERVICE;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn test_mail_account(input: MailAccountInput) -> Result<(), AppError> {
    let imap_host = input.imap_host.clone();
    let imap_port = input.imap_port;
    let username = input.username.clone();
    let password = input.password.clone();

    tokio::task::spawn_blocking(move || {
        test_imap_connection(&imap_host, imap_port, &username, &password)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    test_smtp_connection(
        &input.smtp_host,
        input.smtp_port,
        &input.smtp_security,
        &input.username,
        &input.password,
    )
    .await
}

#[tauri::command]
pub async fn save_mail_account(
    state: State<'_, AppState>,
    input: MailAccountInput,
) -> Result<MailAccount, AppError> {
    let db = state.require_db()?;
    let secrets = state.secrets.clone();
    tokio::task::spawn_blocking(move || core_save_account(&db, secrets.as_ref(), input))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn list_mail_accounts(state: State<'_, AppState>) -> Result<Vec<MailAccount>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_accounts(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_mail_account(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    let secrets = state.secrets.clone();
    tokio::task::spawn_blocking(move || core_delete_account(&db, secrets.as_ref(), &account_id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn sync_mail_inbox(
    state: State<'_, AppState>,
    account_id: String,
    limit: Option<usize>,
) -> Result<usize, AppError> {
    let db = state.require_db()?;
    let secrets = state.secrets.clone();
    let lim = limit.unwrap_or(100);
    tokio::task::spawn_blocking(move || sync_inbox_blocking(&db, secrets.as_ref(), &account_id, lim))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn list_mail_messages(
    state: State<'_, AppState>,
    account_id: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
    folder: Option<String>,
) -> Result<Vec<MailMessageSummary>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        core_list_messages(
            &db,
            account_id.as_deref(),
            folder.as_deref(),
            query.as_deref(),
            limit.unwrap_or(100),
        )
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn read_mail_message(
    state: State<'_, AppState>,
    id: String,
) -> Result<MailMessageDetail, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || read_mail_detail(&db, &id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn send_mail_message(
    state: State<'_, AppState>,
    mut input: SendMailInput,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    let acc_id = input.account_id.clone();
    let raw_to = input.to.clone();
    let raw_cc = input
        .cc
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let (account, resolved_to, resolved_cc) = tokio::task::spawn_blocking(move || {
        let to_res = resolve_recipient_or_contact(&db, &raw_to)?.email;
        let cc_res = match raw_cc {
            Some(c) => Some(resolve_recipient_or_contact(&db, &c)?.email),
            None => None,
        };
        let acc = get_mail_account(&db, &acc_id)?;
        Ok::<_, AppError>((acc, to_res, cc_res))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    input.to = resolved_to;
    input.cc = resolved_cc;

    let password = state
        .secrets
        .get_secret(KEYRING_SERVICE, &mail_secret_user(&account.id))?
        .ok_or_else(|| AppError::secret("Mail password missing from OS keyring."))?;
    send_smtp_message(&account, &password, &input).await?;

    if let Ok(db_sent) = state.require_db() {
        let _ = tokio::task::spawn_blocking(move || {
            let _ = record_local_sent_message(&db_sent, &account, &input);
            let _ = db_sent.checkpoint();
        })
        .await;
    }
    Ok(())
}

#[tauri::command]
pub async fn list_mail_drafts(state: State<'_, AppState>) -> Result<Vec<MailDraft>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_drafts(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn save_mail_draft(
    state: State<'_, AppState>,
    account_id: String,
    to_addrs: String,
    cc: String,
    subject: String,
    body: String,
    in_reply_to: Option<String>,
) -> Result<MailDraft, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        core_save_draft(
            &db,
            &account_id,
            &to_addrs,
            &cc,
            &subject,
            &body,
            in_reply_to.as_deref(),
        )
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_mail_draft(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_delete_draft(&db, &id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn list_mail_contacts(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Vec<MailContact>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_contacts(&db, query.as_deref()))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn save_mail_contact(
    state: State<'_, AppState>,
    input: MailContactInput,
) -> Result<MailContact, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        let saved = core_save_contact(&db, input)?;
        let _ = db.checkpoint();
        Ok::<_, AppError>(saved)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_mail_contact(
    state: State<'_, AppState>,
    contact_id: String,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        core_delete_contact(&db, &contact_id)?;
        let _ = db.checkpoint();
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}
