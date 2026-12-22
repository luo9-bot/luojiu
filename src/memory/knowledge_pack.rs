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

struct ParagraphLocation {
    pack_id: String,
    pack_version: String,
    document_id: String,
    paragraph_index: usize,
    paragraphs: Arc<Vec<String>>,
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
    let mut locations: HashMap<String, ParagraphLocation> = HashMap::new();

    for pack in packs {
        for document in pack.documents {
            let paragraphs = Arc::new(document.paragraphs);
            for (index, paragraph) in paragraphs.iter().enumerate() {
                let key = format!("{}:{}:{}:{}", pack.id, pack.version, document.id, index);
                documents.push((key.clone(), paragraph.clone()));
                locations.insert(
                    key,
                    ParagraphLocation {
                        pack_id: pack.id.clone(),
                        pack_version: pack.version.clone(),
                        document_id: document.id.clone(),
                        paragraph_index: index,
                        paragraphs: Arc::clone(&paragraphs),
                    },
                );
            }
        }
    }

    crate::memory::retrieval::bm25::search(query, &documents, top_k)
        .into_iter()
        .filter_map(|hit| {
            let location = locations.get(&hit.id)?;
            let content = documents
                .iter()
                .find(|(id, _)| id == &hit.id)
                .map(|(_, text)| text);
            Some(serde_json::json!({
                "content": content,
                "score": hit.score,
                "source_id": &location.pack_id,
                "pack_version": &location.pack_version,
                "document_id": &location.document_id,
                "paragraph_index": location.paragraph_index,
                "previous_paragraph": location.paragraph_index
                    .checked_sub(1)
                    .and_then(|index| location.paragraphs.get(index)),
                "next_paragraph": location.paragraphs.get(location.paragraph_index + 1),
            }))
        })
        .collect()
}



const BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BundleManifest {
    schema_version: u32,
    pack_id: String,
    pack_version: String,
    document_count: usize,
    payload_bytes: usize,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnowledgePackBundle {
    manifest: BundleManifest,
    payload: KnowledgePack,
}

fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
        0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut data = input.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());

    let mut h = [
        0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes(*word);
        }
        for index in 16..64 {
            let x = w[index - 15];
            let y = w[index - 2];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for index in 0..64 {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let temp1 = hh
                .wrapping_add(sum1)
                .wrapping_add(choose)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = sum0.wrapping_add(majority);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (state, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *state = state.wrapping_add(value);
        }
    }
    let mut output = String::with_capacity(64);
    for word in h {
        output.push_str(&format!("{word:08x}"));
    }
    output
}

fn bundle_bytes(pack: &KnowledgePack) -> Result<Vec<u8>, String> {
    pack.validate()?;
    let payload = serde_json::to_vec(pack).map_err(|error| error.to_string())?;
    let manifest = BundleManifest {
        schema_version: BUNDLE_SCHEMA_VERSION,
        pack_id: pack.id.clone(),
        pack_version: pack.version.clone(),
        document_count: pack.documents.len(),
        payload_bytes: payload.len(),
        sha256: sha256_hex(&payload),
    };
    serde_json::to_vec(&KnowledgePackBundle {
        manifest,
        payload: pack.clone(),
    })
    .map_err(|error| error.to_string())
}

fn parse_bundle(bytes: &[u8]) -> Result<KnowledgePack, String> {
    if bytes.len() > MAX_PACK_BYTES + 16 * 1024 {
        return Err("knowledge bundle exceeds size limit".into());
    }
    let bundle: KnowledgePackBundle = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid knowledge bundle JSON: {error}"))?;
    if bundle.manifest.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err("unsupported bundle schema_version".into());
    }
    let payload = serde_json::to_vec(&bundle.payload).map_err(|error| error.to_string())?;
    if bundle.manifest.payload_bytes != payload.len() {
        return Err("knowledge bundle payload size mismatch".into());
    }
    if bundle.manifest.sha256 != sha256_hex(&payload) {
        return Err("knowledge bundle SHA-256 mismatch".into());
    }
    if bundle.manifest.pack_id != bundle.payload.id
        || bundle.manifest.pack_version != bundle.payload.version
        || bundle.manifest.document_count != bundle.payload.documents.len()
    {
        return Err("knowledge bundle manifest does not match payload".into());
    }
    bundle.payload.validate()?;
    Ok(bundle.payload)
}

pub(crate) fn export_bundle(id: &str, version: &str) -> Result<Vec<u8>, String> {
    if !valid_id(id) || !valid_version(version) {
        return Err("invalid pack id/version".into());
    }
    let bytes = std::fs::read(pack_path(id, version)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "knowledge pack not found".to_string()
        } else {
            format!("read knowledge pack: {error}")
        }
    })?;
    if bytes.len() > MAX_PACK_BYTES {
        return Err("knowledge pack exceeds 8 MiB".into());
    }
    let pack: KnowledgePack =
        serde_json::from_slice(&bytes).map_err(|error| format!("invalid installed pack: {error}"))?;
    if pack.id != id || pack.version != version {
        return Err("installed pack identity does not match requested path".into());
    }
    bundle_bytes(&pack)
}

pub(crate) fn import_bundle(bytes: &[u8]) -> Result<KnowledgePack, String> {
    let pack = parse_bundle(bytes)?;
    let payload = serde_json::to_vec(&pack).map_err(|error| error.to_string())?;
    import_json(&payload)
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
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn bundle_round_trip_preserves_pack_and_manifest() {
        let original = pack(Visibility::Group { group_id: 42 });
        let bytes = bundle_bytes(&original).unwrap();
        assert_eq!(bytes, bundle_bytes(&original).unwrap());
        let restored = parse_bundle(&bytes).unwrap();
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.version, original.version);
        assert_eq!(restored.documents[0].paragraphs, original.documents[0].paragraphs);
        assert_eq!(restored.visibility, original.visibility);
    }

    #[test]
    fn bundle_rejects_tampered_payload_and_manifest() {
        let original = pack(Visibility::Public);
        let bytes = bundle_bytes(&original).unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["payload"]["documents"][0]["paragraphs"][0] = serde_json::json!("第三段内容");
        let tampered = serde_json::to_vec(&value).unwrap();
        assert!(parse_bundle(&tampered).unwrap_err().contains("SHA-256"));

        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["manifest"]["document_count"] = serde_json::json!(99);
        let tampered = serde_json::to_vec(&value).unwrap();
        assert!(parse_bundle(&tampered).unwrap_err().contains("manifest"));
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
