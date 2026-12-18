//! Retry only idempotent reads. The admission layer also enforces origin-wide
//! Retry-After deadlines, including while other jobs are starting.
use crate::cancel::operation;
use anyhow::Result;
use reqwest::Response;
use std::{io::ErrorKind, time::Duration};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_ATTEMPTS: usize = 3;

pub(crate) async fn retry_read<T, F: Future<Output = Result<T>>>(
    cancel: &CancellationToken,
    mut read: impl FnMut() -> F,
) -> Result<T> {
    let mut attempt = 0;
    loop {
        match operation(cancel, read()).await? {
            Err(error) if attempt + 1 < MAX_ATTEMPTS && retryable(&error) => {
                backoff(cancel, attempt).await?;
                attempt += 1;
            }
            result => return result,
        }
    }
}

pub(crate) fn status_error(response: &Response) -> anyhow::Error {
    let message = format!("server returned HTTP {}", response.status().as_u16());
    match response.error_for_status_ref() {
        Err(err) => anyhow::Error::new(err.without_url()).context(message),
        Ok(_) => anyhow::anyhow!(message),
    }
}

pub(crate) fn retryable(error: &anyhow::Error) -> bool {
    if let Some(e) = error.downcast_ref::<reqwest::Error>() {
        if let Some(status) = e.status() {
            return matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504);
        }
        if e.is_builder()
            || e.is_redirect()
            || error.chain().any(|cause| {
                cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                    matches!(
                        io.kind(),
                        ErrorKind::PermissionDenied
                            | ErrorKind::InvalidInput
                            | ErrorKind::InvalidData
                    )
                })
            })
        {
            return false;
        }
        // A connection can vanish between the successful TCP handshake and the
        // first status line. Hyper reports that as a request error without status.
        if e.is_timeout() || e.is_body() || e.is_decode() || e.is_connect() || e.is_request() {
            return true;
        }
    }
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::ConnectionReset
                    | ErrorKind::BrokenPipe
                    | ErrorKind::TimedOut
            )
        })
    })
}

pub(crate) async fn backoff(cancel: &CancellationToken, attempt: usize) -> Result<()> {
    operation(
        cancel,
        tokio::time::sleep(Duration::from_millis(200 << attempt.min(3))),
    )
    .await
}
