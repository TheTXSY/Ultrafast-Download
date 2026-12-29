//! One editor per window. A newer visit invalidates pending network/decoder work.
//! Calls can arrive out of order as the desktop pipe is serviced by Tokio.
use super::*;

#[derive(Default)]
pub(super) struct FocusSession {
    id: u64,
    token: CancellationToken,
    preview: Option<Arc<MediaPreview>>,
    pub(super) document: Option<Arc<FocusDocument>>,
    page: Option<(u64, CancellationToken)>,
    audio: Option<Arc<MediaPreview>>,
    listen: Option<CancellationToken>,
    playback: u64,
}

impl Session {
    pub(super) async fn focus_request(&self, p: &Value, op: &str, private: bool) -> Result<Value> {
        let id: u64 = arg(p, "visit")?;
        let token = {
            let mut slot = self.focus.lock().unwrap();
            // The UI can open another preview or start the next audition before
            // an earlier stop reaches this task. A stop must be idempotent.
            if op == "focus-stop" {
                let order = p["playback"].as_u64().unwrap_or(slot.playback);
                if slot.id == id && order >= slot.playback {
                    slot.playback = order;
                    if let Some(token) = slot.listen.take() {
                        token.cancel();
                    }
                }
                return Ok(Value::Null);
            }
            if op == "focus-close" {
                if slot.id <= id {
                    slot.token.cancel();
                    *slot = FocusSession {
                        id,
                        ..Default::default()
                    };
                    slot.token.cancel();
                }
                return Ok(Value::Null);
            }
            if matches!(op, "focus-open" | "focus-sample" | "focus-document")
                || (op == "focus-sidecar" && id > slot.id)
            {
                ensure!(id > slot.id, "编辑器已切换");
                slot.token.cancel();
                *slot = FocusSession {
                    id,
                    token: self.shutdown.child_token(),
                    ..Default::default()
                };
            }
            ensure!(slot.id == id && !slot.token.is_cancelled(), "编辑器已切换");
            slot.token.clone()
        };
        tokio::select! {
            biased;
            _=token.cancelled()=>bail!("编辑器已切换"),
            result=self.focus_call(p,op,private,id,&token)=>result
        }
    }

