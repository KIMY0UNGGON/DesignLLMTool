#[cfg(any(windows, test))]
use super::{clean_windows_path, percent_encode_segment, preview_target, PreviewTarget};
use super::{DltError, DltResult, PathBuf};

pub const BOARD_LOAD_ENV: &str = "DESIGNLLM_WEB_BOARD_LOAD";

/// Desktop-to-host control frame. The page never has access to this pipe.
#[derive(Debug, PartialEq)]
pub struct BoardRevision {
    pub root: PathBuf,
    pub entry_path: PathBuf,
    pub source_hash: String,
}

impl BoardRevision {
    pub fn frame(&self) -> DltResult<String> {
        let root = self.root.to_str().ok_or_else(|| DltError::invalid("invalid web root"))?;
        let entry = self
            .entry_path
            .to_str()
            .ok_or_else(|| DltError::invalid("invalid web entry"))?;
        if [root, entry].iter().any(|s| s.chars().any(char::is_control))
            || self.source_hash.len() != 64
            || !self.source_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(DltError::invalid("invalid materialized web revision"));
        }
        Ok(format!("load revision\t{}\t{root}\t{entry}", self.source_hash))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn parse(line: &str) -> DltResult<Self> {
        let mut fields = line.split('\t');
        let (Some("load revision"), Some(hash), Some(root), Some(entry), None) =
            (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(DltError::invalid("invalid web board control frame"));
        };
        let load = Self {
            root: root.into(),
            entry_path: entry.into(),
            source_hash: hash.into(),
        };
        load.frame()?;
        Ok(load)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn target(&self) -> DltResult<PreviewTarget> {
        let mut target = preview_target(&self.entry_path)?;
        let root = std::fs::canonicalize(&self.root)?;
        let entry = std::fs::canonicalize(&self.entry_path)?;
        let relative = entry
            .strip_prefix(&root)
            .map_err(|_| DltError::invalid("web entry is outside the revision root"))?;
        if root
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u64>().ok())
            .is_none()
            || !entry.is_file()
        {
            return Err(DltError::invalid("expected a materialized web revision"));
        }
        let path: Vec<_> = relative
            .iter()
            .map(|s| percent_encode_segment(&s.to_string_lossy()))
            .collect();
        target.url = format!("{}{}", super::PREVIEW_ORIGIN, path.join("/"));
        target.folder = clean_windows_path(root);
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_channel_preserves_paths_and_refuses_extra_fields() {
        let load = BoardRevision {
            root: "folder with spaces/1".into(),
            entry_path: "folder with spaces/1/한 글.html".into(),
            source_hash: "a".repeat(64),
        };
        let frame = load.frame().unwrap();
        assert_eq!(BoardRevision::parse(&frame).unwrap().entry_path, load.entry_path);
        assert!(BoardRevision::parse(&(frame + "\textra")).is_err());
    }

    #[test]
    fn entry_identity_uses_the_path_inside_the_revision_not_its_directory_or_basename() {
        let temp = std::env::temp_dir().join(designllm_contracts::new_id());
        let target = |rev: &str, entry: &str| {
            let root = temp.join(rev);
            let entry_path = root.join(entry);
            std::fs::create_dir_all(entry_path.parent().unwrap()).unwrap();
            std::fs::write(&entry_path, "<html></html>").unwrap();
            BoardRevision {
                root,
                entry_path,
                source_hash: "f".repeat(64),
            }
        };
        let old = target("1", "docs/index.html");
        let current = target("2", "docs/index.html");
        let moved = target("3", "other/index.html");
        assert_eq!(old.target().unwrap().url, current.target().unwrap().url);
        assert_ne!(current.target().unwrap().url, moved.target().unwrap().url);
        let outside = BoardRevision {
            entry_path: old.entry_path,
            ..current
        };
        assert!(outside.target().is_err());
        std::fs::remove_dir_all(temp).unwrap();
    }
}
