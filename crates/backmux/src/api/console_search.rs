//! `console.search` API action backed by `.backmux/console_search.sqlite` FTS5 (`BM-31`).

use super::{native::Runner, reply::Reply};
use serde_json::Value;

impl Runner<'_> {
    pub(super) fn console_search(&self, x: &Value) -> Result<Reply, Reply> {
        #[cfg(feature = "ai")]
        {
            use crate::console_search::{
                extract::{discover_sources, SourceKind},
                ConsoleSearchStore, SearchQuery,
            };
            use crate::project::Project;
            use crate::vault::{mask::mask_json_value, mask::SecretMasker, Vault};
            use serde_json::json;

            let err = |s: &str| Reply::fail("console_search", s, "console.search");
            let query = x["query"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide a non-empty query.", "console.search"))?;
            let cwd = self
                .config
                .caller
                .cwd
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .ok_or_else(|| err("Cannot resolve the working directory."))?;
            let project = Project::resolve(&cwd)
                .ok_or_else(|| err("Cannot resolve the project folder."))?;
            let fallback_masker;
            let masker = if let Some(m) = self.masker {
                m
            } else {
                let vpath = self.config.store_dir.join("vault");
                fallback_masker = if vpath.is_file() {
                    Vault::open(&vpath)
                        .and_then(|v| v.masker())
                        .map_err(|_| err("Cannot mask vault values in console search."))?
                } else {
                    SecretMasker::default()
                };
                &fallback_masker
            };
            let source = match x["source"].as_str() {
                None | Some("all") => None,
                Some(s) => Some(SourceKind::parse(s).ok_or_else(|| {
                    Reply::fail("invalid_operand", "Invalid source filter.", "console.search")
                })?),
            };
            let limit = x["limit"].as_u64().unwrap_or(20).clamp(1, 100) as u16;
            let offset = x["offset"].as_u64().unwrap_or(0);
            let reindex = x["reindex"].as_bool().unwrap_or(false);
            let sources = discover_sources(&project, &self.config.store_dir);
            let mut store = ConsoleSearchStore::open_for_project(&project).map_err(|e| err(&e))?;
            let index = store.sync(&sources, masker, reindex).map_err(|e| err(&e))?;
            let req = SearchQuery {
                query: query.to_owned(),
                session: x["session"].as_str().map(str::to_owned),
                handle: x["handle"].as_str().map(str::to_owned),
                harness: x["harness"].as_str().map(str::to_owned),
                source,
                limit,
                offset,
            };
            let out = store.search(&req).map_err(|e| err(&e))?;
            let mut data = json!({
                "query": out.query,
                "matches": out.matches,
                "total_hits": out.total_hits,
                "next": out.next,
                "index": index,
            });
            mask_json_value(&mut data, masker);
            Ok(Reply::ok(data))
        }
        #[cfg(not(feature = "ai"))]
        {
            let _ = x;
            Err(Reply::fail(
                "disabled",
                "Console FTS5 search is not enabled in this build (FEAT_AI=0).",
                "console.search",
            ))
        }
    }
}
