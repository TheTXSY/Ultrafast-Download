use anyhow::{Result, bail};
use tokio_util::sync::CancellationToken;

pub(crate) async fn operation<T>(
    cancel: &CancellationToken,
    future: impl Future<Output = T>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("download paused"),
        value = future => Ok(value),
    }
}
