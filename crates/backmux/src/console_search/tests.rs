//! Unit tests for `.backmux/` SQLite FTS5 console search (`BM-31`).

use super::extract::{discover_sources, SourceKind};
use super::*;
use crate::vault::mask::SecretMasker;
use std::fs;
use th::pinot::recorder::PinotRecorder;
use th::pinot::vt::PinotVt;
use th::pinot::Codec;

fn write_pinot_fixture(path: &Path, lines: &[&str], spatial: Option<&str>) {
    let mut rec = PinotRecorder::new(24, 80, Codec::Zstd);
    let mut vt = PinotVt::new(24, 80);
    for l in lines {
        vt.feed(&mut rec, format!("{l}\r\n").as_bytes());
    }
    if let Some(alt) = spatial {
        vt.feed(&mut rec, format!("\x1b[?1049h\x1b[2J\x1b[1;1H{alt}").as_bytes());
    }
    vt.release_clear_hold(&mut rec);
    rec.commit_beat(0);
    let bytes = rec.finish().encode().expect("encode pinot fixture");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn fts5_indexes_pinot_logical_spatial_redacts_secrets_and_caches_incrementally() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    fs::create_dir_all(repo.join(".backmux/recordings")).unwrap();
    fs::create_dir_all(&store).unwrap();
    fs::write(repo.join(".backmux/project.toml"), "id = \"proj-bm31\"\n").unwrap();

    let secret = "sk-bm31-unit-secret-998877";
    let masker = SecretMasker::from_pairs([("api-key", secret)]).unwrap();
    let pinot_path = repo.join(".backmux/recordings/sess-alpha.pinot");
    write_pinot_fixture(
        &pinot_path,
        &[
            "cargo build phase6 fts5 indexing complete",
            &format!("debug token={secret}"),
        ],
        Some("ALT_SPATIAL_BANNER_MARKER"),
    );
    fs::write(
        repo.join(".backmux/recordings/sess-alpha.meta.json"),
        r#"{"session_id":"sess-alpha","handle":"alpha","harness":"claude","command":"cargo build"}"#,
    )
    .unwrap();

    let project = Project::resolve(&repo).unwrap();
    let sources = discover_sources(&project, &store);
    assert_eq!(sources.len(), 1);

    let mut idx = ConsoleSearchStore::open_for_project(&project).unwrap();
    let sum1 = idx.sync(&sources, &masker, false).unwrap();
    assert_eq!(sum1.sessions_indexed, 1);
    assert_eq!(sum1.files_updated, 1);
    assert_eq!(sum1.files_skipped, 0);

    // Second sync hits cache without re-extracting.
    let sum2 = idx.sync(&sources, &masker, false).unwrap();
    assert_eq!(sum2.files_updated, 0);
    assert_eq!(sum2.files_skipped, 1);

    // Logical match found with peer metadata.
    let res = idx
        .search(&SearchQuery {
            query: "fts5 indexing".into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(res.total_hits, 1);
    let hit = &res.matches[0];
    assert_eq!(hit.session_id, "sess-alpha");
    assert_eq!(hit.source_kind, "logical");
    assert_eq!(hit.handle.as_deref(), Some("alpha"));
    assert_eq!(hit.peer_target.as_deref(), Some("alpha"));
    assert!(hit.snippet.contains("«fts5»"), "{}", hit.snippet);

    // Spatial match found with source filter.
    let sp = idx
        .search(&SearchQuery {
            query: "ALT_SPATIAL_BANNER_MARKER".into(),
            source: Some(SourceKind::Spatial),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sp.total_hits, 1);
    assert_eq!(sp.matches[0].source_kind, "spatial");

    // Raw secret never appears in FTS5 index or SQLite bytes; placeholder does.
    let sec_res = idx
        .search(&SearchQuery {
            query: secret.into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sec_res.total_hits, 0);
    let db_bytes = fs::read(idx.db_path()).unwrap();
    assert!(
        !db_bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "raw secret leaked into console_search.sqlite"
    );
    let masked_res = idx
        .search(&SearchQuery {
            query: "[secret:api-key]".into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(masked_res.total_hits, 1);

    // Operator/punctuation queries must never raise FTS5 syntax errors.
    for q in ["foo/bar", "a-b:c", "NOT OR (bad", "\"unclosed", "[secret:api-key]"] {
        assert!(idx.search(&SearchQuery { query: q.into(), limit: 5, ..Default::default() }).is_ok(), "{q}");
    }

    // Deleting source prunes it from SQLite.
    fs::remove_file(&pinot_path).unwrap();
    let empty_sources = discover_sources(&project, &store);
    let sum3 = idx.sync(&empty_sources, &masker, false).unwrap();
    assert_eq!(sum3.files_pruned, 1);
    assert_eq!(sum3.sessions_indexed, 0);
}

#[test]
fn fts5_filters_and_pagination_work() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    fs::create_dir_all(repo.join(".backmux/recordings")).unwrap();
    fs::create_dir_all(&store).unwrap();
    fs::write(repo.join(".backmux/project.toml"), "id = \"proj-page\"\n").unwrap();

    write_pinot_fixture(
        &repo.join(".backmux/recordings/one.pinot"),
        &["needle alpha line 1", "needle alpha line 2"],
        None,
    );
    fs::write(
        repo.join(".backmux/recordings/one.meta.json"),
        r#"{"session_id":"one","handle":"h-one","harness":"claude"}"#,
    )
    .unwrap();
    write_pinot_fixture(
        &repo.join(".backmux/recordings/two.pinot"),
        &["needle beta line 1"],
        None,
    );
    fs::write(
        repo.join(".backmux/recordings/two.meta.json"),
        r#"{"session_id":"two","handle":"h-two","harness":"codex"}"#,
    )
    .unwrap();

    let project = Project::resolve(&repo).unwrap();
    let sources = discover_sources(&project, &store);
    let mut idx = ConsoleSearchStore::open_for_project(&project).unwrap();
    idx.sync(&sources, &SecretMasker::default(), false).unwrap();

    let page1 = idx
        .search(&SearchQuery {
            query: "needle".into(),
            limit: 2,
            offset: 0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page1.total_hits, 3);
    assert_eq!(page1.matches.len(), 2);
    assert_eq!(page1.next, Some(2));

    let page2 = idx
        .search(&SearchQuery {
            query: "needle".into(),
            limit: 2,
            offset: 2,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page2.matches.len(), 1);
    assert_eq!(page2.next, None);

    let filtered = idx
        .search(&SearchQuery {
            query: "needle".into(),
            harness: Some("codex".into()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(filtered.total_hits, 1);
    assert_eq!(filtered.matches[0].handle.as_deref(), Some("h-two"));
}

#[test]
fn build_fts5_query_rejects_empty() {
    assert!(build_fts5_query("   \t\n ").is_err());
    assert_eq!(
        build_fts5_query("foo \"bar baz\"").unwrap(),
        "\"foo\" AND \"bar baz\""
    );
}

#[test]
fn fts5_indexes_pinot_v3_spatial_rotate_inline_frames() {
    use th::pinot::archive::PinotArchive;
    use th::pinot::block::BeatOp;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let store = dir.path().join("store");
    fs::create_dir_all(repo.join(".backmux/recordings")).unwrap();
    fs::create_dir_all(&store).unwrap();
    fs::write(repo.join(".backmux/project.toml"), "id = \"proj-bm31-v3\"\n").unwrap();

    let mut rec = PinotRecorder::new(14, 60, Codec::Zstd);
    let mut vt = PinotVt::new(14, 60);
    vt.feed(&mut rec, b"\r\x1b[J\x1b[14;1Hfooter\x1b[Halpha-hdr row-00\r\nrow-01 beta-hdr");
    vt.release_clear_hold(&mut rec);
    rec.commit_beat(0);
    let mut saw_rotate = false;
    for i in 2..20u64 {
        let filler: String = (0..40)
            .map(|c| (b'a' + (((i as usize) * 5 + c * 3) % 26) as u8) as char)
            .collect();
        vt.feed(&mut rec, format!("\r\nrotate-needle-{i:02} {filler}").as_bytes());
        if let Some(r) = rec.commit_beat(i) {
            if r.ops.iter().any(|o| matches!(o, BeatOp::SpatialRotate { .. })) {
                saw_rotate = true;
            }
        }
    }
    assert!(saw_rotate, "fixture must exercise PINOT002 v5 SpatialRotate (0xf4)");
    let bytes = rec.finish().encode().unwrap();
    assert_eq!(PinotArchive::decode(&bytes).unwrap().version, 5);
    fs::write(repo.join(".backmux/recordings/rotated.pinot"), bytes).unwrap();

    let project = Project::resolve(&repo).unwrap();
    let sources = discover_sources(&project, &store);
    let mut idx = ConsoleSearchStore::open_for_project(&project).unwrap();
    idx.sync(&sources, &SecretMasker::default(), false).unwrap();

    let hits = idx
        .search(&SearchQuery {
            query: "rotate-needle-19".into(),
            limit: 5,
            ..Default::default()
        })
        .unwrap();
    assert!(hits.total_hits >= 1, "expected FTS5 hit across SpatialRotate (0xf4)");
}