    async fn focus_call(
        &self,
        p: &Value,
        op: &str,
        private: bool,
        id: u64,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        let from = || arg::<f64>(p, "start");
        let to = || arg::<f64>(p, "end");
        let page = referring_page(p)?;
        if op == "focus-document" {
            let asset: Asset = arg(p, "asset")?;
            let document = Arc::new(if let Some(task) = p["task"].as_str() {
                self.engine
                    .focus_saved_document(task, &asset, cancel)
                    .await?
            } else {
                self.engine
                    .focus_document(&asset, page.as_ref(), private, cancel)
                    .await?
            });
            let index = json!({"sha256":document.digest(), "parts":document.parts()});
            let mut slot = self.focus.lock().unwrap();
            ensure!(slot.id == id && !slot.token.is_cancelled(), "编辑器已切换");
            slot.document = Some(document);
            return Ok(index);
        }
        if op == "focus-page" {
            let part: u32 = arg(p, "part")?;
            let (document, token) = {
                let mut slot = self.focus.lock().unwrap();
                ensure!(slot.id == id, "编辑器已切换");
                let document = slot.document.clone().context("请重新载入素材后选择内容")?;
                let revision = p["revision"].as_u64().unwrap_or(0);
                if let Some((last, previous)) = &slot.page {
                    ensure!(revision >= *last, "编辑器已切换");
                    previous.cancel();
                }
                let current = cancel.child_token();
                slot.page = Some((revision, current.clone()));
                (document, current)
            };
            let text_page: u32 = if p.get("textPage").is_some() {
                arg(p, "textPage")?
            } else {
                0
            };
            return Ok(match document.page(part, text_page, &token).await? {
                FocusPage::Picture { png, width, height } => {
                    json!({"image": STANDARD.encode(png), "width":width,"height":height})
                }
                FocusPage::Text { text, pages } => json!({"text":text,"pages":pages}),
            });
        }
        if op == "focus-sample" {
            let asset: Asset = arg(p, "asset")?;
            return Ok(
                match self
                    .engine
                    .asset_sample(&asset, page.as_ref(), private, cancel)
                    .await?
                {
                    AssetSample::Picture(data) => json!({"image":STANDARD.encode(data)}),
                    AssetSample::Text(text, truncated) => {
                        json!({"text":text,"truncated":truncated})
                    }
                },
            );
        }
        if op == "focus-open" {
            let asset: Asset = arg(p, "asset")?;
            let start = from()?;
            let media = Arc::new(if let Some(id) = p["liveTask"].as_str() {
                ensure!(
                    asset.companion_audio.is_none()
                        && !self.engine.store().desktop_job_hidden(id)?,
                    "任务不可用"
                );
                self.engine.live_preview(id, start, cancel).await?
            } else {
                self.engine
                    .focus_preview(&asset, page.as_ref(), private, start, cancel)
                    .await?
            });
            let mut secondary = None;
            let mut warning = None;
            if let Some(url) = asset.companion_audio {
                ensure!(
                    url.scheme() != "file" || asset.url.scheme() == "file",
                    "远程素材不能引用本地文件"
                );
                let asset = Asset {
                    url,
                    kind: AssetKind::Audio,
                    bytes: None,
                    sha256: None,
                    companion_audio: None,
                    context: None,
                    title: "audio.m4a".into(),
                };
                match self
                    .engine
                    .focus_preview(&asset, page.as_ref(), private, start, cancel)
                    .await
                {
                    Ok(track) => secondary = Some(Arc::new(track)),
                    Err(error) => warning = Some(error.to_string()),
                }
            }
            let audio = secondary.as_deref().unwrap_or(&media);
            let info = json!({"duration":media.timeline_duration(),"from":media.available_start(),"to":media.available_end(),
                "video":media.has_video,"audio":audio.has_audio,"subtitles":media.has_captions,
                "fps":media.fps,"warning":warning});
            let mut slot = self.focus.lock().unwrap();
            ensure!(slot.id == id && !slot.token.is_cancelled(), "编辑器已切换");
            slot.preview = Some(media);
            slot.audio = secondary;
            return Ok(info);
        }
        if op == "focus-sidecar" {
            let asset: Asset = arg(p, "asset")?;
            return Ok(json!(
                self.engine
                    .focus_captions(&asset, page.as_ref(), private, cancel)
                    .await?
            ));
        }
        let (media, audio) = {
            let slot = self.focus.lock().unwrap();
            ensure!(slot.id == id, "编辑器已切换");
            let media = slot.preview.clone().context("请先载入时间轴")?;
            (media.clone(), slot.audio.clone().unwrap_or(media))
        };
        match op {
            "focus-frame" => Ok(json!(
                STANDARD.encode(media.frame(media.position(from()?)?).await?)
            )),
            "focus-film" | "focus-play" => {
                let frames = media.film(from()?, to()?, op == "focus-play").await?;
                Ok(json!(
                    frames
                        .iter()
                        .map(|f| STANDARD.encode(f))
                        .collect::<Vec<_>>()
                ))
            }
            "focus-wave" => Ok(json!(
                audio
                    .waveform(
                        from()?.max(audio.available_start()),
                        to()?.min(audio.available_end())
                    )
                    .await?
            )),
            "focus-captions" => {
                let mut cues = media.captions().await?;
                for cue in &mut cues {
                    cue.start += media.available_start();
                    cue.end += media.available_start();
                }
                Ok(json!(cues))
            }
            "focus-listen" => {
                let t = cancel.child_token();
                {
                    let mut slot = self.focus.lock().unwrap();
                    ensure!(slot.id == id, "编辑器已切换");
                    let order = p["playback"].as_u64().unwrap_or(slot.playback);
                    if order < slot.playback {
                        return Ok(Value::Null);
                    }
                    slot.playback = order;
                    if let Some(old) = slot.listen.replace(t.clone()) {
                        old.cancel();
                    }
                }
                let result = audio
                    .audition(
                        audio.position(from()?)?,
                        to()?.min(audio.available_end()) - audio.available_start(),
                        &t,
                    )
                    .await;
                if !t.is_cancelled() {
                    result?;
                }
                Ok(Value::Null)
            }
            _ => bail!("unknown editor operation"),
        }
    }
}
