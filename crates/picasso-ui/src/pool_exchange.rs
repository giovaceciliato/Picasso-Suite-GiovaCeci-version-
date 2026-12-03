//! File-menu exchange. Reads, parsing, matching, images and probes run off the UI thread.
use crate::{
    app::StudioApp,
    platform::{self, Incoming},
    pool::BinView,
};
use egui::Context;
use picasso_core::{
    media_exchange::{BinFile, MetadataFile, MAX_EXCHANGE_BYTES},
    Command, MediaSource,
};
pub(crate) enum Read {
    Bin {
        file: BinFile,
        prepared: Vec<Prepared>,
    },
    Metadata(Vec<Command>),
}
pub(crate) struct Prepared {
    image: Option<picasso_render::Decoded>,
    facts: Option<crate::projectfile::MediaMetadata>,
}
fn prepare(file: &BinFile) -> Result<Vec<Prepared>, String> {
    let mut prepared = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    let mut image_bytes = 0;
    for item in &file.items {
        #[allow(unused_mut)]
        let mut entry = Prepared {
            image: None,
            facts: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = match &item.source {
                MediaSource::Image { path }
                | MediaSource::Video { path }
                | MediaSource::Audio { path } => Some(path),
                _ => None,
            };
            if let Some(path) = path {
                if let Some(error) = picasso_decode::refuse_path(path) {
                    return Err(error);
                }
                match &item.source {
                    MediaSource::Image { .. } => {
                        if image_bytes < 128 * 1024 * 1024
                            && std::fs::metadata(path)
                                .is_ok_and(|m| m.is_file() && m.len() <= 32 * 1024 * 1024)
                        {
                            entry.image = platform::read_path(path)
                                .and_then(|b| picasso_render::Decoded::from_bytes(&b).ok());
                            if let Some(image) = &entry.image {
                                image_bytes += image.rgba.len();
                            }
                            if image_bytes > 128 * 1024 * 1024 {
                                entry.image = None;
                            }
                        }
                    }
                    MediaSource::Video { .. } => {
                        entry.facts =
                            picasso_media::MediaMetadata::probe_video(0, std::path::Path::new(path))
                                .ok()
                    }
                    MediaSource::Audio { .. } => {
                        entry.facts =
                            picasso_media::MediaMetadata::probe_audio(0, std::path::Path::new(path))
                                .ok()
                    }
                    _ => {}
                }
            }
        }
        let _ = item;
        prepared.push(entry);
    }
    Ok(prepared)
}
impl StudioApp {
    pub(crate) fn pick_pool_exchange(&mut self, ctx: &Context, bin: bool) {
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let (epoch, revision) = (self.epoch, self.session.revision());
        let project = self.project().clone();
        platform::spawn(async move {
            let (title, extension) = if bin {
                ("Import Picasso bin", "picbin")
            } else {
                ("Import Picasso media metadata", "picmeta")
            };
            let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter(title, &[extension])
                .pick_file()
                .await
            else {
                return;
            };
            #[cfg(not(target_arch = "wasm32"))]
            let bytes = {
                use std::io::Read as _;
                if !std::fs::metadata(handle.path())
                    .is_ok_and(|m| m.is_file() && m.len() <= MAX_EXCHANGE_BYTES as u64)
                {
                    inbox.push(
                        &ctx,
                        Incoming::PoolExchange {
                            epoch,
                            revision,
                            read: Err("The exchange file cannot be read or exceeds 16 MiB".into()),
                        },
                    );
                    return;
                }
                let mut bytes = Vec::new();
                if let Err(e) = std::fs::File::open(handle.path()).and_then(|f| {
                    f.take(MAX_EXCHANGE_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                }) {
                    inbox.push(
                        &ctx,
                        Incoming::PoolExchange {
                            epoch,
                            revision,
                            read: Err(e.to_string()),
                        },
                    );
                    return;
                }
                bytes
            };
            #[cfg(target_arch = "wasm32")]
            let bytes = handle.read().await;
            let read = if bin {
                BinFile::read(&bytes).and_then(|file| {
                    if file.fps != project.fps {
                        return Err("The bin frame rate must match the project".into());
                    }
                    prepare(&file).map(|prepared| Read::Bin { file, prepared })
                })
            } else {
                MetadataFile::read(&bytes)
                    .and_then(|f| f.commands(&project))
                    .map(Read::Metadata)
            };
            inbox.push(
                &ctx,
                Incoming::PoolExchange {
                    epoch,
                    revision,
                    read,
                },
            );
        });
    }
    pub(crate) fn export_pool_exchange(&mut self, ctx: &Context, bin: bool) {
        let items = self.pool_items();
        if items.is_empty() {
            self.fail("There are no media items in this pool view to export");
            return;
        }
        let project = self.project().clone();
        let name = self.pool_bin_title();
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        platform::spawn(async move {
            let result = if bin {
                BinFile::export(&project, name, items)
            } else {
                MetadataFile::export(&project, &items)
            };
            match result {
                Ok(bytes) => {
                    let (name, filter) = if bin {
                        ("Media.picbin", ("Picasso bin", vec!["picbin"]))
                    } else {
                        ("Media.picmeta", ("Picasso metadata", vec!["picmeta"]))
                    };
                    platform::save_as(inbox, ctx, name.into(), filter, bytes, false);
                }
                Err(e) => inbox.push(&ctx, Incoming::Error(e)),
            }
        });
    }
    pub(crate) fn finish_pool_exchange(&mut self, read: Result<Read, String>) {
        match read {
            Err(e) => self.fail(e),
            Ok(Read::Metadata(commands)) => {
                if commands.is_empty() {
                    self.info("The metadata is already up to date");
                } else if let Err(e) = self.session.dispatch_all(commands) {
                    self.fail(e);
                } else {
                    self.info("Media metadata imported (one undo step)");
                }
            }
            Ok(Read::Bin { file, prepared }) => {
                let before = self.project().media.len();
                if self.run(Command::ImportMediaBin { bin: file }).is_none() {
                    return;
                }
                let ids: Vec<_> = self.project().media[before..]
                    .iter()
                    .map(|m| m.id)
                    .collect();
                let mut offline = 0;
                for (id, entry) in ids.into_iter().zip(prepared) {
                    if let Some(image) = entry.image {
                        self.cache.insert(id, image);
                    } else if matches!(
                        self.project().media(id).map(|m| &m.source),
                        Some(MediaSource::Image { .. })
                    ) {
                        offline += 1;
                    }
                    if let Some(mut facts) = entry.facts {
                        facts.media = id.0;
                        self.media_facts.insert(id, facts);
                    }
                }
                self.media_generation += 1;
                if let Some(bin) = self.project().bins.last() {
                    self.pool.bin = BinView::Bin(bin.id);
                }
                self.info(format!("Bin imported (one undo step); {offline} stills offline or over the preview limit"));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn app(ctx: &Context) -> StudioApp {
        let mut a = StudioApp::new(ctx);
        a.add_generated("original", MediaSource::Solid { rgb: [1, 2, 3] });
        a
    }
    #[test]
    fn imports_from_old_projects_or_revisions_are_ignored() {
        let ctx = Context::default();
        let mut a = app(&ctx);
        let before = a.project().clone();
        let media = before.media[0].id;
        for (epoch, revision) in [
            (a.epoch + 1, a.session.revision()),
            (a.epoch, a.session.revision() + 1),
        ] {
            a.inbox.push(
                &ctx,
                Incoming::PoolExchange {
                    epoch,
                    revision,
                    read: Ok(Read::Metadata(vec![Command::RenameMedia {
                        media,
                        name: "wrong".into(),
                    }])),
                },
            );
            a.process_inbox();
            assert_eq!(a.project(), &before);
        }
    }
    #[test]
    fn bin_import_is_one_undo_and_deleted_scope_returns_to_master() {
        let ctx = Context::default();
        let mut a = app(&ctx);
        let before = a.project().clone();
        let file = BinFile::read(
            &BinFile::export(&before, "Imported".into(), before.media.clone()).unwrap(),
        )
        .unwrap();
        let prepared = prepare(&file).unwrap();
        a.finish_pool_exchange(Ok(Read::Bin { file, prepared }));
        assert_eq!(a.project().media.len(), before.media.len() + 1);
        assert_eq!(
            a.pool.bin,
            BinView::Bin(a.project().bins.last().unwrap().id)
        );
        a.session.undo();
        assert_eq!(a.project(), &before);
        let _ = a.cached_pool_items();
        assert_eq!(a.pool.bin, BinView::Master);
    }
    #[test]
    fn unchanged_metadata_adds_no_undo_step() {
        let ctx = Context::default();
        let mut a = app(&ctx);
        let revision = a.session.revision();
        a.finish_pool_exchange(Ok(Read::Metadata(Vec::new())));
        assert_eq!(a.session.revision(), revision);
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn protocols_are_rejected_before_probing() {
        let ctx = Context::default();
        let a = app(&ctx);
        let mut item = a.project().media[0].clone();
        item.source = MediaSource::Video {
            path: "https://example.invalid/video.mp4".into(),
        };
        let file =
            BinFile::read(&BinFile::export(a.project(), "Network".into(), vec![item]).unwrap())
                .unwrap();
        assert!(prepare(&file).is_err());
    }
}
