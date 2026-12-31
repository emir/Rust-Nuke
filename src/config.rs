//! Settings of the server itself, read from environment variables. Site settings live in the database.
use std::{env, net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub addr: SocketAddr,
    pub data_dir: PathBuf,
    /// Trust X-Forwarded-For and X-Forwarded-Proto. Only turn on behind a proxy that sets them.
    pub trust_proxy: bool,
    /// smtp://user:password@host:587?tls=required or smtps://... Without it mails are written to <data>/mail.
    pub smtp: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let addr = env::var("RUSTNUKE_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
        Ok(Self {
            addr: addr.parse().map_err(|_| format!("RUSTNUKE_ADDR is not an address: {addr}"))?,
            data_dir: env::var_os("RUSTNUKE_DATA").map_or_else(|| "data".into(), PathBuf::from),
            trust_proxy: env::var("RUSTNUKE_TRUST_PROXY").is_ok_and(|v| v == "1" || v == "true"),
            smtp: env::var("RUSTNUKE_SMTP").ok().filter(|v| !v.is_empty()),
        })
    }
}
