use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use crate::util::MutexExt;

const SCHEMA_VERSION: u32 = 1;
const MAX_PACK_BYTES: usize = 8 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 2_000;
const MAX_PARAGRAPHS: usize = 50_000;

static PACK_MUTATION_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum Visibility {
    Public,
    User { user_id: u64 },
    Group { group_id: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct KnowledgePack {
    pub schema_version: u32,
    pub id: String,
    pub version: String,
    pub title: String,
    pub visibility: Visibility,
    pub documents: Vec<Document>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Document {
    pub id: String,
    pub title: String,
    pub paragraphs: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SessionScope {
    pub user_id: u64,
    pub group_id: u64,
}

fn pack_dir() -> PathBuf {
    crate::config::data_dir().join("knowledge_packs")
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+')
        })
}

fn pack_path(id: &str, version: &str) -> PathBuf {
    pack_dir().join(format!("{id}__{version}.json"))
}

impl KnowledgePack {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("unsupported schema_version".into());
        }
        if !valid_id(&self.id) || !valid_version(&self.version) {
            return Err("invalid id/version: use safe ASCII identifiers and semantic version characters".into());
        }
        if self.title.trim().is_empty() || self.title.len() > 256 {
            return Err("title must contain 1-256 bytes".into());
        }
        if self.documents.is_empty() || self.documents.len() > MAX_DOCUMENTS {
            return Err("documents count out of range".into());
        }

        let mut ids = HashSet::new();
        let mut paragraph_count = 0usize;
        for document in &self.documents {
            if !valid_id(&document.id) || !ids.insert(&document.id) {
                return Err("document ids must be unique valid ids".into());
            }
            if document.title.trim().is_empty() || document.title.len() > 512 {
                return Err("document title is invalid".into());
            }
            if document.paragraphs.is_empty() {
                return Err("document must contain paragraphs".into());
            }
            for paragraph in &document.paragraphs {
                if paragraph.trim().is_empty() || paragraph.len() > 32_768 {
                    return Err("paragraph must contain 1-32768 bytes".into());
                }
                paragraph_count += 1;
            }
        }
        if paragraph_count > MAX_PARAGRAPHS {
            return Err("too many paragraphs".into());
        }
        Ok(())
    }
}

pub(crate) fn import_json(bytes: &[u8]) -> Result<KnowledgePack, String> {
    let _guard = PACK_MUTATION_LOCK.lock_recover();
    if bytes.len() > MAX_PACK_BYTES {
        return Err("knowledge pack exceeds 8 MiB".into());
    }
    let pack: KnowledgePack = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid knowledge pack JSON: {error}"))?;
    pack.validate()?;

    let path = pack_path(&pack.id, &pack.version);
    if path.exists() {
        return Err("this pack id/version is already installed".into());
    }
    let encoded =
        serde_json::to_vec_pretty(&pack).map_err(|error| error.to_string())?;
    crate::util::atomic_write(&path, encoded)
        .map_err(|error| format!("persist knowledge pack: {error}"))?;
    Ok(pack)
}

pub(crate) fn remove(id: &str, version: &str) -> Result<(), String> {
    let _guard = PACK_MUTATION_LOCK.lock_recover();
    if !valid_id(id) || !valid_version(version) {
        return Err("invalid pack id/version".into());
    }
    std::fs::remove_file(pack_path(id, version)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "knowledge pack not found".to_string()
        } else {
            format!("remove knowledge pack: {error}")
        }
    })
}

pub(crate) fn list() -> Vec<KnowledgePack> {
    let Ok(entries) = std::fs::read_dir(pack_dir()) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for entry in entries.flatten() {
        if !entry.path().extension().is_some_and(|ext| ext == "json") {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(pack) = serde_json::from_slice::<KnowledgePack>(&bytes) else {
            continue;
        };
        if pack.validate().is_ok() {
            packs.push(pack);
        }
    }
    packs.sort_by(|left, right| (&left.id, &left.version).cmp(&(&right.id, &right.version)));
    packs
}

fn visible(visibility: &Visibility, scope: SessionScope) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::User { user_id } => *user_id == scope.user_id,
        Visibility::Group { group_id } => scope.group_id > 0 && *group_id == scope.group_id,
    }
}

pub(crate) fn search(
    query: &str,
    scope: SessionScope,
    versions: Option<&HashSet<String>>,
    top_k: usize,
) -> Vec<serde_json::Value> {
    if query.trim().is_empty() || top_k == 0 {
        return Vec::new();
    }

    let packs: Vec<_> = list()
        .into_iter()
        .filter(|pack| visible(&pack.visibility, scope))
        .filter(|pack| {
            versions.is_none_or(|selected| {
                selected.contains(&format!("{}@{}", pack.id, pack.version))
            })
        })
        .collect();

    let mut documents = Vec::new();
    let mut locations: HashMap<
        String,
        (String, String, String, usize, Arc<Vec<String>>),
    > = HashMap::new();

    for pack in packs {
        for document in pack.documents {
            let paragraphs = Arc::new(document.paragraphs);
            for (index, paragraph) in paragraphs.iter().enumerate() {
                let key = format!("{}:{}:{}:{}", pack.id, pack.version, document.id, index);
                documents.push((key.clone(), paragraph.clone()));
                locations.insert(
                    key,
                    (
                        pack.id.clone(),
                        pack.version.clone(),
                        document.id.clone(),
                        index,
                        Arc::clone(&paragraphs),
                    ),
                );
            }
        }
    }

    crate::memory::retrieval::bm25::search(query, &documents, top_k)
        .into_iter()
        .filter_map(|hit| {
            let (source_id, pack_version, document_id, paragraph_index, paragraphs) =
                locations.get(&hit.id)?;
            let content = documents
                .iter()
                .find(|(id, _)| id == &hit.id)
                .map(|(_, text)| text);
            Some(serde_json::json!({
                "content": content,
                "score": hit.score,
                "source_id": source_id,
                "pack_version": pack_version,
                "document_id": document_id,
                "paragraph_index": paragraph_index,
                "previous_paragraph": paragraph_index
                    .checked_sub(1)
                    .and_then(|index| paragraphs.get(index)),
                "next_paragraph": paragraphs.get(paragraph_index + 1),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(visibility: Visibility) -> KnowledgePack {
        KnowledgePack {
            schema_version: 1,
            id: "manual".into(),
            version: "1_0".into(),
            title: "Manual".into(),
            visibility,
            documents: vec![Document {
                id: "intro".into(),
                title: "Intro".into(),
                paragraphs: vec!["第一段内容".into(), "第二段内容".into()],
            }],
        }
    }

    #[test]
    fn accepts_semver_pack_versions() {
        let mut pack = pack(Visibility::Public);
        pack.version = "1.5.0+build.2".into();
        assert!(pack.validate().is_ok());
    }

    #[test]
    fn rejects_unsupported_schema() {
        let mut pack = pack(Visibility::Public);
        pack.schema_version = 9;
        assert!(pack.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_document_ids() {
        let mut pack = pack(Visibility::Public);
        pack.documents.push(pack.documents[0].clone());
        assert!(pack.validate().is_err());
    }

    #[test]
    fn visibility_is_scoped_to_current_session() {
        let scope = SessionScope {
            user_id: 7,
            group_id: 9,
        };
        assert!(visible(&Visibility::User { user_id: 7 }, scope));
        assert!(!visible(&Visibility::User { user_id: 8 }, scope));
        assert!(!visible(&Visibility::Group { group_id: 8 }, scope));
        assert!(visible(&Visibility::Group { group_id: 9 }, scope));
    }
}
