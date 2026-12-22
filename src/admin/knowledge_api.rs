use super::{err, ok, parse_json};
use super::http::{Method, Response};

pub(crate) fn handle_knowledge_packs(method: &Method, segs: &[&str], body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get if segs.len() == 3 && segs[2] == "export" => {
            match crate::memory::knowledge_pack::export_bundle(segs[0], segs[1]) {
                Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                    Ok(bundle) => ok(bundle),
                    Err(error) => err(500, &format!("serialize exported bundle: {error}")),
                },
                Err(error) if error == "knowledge pack not found" => err(404, &error),
                Err(error) => err(400, &error),
            }
        }
        Method::Get => {
            if !segs.is_empty() { return err(404, "not found"); }
            let packs = crate::memory::knowledge_pack::list();
            ok(serde_json::json!({"packs": packs}))
        }
        Method::Delete if segs.len() == 2 => {
            match crate::memory::knowledge_pack::remove(segs[0], segs[1]) {
                Ok(()) => ok(serde_json::json!({"ok": true})),
                Err(error) if error == "knowledge pack not found" => err(404, &error),
                Err(error) => err(400, &error),
            }
        }
        Method::Post if segs.first() == Some(&"search") => {
            #[derive(serde::Deserialize)]
            struct SearchRequest { query: String, user_id: u64, #[serde(default)] group_id: u64, #[serde(default)] versions: Option<Vec<String>>, #[serde(default = "default_top_k")] top_k: usize }
            fn default_top_k() -> usize { 5 }
            let request: SearchRequest = match parse_json(body) { Ok(value) => value, Err(error) => return err(400, &error) };
            if request.query.trim().is_empty() { return err(400, "query required"); }
            if request.top_k == 0 || request.top_k > 20 { return err(400, "top_k must be 1-20"); }
            let versions = request.versions.map(|items| items.into_iter().collect::<std::collections::HashSet<_>>());
            let results = crate::memory::knowledge_pack::search(&request.query, crate::memory::knowledge_pack::SessionScope { user_id: request.user_id, group_id: request.group_id }, versions.as_ref(), request.top_k);
            ok(serde_json::json!({"results": results}))
        }
        Method::Post if segs.is_empty() => {
            let is_bundle = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .is_some_and(|value| value.get("manifest").is_some() && value.get("payload").is_some());
            let imported = if is_bundle {
                crate::memory::knowledge_pack::import_bundle(body)
            } else {
                crate::memory::knowledge_pack::import_json(body)
            };
            match imported {
                Ok(pack) => ok(serde_json::json!({"ok": true, "id": pack.id, "version": pack.version})),
                Err(error) => err(400, &error),
            }
        }
        _ => err(405, "method not allowed"),
    }
}