//! HTTP with retries. Public servers rate-limit, sometimes with a page of HTML.

use std::time::Duration;

use bt_types::SourceError;

const ATTEMPTS: u32 = 5;
const FIRST_DELAY: Duration = Duration::from_millis(300);

// ring instead of aws-lc: it builds without a C toolchain for every release target.
#[allow(deprecated)]
pub fn client() -> Result<reqwest::Client, SourceError> {
    // Fails only when a provider is already installed, which is what we want.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("backtest/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| SourceError::Network(e.to_string()))
}

/// What to do with one failed attempt.
pub enum Failure {
    Retry(SourceError),
    Fatal(SourceError),
}

/// Calls `attempt` until it succeeds, fails for good, or five tries are used up.
pub async fn with_retries<T, F>(mut attempt: impl FnMut(u32) -> F) -> Result<T, SourceError>
where
    F: std::future::Future<Output = Result<T, Failure>>,
{
    let mut delay = FIRST_DELAY;
    let mut tries = 0;
    loop {
        match attempt(tries).await {
            Ok(value) => return Ok(value),
            Err(Failure::Fatal(error)) => return Err(error),
            Err(Failure::Retry(error)) => {
                tries += 1;
                if tries == ATTEMPTS {
                    return Err(error);
                }
            }
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
}

/// `reqwest` hides the cause ("dns error", "connection refused") one level down.
pub fn network_error(error: &reqwest::Error) -> SourceError {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    SourceError::Network(text)
}
