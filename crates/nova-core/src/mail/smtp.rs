use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::error::{AppError, AppResult};
use crate::mail::store::{MailAccount, SendMailInput};

fn build_transport(
    host: &str,
    port: u16,
    security: &str,
    username: &str,
    password: &str,
) -> AppResult<AsyncSmtpTransport<Tokio1Executor>> {
    let creds = Credentials::new(username.to_string(), password.to_string());
    let builder = if security.eq_ignore_ascii_case("starttls") {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
            .map_err(|e| AppError::network(format!("SMTP STARTTLS config failed: {e}")))?
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::relay(host)
            .map_err(|e| AppError::network(format!("SMTP TLS config failed: {e}")))?
    };

    Ok(builder.port(port).credentials(creds).build())
}

pub async fn test_smtp_connection(
    host: &str,
    port: u16,
    security: &str,
    username: &str,
    password: &str,
) -> AppResult<()> {
    let transport = build_transport(host, port, security, username, password)?;
    let ok = transport
        .test_connection()
        .await
        .map_err(|e| AppError::network(format!("SMTP test failed: {e}")))?;
    if !ok {
        return Err(AppError::network("SMTP server rejected test connection."));
    }
    Ok(())
}

pub async fn send_smtp_message(
    account: &MailAccount,
    password: &str,
    input: &SendMailInput,
) -> AppResult<()> {
    let from_mb = account
        .email
        .parse()
        .map_err(|e| AppError::validation(format!("Invalid sender email: {e}")))?;
    let to_mb = input
        .to
        .trim()
        .parse()
        .map_err(|e| AppError::validation(format!("Invalid recipient email: {e}")))?;

    let mut builder = Message::builder()
        .from(from_mb)
        .to(to_mb)
        .subject(&input.subject);

    if let Some(cc) = input.cc.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let cc_mb = cc
            .parse()
            .map_err(|e| AppError::validation(format!("Invalid CC email: {e}")))?;
        builder = builder.cc(cc_mb);
    }

    if let Some(irt) = input
        .in_reply_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        builder = builder.in_reply_to(irt.to_string());
    }

    let email = builder
        .header(ContentType::TEXT_PLAIN)
        .body(input.body.clone())
        .map_err(|e| AppError::validation(format!("Failed to compose email: {e}")))?;

    let transport = build_transport(
        &account.smtp_host,
        account.smtp_port,
        &account.smtp_security,
        &account.username,
        password,
    )?;

    transport
        .send(email)
        .await
        .map_err(|e| AppError::network(format!("Failed to send email: {e}")))?;

    Ok(())
}
