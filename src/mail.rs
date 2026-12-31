//! Outgoing mail: through SMTP, or into a folder when no server is configured.
use crate::{App, config::Config, db::now};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox};
use std::path::PathBuf;

type Error = Box<dyn std::error::Error + Send + Sync>;

pub enum Mailer { Smtp(AsyncSmtpTransport<Tokio1Executor>), Folder(PathBuf) }

impl Mailer {
    pub fn new(config: &Config) -> Result<Self, Error> {
        match &config.smtp {
            Some(url) => Ok(Self::Smtp(AsyncSmtpTransport::<Tokio1Executor>::from_url(url)?.build())),
            None => {
                let folder = config.data_dir.join("mail");
                tracing::warn!("RUSTNUKE_SMTP is not set: mails are not sent but written to {}", folder.display());
                Ok(Self::Folder(folder))
            }
        }
    }
}

impl App {
    /// Sends in the background: a slow or broken mail server does not hold up the page.
    pub fn mail(&self, to: &str, subject: String, text: String) {
        let (app, to) = (self.clone(), to.to_owned());
        tokio::spawn(async move {
            if let Err(e) = deliver(&app, &to, &subject, text).await { tracing::error!("mail \"{subject}\": {e}") }
        });
    }
    /// The same mail to many people, one after the other. Each one only sees their own address.
    pub fn mail_all(&self, letters: Vec<(String, String)>, subject: String) {
        let app = self.clone();
        tokio::spawn(async move {
            for (to, text) in letters {
                if let Err(e) = deliver(&app, &to, &subject, text).await { tracing::error!("mail \"{subject}\": {e}") }
            }
        });
    }
}

async fn deliver(app: &App, to: &str, subject: &str, text: String) -> Result<(), Error> {
    match &app.mailer {
        Mailer::Smtp(smtp) => {
            let site = app.settings();
            let from = Mailbox::new(Some(site.site_name.clone()), site.admin_email.parse()?);
            let mail = Message::builder().from(from).to(Mailbox::new(None, to.parse()?)).subject(subject)
                .header(lettre::message::header::ContentType::TEXT_PLAIN).body(text)?;
            smtp.send(mail).await?;
        }
        Mailer::Folder(folder) => {
            tokio::fs::create_dir_all(folder).await?;
            let name = format!("{}-{}.txt", now(), crate::auth::random_text(6).unwrap_or_default());
            tokio::fs::write(folder.join(name), format!("To: {to}\nSubject: {subject}\n\n{text}\n")).await?;
        }
    }
    Ok(())
}
