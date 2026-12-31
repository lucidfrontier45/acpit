// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

use super::AppState;
use crate::model::{
    events::Event,
    markdown::{self, Block, ImageCache},
};
use std::{collections::HashMap, time::Duration};

#[derive(Default)]
pub(crate) struct Preview {
    pub blocks: Vec<Block>,
    pub images: HashMap<String, rune::Image>,
    cache: ImageCache,
    job: Option<tokio::task::AbortHandle>,
    revision: u64,
    /// Watcher notifications that landed while the job was running; empty paths mean a
    /// full reload. They are judged against the result instead of aborting the job, so
    /// unrelated writes cannot keep a preview blank.
    pending: Option<Vec<String>>,
}

impl Preview {
    /// Remembers a notification for the running job. Empty paths mark a full reload.
    fn note_change(&mut self, paths: &[String]) {
        match &mut self.pending {
            None => self.pending = Some(paths.to_vec()),
            Some(pending) if pending.is_empty() || paths.is_empty() => pending.clear(),
            Some(pending) => pending.extend_from_slice(paths),
        }
    }
}
impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort()
        }
    }
}
pub(crate) fn markdown_file(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
    })
}
impl AppState {
    pub(crate) fn parse_preview(&mut self, i: usize) {
        let path = self.tabs.tabs[i + 1].clone();
        if !markdown_file(&path) {
            return;
        }
        let (Some(jobs), Some(client)) = (&self.jobs, self.client.clone()) else {
            return;
        };
        let doc = &mut self.files[i];
        let preview = &mut doc.preview;
        if let Some(job) = preview.job.take() {
            job.abort()
        }
        // Fold the changes the aborted job recorded into the cache before re-parsing.
        if let Some(changes) = preview.pending.take() {
            markdown::invalidate(&mut preview.cache, &changes);
        }
        self.sequence += 1;
        let revision = self.sequence;
        preview.revision = revision;
        let source = doc.buffer.text.clone();
        let cache = preview.cache.clone();
        let handle = self.bridge.handle();
        let generation = self.generation;
        preview.job = Some(jobs.spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let result = async {
                let blocks = tokio::task::spawn_blocking(move || markdown::parse(&source))
                    .await
                    .map_err(|e| e.to_string())?;
                let images =
                    markdown::load_images(&path, &blocks, cache, client, markdown::IMAGE_BUDGET)
                        .await;
                Ok((blocks, images))
            }
            .await;
            handle.send(
                generation,
                Event::Preview {
                    path,
                    revision,
                    result,
                },
            );
        }));
    }
    pub(super) fn invalidate_previews(&mut self, paths: &[String]) {
        for i in 0..self.files.len() {
            let preview = &mut self.files[i].preview;
            if preview.job.is_some() {
                // A parse is already running: let it finish and judge its images against
                // these changes instead of restarting the debounce on every notification.
                preview.note_change(paths);
            } else if markdown::invalidate(&mut preview.cache, paths) {
                self.parse_preview(i)
            }
        }
    }
    pub(super) fn preview_ready(
        &mut self,
        path: String,
        revision: u64,
        result: Result<(Vec<Block>, ImageCache), String>,
        tx: &mut rune::Tx,
    ) {
        let Some(i) = self.tabs.find(&path) else {
            return;
        };
        let index = i - 1;
        let preview = &mut self.files[index].preview;
        if revision != preview.revision {
            return;
        }
        preview.job = None;
        let pending = preview.pending.take();
        match result {
            Ok((blocks, mut images)) => {
                preview.blocks = blocks;
                // Images a change touched while the job ran are not accepted: re-parse for
                // the current bytes and keep the untouched ones cached.
                let stale = pending
                    .as_deref()
                    .is_some_and(|changes| markdown::retain_unaffected(&mut images, changes));
                preview.images.clear();
                if let Some(cache) = &self.image_cache {
                    for (key, value) in &images {
                        if let Some((bytes, _)) = value {
                            preview
                                .images
                                .insert(key.clone(), cache.load(bytes.as_slice()));
                        }
                    }
                }
                preview.cache = images;
                if stale {
                    self.parse_preview(index)
                }
            }
            Err(error) => self.notify_at(error, tx),
        }
    }
}
