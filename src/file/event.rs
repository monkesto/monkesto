use super::FileReference;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum FileEvent {
    Created,
    Uploaded {
        #[serde(with = "media_type_string")]
        media_type: mime::Mime,
        size: u64,
        sha256: [u8; 32],
    },
    Retained {
        reference: FileReference,
    },
    Released {
        reference: FileReference,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileMetadata {
    pub media_type: mime::Mime,
    /// Length of the stored object in bytes.
    pub size: u64,
    pub sha256: [u8; 32],
}

impl FileMetadata {
    pub(super) fn uploaded(&self) -> FileEvent {
        FileEvent::Uploaded {
            media_type: self.media_type.clone(),
            size: self.size,
            sha256: self.sha256,
        }
    }
}

#[derive(Default)]
pub(super) struct FileState {
    pub metadata: Option<FileMetadata>,
    pub active: HashSet<FileReference>,
    pub released: HashSet<FileReference>,
}

impl FileState {
    pub fn is_fully_released(&self) -> bool {
        self.active.is_empty() && !self.released.is_empty()
    }

    pub fn replay(events: impl IntoIterator<Item = FileEvent>) -> Self {
        let mut state = Self::default();
        for event in events {
            match event {
                FileEvent::Created => {}
                FileEvent::Uploaded {
                    media_type,
                    size,
                    sha256,
                } => {
                    state.metadata = Some(FileMetadata {
                        media_type,
                        size,
                        sha256,
                    });
                }
                FileEvent::Retained { reference } => {
                    state.active.insert(reference);
                }
                FileEvent::Released { reference } => {
                    state.active.remove(&reference);
                    state.released.insert(reference);
                }
            }
        }
        state
    }
}

mod media_type_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &mime::Mime, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<mime::Mime, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
