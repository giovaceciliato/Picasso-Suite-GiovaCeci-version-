//! Versioned Picasso bin and editable metadata exchange. No I/O or media decoding.
use crate::{Command, EditError, Fps, MediaId, MediaItem, MediaSource, Outcome, Project};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
pub const MAX_EXCHANGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BinFile {
    pub format: String,
    pub version: u32,
    pub fps: Fps,
    pub name: String,
    pub items: Vec<MediaItem>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataFile {
    pub format: String,
    pub version: u32,
    pub fps: Fps,
    pub items: Vec<MetadataRow>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataRow {
    pub original_name: String,
    pub path: Option<String>,
    pub name: String,
    pub timecode: Option<String>,
    pub bin: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetadataEdit {
    pub media: MediaId,
    pub name: String,
    pub timecode: Option<String>,
    pub bin: Option<u64>,
}
fn path(source: &MediaSource) -> Option<&str> {
    match source {
        MediaSource::Image { path } | MediaSource::Video { path } | MediaSource::Audio { path } => {
            Some(path)
        }
        _ => None,
    }
}
pub(crate) fn check_name(name: &str) -> Result<(), EditError> {
    if name.trim().is_empty() || name.chars().count() > 1024 || name.chars().any(char::is_control) {
        return Err(EditError::Invalid("the media name"));
    }
    Ok(())
}
fn check_timecode(fps: Fps, text: Option<&str>) -> Result<(), EditError> {
    if text.is_some_and(|s| fps.parse_timecode(s).is_none()) {
        return Err(EditError::Invalid("the media timecode"));
    }
    Ok(())
}
fn encode(value: &impl Serialize) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_EXCHANGE_BYTES {
        return Err("The exchange file exceeds 16 MiB".into());
    }
    Ok(bytes)
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if bytes.len() > MAX_EXCHANGE_BYTES {
        return Err("The exchange file exceeds 16 MiB".into());
    }
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}
impl BinFile {
    pub fn export(
        project: &Project,
        name: String,
        items: Vec<MediaItem>,
    ) -> Result<Vec<u8>, String> {
        let file = Self {
            format: "picasso-bin".into(),
            version: 1,
            fps: project.fps,
            name,
            items,
        };
        file.check(project.fps).map_err(|e| e.to_string())?;
        encode(&file)
    }
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let file: Self = decode(bytes)?;
        file.check(file.fps).map_err(|e| e.to_string())?;
        Ok(file)
    }
    fn check(&self, fps: Fps) -> Result<(), EditError> {
        if self.format != "picasso-bin"
            || self.version != 1
            || !self.fps.is_valid()
            || self.fps != fps
        {
            return Err(EditError::Invalid(
                "the bin format, version or frame rate (must match the project)",
            ));
        }
        if self.items.len() > MAX_ITEMS
            || self.name.trim().is_empty()
            || self.name.chars().count() > crate::project::MAX_BIN_NAME
        {
            return Err(EditError::Invalid("the bin name or item count"));
        }
        for item in &self.items {
            check_name(&item.name)?;
            check_timecode(fps, item.timecode.as_deref())?;
            if matches!(item.source, MediaSource::Compound { .. }) {
                return Err(EditError::Invalid(
                    "compound and multicam bins require a project export",
                ));
            }
            if path(&item.source).is_some_and(|p| {
                p.trim().is_empty() || p.chars().count() > 4096 || p.chars().any(char::is_control)
            }) {
                return Err(EditError::Invalid("the bin media path"));
            }
        }
        Ok(())
    }
}
pub(crate) fn import_bin(project: &mut Project, file: BinFile) -> Result<Outcome, EditError> {
    file.check(project.fps)?;
    let mut next = project.clone();
    Command::AddBin { name: file.name }.apply(&mut next)?;
    let bin = next
        .bins
        .last()
        .map(|b| b.id)
        .ok_or(EditError::Invalid("the new bin"))?;
    for item in file.items {
        let Outcome::Media(id) = (Command::AddMedia {
            name: item.name,
            source: item.source,
            length: item.length,
            default_duration: item.default_duration,
        })
        .apply(&mut next)?
        else {
            return Err(EditError::Invalid("the bin item"));
        };
        Command::SetMediaBin {
            media: id,
            bin: Some(bin),
        }
        .apply(&mut next)?;
        Command::SetMediaTimecode {
            media: id,
            timecode: item.timecode,
        }
        .apply(&mut next)?;
    }
    next.validate()?;
    *project = next;
    Ok(Outcome::Nothing)
}
pub(crate) fn apply_metadata(
    project: &mut Project,
    changes: Vec<MetadataEdit>,
) -> Result<Outcome, EditError> {
    if changes.len() > MAX_ITEMS {
        return Err(EditError::Invalid("too many metadata edits"));
    }
    let positions: HashMap<_, _> = project
        .media
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id, i))
        .collect();
    let bins: HashSet<_> = project.bins.iter().map(|b| b.id).collect();
    let mut seen = HashSet::new();
    let mut plan = Vec::new();
    for change in changes {
        check_name(&change.name)?;
        check_timecode(project.fps, change.timecode.as_deref())?;
        let i = *positions.get(&change.media).ok_or(EditError::NoSuchMedia)?;
        if !seen.insert(change.media) || change.bin.is_some_and(|b| !bins.contains(&b)) {
            return Err(EditError::Invalid("duplicate metadata edit or missing bin"));
        }
        plan.push((i, change));
    }
    for (i, c) in plan {
        let m = &mut project.media[i];
        m.name = c.name;
        m.timecode = c.timecode;
        m.bin = c.bin;
    }
    Ok(Outcome::Nothing)
}
impl MetadataFile {
    pub fn export(project: &Project, items: &[MediaItem]) -> Result<Vec<u8>, String> {
        if items.len() > MAX_ITEMS {
            return Err("At most 10,000 metadata rows can be exported".into());
        }
        encode(&Self {
            format: "picasso-media-metadata".into(),
            version: 1,
            fps: project.fps,
            items: items
                .iter()
                .map(|m| MetadataRow {
                    original_name: m.name.clone(),
                    path: path(&m.source).map(str::to_string),
                    name: m.name.clone(),
                    timecode: m.timecode.clone(),
                    bin: m
                        .bin
                        .and_then(|id| project.bins.iter().find(|b| b.id == id))
                        .map(|b| b.name.clone()),
                })
                .collect(),
        })
    }
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        decode(bytes)
    }
    pub fn commands(&self, project: &Project) -> Result<Vec<Command>, String> {
        if self.format != "picasso-media-metadata"
            || self.version != 1
            || !self.fps.is_valid()
            || self.fps != project.fps
            || self.items.len() > MAX_ITEMS
        {
            return Err(
                "Unsupported metadata format, version, item count or project frame rate".into(),
            );
        }
        let mut index: HashMap<(&str, Option<&str>), Vec<&MediaItem>> = HashMap::new();
        for m in &project.media {
            index.entry((&m.name, path(&m.source))).or_default().push(m);
        }
        let mut seen = HashSet::new();
        let mut changes = Vec::new();
        for row in &self.items {
            check_name(&row.name).map_err(|e| e.to_string())?;
            check_timecode(project.fps, row.timecode.as_deref()).map_err(|e| e.to_string())?;
            let matches = index
                .get(&(row.original_name.as_str(), row.path.as_deref()))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if matches.len() != 1 {
                return Err(format!(
                    "{}: no unique media match; nothing imported",
                    row.original_name
                ));
            }
            let item = matches[0];
            if !seen.insert(item.id) {
                return Err("Two rows address the same media item; nothing imported".into());
            }
            let bin = match &row.bin {
                None => None,
                Some(name) => {
                    let bins: Vec<_> = project.bins.iter().filter(|b| &b.name == name).collect();
                    if bins.len() != 1 {
                        return Err(format!("{name}: no unique existing bin; nothing imported"));
                    }
                    Some(bins[0].id)
                }
            };
            if item.name != row.name || item.timecode != row.timecode || item.bin != bin {
                changes.push(MetadataEdit {
                    media: item.id,
                    name: row.name.clone(),
                    timecode: row.timecode.clone(),
                    bin,
                });
            }
        }
        Ok(if changes.is_empty() {
            Vec::new()
        } else {
            vec![Command::SetPoolMetadata { changes }]
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    fn item() -> MediaItem {
        MediaItem {
            id: MediaId(100),
            name: "shot, α".into(),
            source: MediaSource::Solid { rgb: [1, 2, 3] },
            length: None,
            default_duration: 24,
            bin: None,
            timecode: None,
        }
    }
    fn bin(p: &Project) -> BinFile {
        BinFile::read(&BinFile::export(p, "Shots".into(), vec![item()]).unwrap()).unwrap()
    }
    #[test]
    fn bin_round_trip_uses_new_ids_and_one_undo() {
        let p = Project::new("test");
        let mut s = Session::new(p.clone());
        s.dispatch(Command::ImportMediaBin { bin: bin(&p) })
            .unwrap();
        let after = s.project().clone();
        assert_eq!(after.media.len(), 1);
        assert_ne!(after.media[0].id, item().id);
        assert_eq!(after.media[0].bin, Some(after.bins[0].id));
        s.undo();
        assert_eq!(s.project(), &p);
        s.redo();
        assert_eq!(s.project(), &after);
    }
    #[test]
    fn invalid_bin_never_changes_even_the_ids() {
        let mut p = Project::new("test");
        let before = p.clone();
        let mut b = bin(&p);
        b.items.push(MediaItem {
            default_duration: 0,
            ..item()
        });
        assert!(Command::ImportMediaBin { bin: b }.apply(&mut p).is_err());
        assert_eq!(p, before);
        let mut b = bin(&p);
        b.fps = Fps::FPS_25;
        assert!(Command::ImportMediaBin { bin: b }.apply(&mut p).is_err());
        assert_eq!(p, before);
    }
    #[test]
    fn compound_and_future_formats_are_refused() {
        let p = Project::new("test");
        let mut b = bin(&p);
        b.version = 2;
        assert!(BinFile::read(&serde_json::to_vec(&b).unwrap()).is_err());
        b.version = 1;
        b.items[0].source = MediaSource::Compound { timeline: 1 };
        assert!(BinFile::read(&serde_json::to_vec(&b).unwrap()).is_err());
    }
    #[test]
    fn metadata_is_undoable_and_does_not_relink() {
        let mut p = Project::new("test");
        Command::ImportMediaBin { bin: bin(&p) }
            .apply(&mut p)
            .unwrap();
        let mut f = MetadataFile::read(&MetadataFile::export(&p, &p.media).unwrap()).unwrap();
        f.items[0].name = "renamed".into();
        f.items[0].timecode = Some("01:00:00:00".into());
        f.items[0].bin = None;
        let mut s = Session::new(p.clone());
        s.dispatch_all(f.commands(&p).unwrap()).unwrap();
        assert_eq!(s.project().media[0].name, "renamed");
        assert_eq!(s.project().media[0].source, p.media[0].source);
        s.undo();
        assert_eq!(s.project(), &p);
    }
    #[test]
    fn ambiguous_missing_duplicate_and_bad_timecode_rows_are_refused() {
        let mut p = Project::new("test");
        Command::ImportMediaBin { bin: bin(&p) }
            .apply(&mut p)
            .unwrap();
        let mut f = MetadataFile::read(&MetadataFile::export(&p, &p.media).unwrap()).unwrap();
        f.items[0].timecode = Some("00:00:00:99".into());
        assert!(f.commands(&p).is_err());
        f.items[0].timecode = None;
        f.items.push(f.items[0].clone());
        assert!(f.commands(&p).is_err());
        f.items.pop();
        p.media.push(MediaItem {
            id: MediaId(1000),
            ..p.media[0].clone()
        });
        assert!(f.commands(&p).is_err());
        p.media.clear();
        assert!(f.commands(&p).is_err());
    }
    #[test]
    fn oversized_and_malformed_files_are_refused() {
        assert!(BinFile::read(b"{}").is_err());
        assert!(MetadataFile::read(&vec![b' '; MAX_EXCHANGE_BYTES + 1]).is_err());
    }
}
