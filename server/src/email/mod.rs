use std::sync::{Arc, Mutex};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox,
    transport::smtp::authentication::Credentials,
};

use crate::{
    config::{SmtpConfig, SmtpEncryption},
    error::AppError,
};

#[derive(Debug, Clone)]
pub struct OutgoingEmail {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub enum EmailTransport {
    Lettre(Box<LettreEmailSender>),
    Capturing(CapturingEmailSender),
    Unconfigured,
}

impl EmailTransport {
    #[must_use]
    pub fn from_config(config: &SmtpConfig) -> Self {
        match LettreEmailSender::from_config(config) {
            Some(sender) => Self::Lettre(Box::new(sender)),
            None => Self::Unconfigured,
        }
    }

    pub async fn send(&self, email: OutgoingEmail) -> Result<(), AppError> {
        match self {
            Self::Lettre(sender) => sender.send(email).await,
            Self::Capturing(sender) => {
                sender.push(email);
                Ok(())
            }
            Self::Unconfigured => Err(AppError::ServiceUnavailable(String::from(
                "SMTP email delivery is not configured on this server.",
            ))),
        }
    }

    pub async fn test_connection(&self, recipient: &str) -> Result<String, AppError> {
        self.send(OutgoingEmail {
            to: recipient.to_string(),
            subject: String::from("Vekko Server SMTP Diagnostic Test"),
            body: String::from(
                "This is a diagnostic test email from your self-hosted Vekko server.",
            ),
        })
        .await?;

        Ok(match self {
            Self::Lettre(_) => {
                String::from("Diagnostic email dispatched via configured SMTP relay.")
            }
            Self::Capturing(_) => String::from("Diagnostic email captured in test transport."),
            Self::Unconfigured => unreachable!(),
        })
    }
}

#[derive(Clone)]
pub struct LettreEmailSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl std::fmt::Debug for LettreEmailSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LettreEmailSender")
            .field("from", &self.from.email.to_string())
            .finish()
    }
}

impl LettreEmailSender {
    #[must_use]
    pub fn from_config(config: &SmtpConfig) -> Option<Self> {
        let host = config.host.as_deref()?;
        let address = config.from_address.parse().ok()?;
        let from = Mailbox::new(Some(config.from_name.clone()), address);

        let mut builder = match config.encryption {
            SmtpEncryption::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
                .ok()?
                .port(config.port),
            SmtpEncryption::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host)
                .ok()?
                .port(config.port),
            SmtpEncryption::None => {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(config.port)
            }
        };

        if let (Some(user), Some(pass)) = (&config.username, &config.password) {
            builder = builder.credentials(Credentials::new(user.clone(), pass.expose().clone()));
        }

        Some(Self {
            transport: builder.build(),
            from,
        })
    }

    pub async fn send(&self, email: OutgoingEmail) -> Result<(), AppError> {
        let to: Mailbox = email
            .to
            .parse()
            .map_err(|_| AppError::BadRequest(String::from("Invalid recipient email address.")))?;

        let msg = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(email.subject)
            .body(email.body)
            .map_err(|e| AppError::Internal(format!("failed to construct email: {e}")))?;

        self.transport.send(msg).await.map_err(|e| {
            tracing::error!(?e, "SMTP delivery failed");
            AppError::ServiceUnavailable(String::from("Failed to send email via SMTP."))
        })?;

        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct CapturingEmailSender {
    sent: Arc<Mutex<Vec<OutgoingEmail>>>,
}

impl CapturingEmailSender {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, email: OutgoingEmail) {
        if let Ok(mut guard) = self.sent.lock() {
            guard.push(email);
        }
    }

    #[must_use]
    pub fn sent_emails(&self) -> Vec<OutgoingEmail> {
        self.sent.lock().map(|g| g.clone()).unwrap_or_default()
    }
}
