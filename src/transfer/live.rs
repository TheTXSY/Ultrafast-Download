//! Live preview is a client of the existing download, never a second writer.
//! The range scheduler acknowledges a read only after all its bytes have
//! been flushed and hashed. Its receiver closes on pause, fallback or failure.
use super::*;
use crate::ScanPolicy;
use std::{collections::HashMap, ops::Range};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::{mpsc, oneshot},
};

#[derive(Clone, Default)]
pub(super) struct Streams(Arc<Mutex<HashMap<String, Reader>>>);

#[derive(Clone)]
pub(super) struct Reader {
    pub total: u64,
    pub policy: ScanPolicy,
    file: Arc<tokio::sync::Mutex<File>>,
    sender: mpsc::Sender<Demand>,
}

struct Demand {
    span: Range<u64>,
    ready: oneshot::Sender<()>,
}

pub(super) struct Stream {
    id: String,
    streams: Streams,
    rx: mpsc::Receiver<Demand>,
    current: Option<Demand>,
}

impl Streams {
    pub async fn register(&self, id: &str, policy: ScanPolicy, job: &RangeJob) -> Result<Stream> {
        let (sender, rx) = mpsc::channel(1);
        let file = Arc::new(tokio::sync::Mutex::new(File::open(&job.path).await?));
        let mut streams = self.0.lock().unwrap();
        ensure!(!streams.contains_key(id), "duplicate preview stream");
        streams.insert(
            id.into(),
            Reader {
                file,
                total: job.total,
                policy,
                sender,
            },
        );
        Ok(Stream {
            id: id.into(),
            streams: self.clone(),
            rx,
            current: None,
        })
    }
    pub fn reader(&self, id: &str) -> Option<Reader> {
        self.0.lock().unwrap().get(id).cloned()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.streams.0.lock().unwrap().remove(&self.id);
    }
}

impl Stream {
    pub async fn requested(&mut self) {
        if self.current.is_some() {
            std::future::pending::<()>().await;
        }
        self.current = self.rx.recv().await;
    }
    pub fn poll(&mut self, covered: impl Fn(&Range<u64>) -> bool) -> Option<Range<u64>> {
        loop {
            let request = self.current.take().or_else(|| self.rx.try_recv().ok())?;
            if request.ready.is_closed() {
                continue;
            }
            if covered(&request.span) {
                let _ = request.ready.send(());
                continue;
            }
            let span = request.span.clone();
            self.current = Some(request);
            return Some(span);
        }
    }
}

const CLOSED: &str = "实时预览已结束，请在任务列表重新打开。";
impl Reader {
    async fn wait(&self, span: Range<u64>) -> Result<()> {
        ensure!(
            span.start < span.end && span.end <= self.total,
            "invalid preview span"
        );
        let (ready, rx) = oneshot::channel();
        self.sender
            .send(Demand { span, ready })
            .await
            .map_err(|_| anyhow::anyhow!(CLOSED))?;
        rx.await.context(CLOSED)
    }
    pub async fn read(&self, span: Range<u64>) -> Result<Vec<u8>> {
        ensure!(
            span.end.saturating_sub(span.start) <= 12 * 1024 * 1024,
            "oversized preview index"
        );
        self.wait(span.clone()).await?;
        let mut file = self.file.lock().await;
        file.seek(std::io::SeekFrom::Start(span.start)).await?;
        let mut buf = vec![0; (span.end - span.start) as usize];
        file.read_exact(&mut buf).await?;
        ensure!(!self.sender.is_closed(), "{CLOSED}");
        Ok(buf)
    }
    pub async fn copy(&self, span: Range<u64>, out: &mut File) -> Result<()> {
        self.wait(span.clone()).await?;
        let mut file = self.file.lock().await;
        file.seek(std::io::SeekFrom::Start(span.start)).await?;
        let n = span.end - span.start;
        let mut limited = (&mut *file).take(n);
        ensure!(
            tokio::io::copy(&mut limited, out).await? == n && !self.sender.is_closed(),
            "{CLOSED}"
        );
        Ok(())
    }
}
