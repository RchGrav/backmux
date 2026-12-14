//! A bookmark contains a durable run identity and search settings. No handle,
//! result text, file descriptor or authorization survives the transfer.
use super::{
    closed, failure, invalid, permitted, stale, ActionResult, Archive, Example, Host,
    OccurrenceRef, Position, Reply, RunRef, Settings,
};
use serde::{Deserialize, Serialize};

/// Treat saved searches as private data. They contain the query and hashed
/// terms for excluded examples. The hashes serve only to compare rows.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchBookmark {
    version: u32,
    recording: RunRef,
    settings: Settings,
    position: Anchor,
    examples: Vec<Exclusion>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Anchor {
    Nearest,
    First,
    Last,
    At(OccurrenceRef),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exclusion {
    occurrence: OccurrenceRef,
    terms: Vec<u32>,
}

impl Host {
    pub(super) fn save_search(&self, id: &str) -> ActionResult<SearchBookmark> {
        let live = self.searches.entries.get(id).ok_or_else(closed)?;
        live.vault_revision.check(&self.config)?;
        let recording = &live.run.reference;
        permitted(&self.config, &recording.process)?;
        let (_, page) = live
            .search
            .watch()
            .latest()
            .filter(|(_, p)| p.info.generation == live.generation && p.info.done && !p.info.failed)
            .ok_or_else(|| {
                failure(
                    "search_not_ready",
                    "Read the complete search results before saving a bookmark.",
                )
            })?;
        // Redacting the query would change which occurrences qualify on restore.
        if self.masker.mask_str(&live.settings.query) != live.settings.query {
            return Err(failure(
                "sensitive_query",
                "The query contains a stored credential. Change the query before saving.",
            ));
        }
        let occurrence = |hit| OccurrenceRef {
            recording: recording.clone(),
            hit,
        };
        let position = match page.position {
            Position::Nearest => Anchor::Nearest,
            Position::First => Anchor::First,
            Position::Last => Anchor::Last,
            Position::At(hit) => Anchor::At(occurrence(hit)),
        };
        Ok(SearchBookmark {
            version: 1,
            recording: recording.clone(),
            settings: live.settings.clone(),
            position,
            examples: page
                .examples
                .iter()
                .map(|e| Exclusion {
                    occurrence: occurrence(e.hit),
                    terms: e.terms.clone(),
                })
                .collect(),
        })
    }

    pub(super) fn restore_search(&mut self, bookmark: SearchBookmark) -> ActionResult<Reply> {
        let SearchBookmark {
            version,
            recording,
            settings,
            position,
            examples,
        } = bookmark;
        if version != 1
            || recording.run == 0
            || examples.len() > 8
            || !(1..=100).contains(&settings.height)
            || settings.query.contains('\0')
            || settings.query.chars().count() > 1024
            || settings
                .region
                .is_some_and(|(y, x)| u16::try_from(y).is_err() || u16::try_from(x).is_err())
        {
            return Err(invalid(
                "Invalid search bookmark or unsupported bookmark version.",
            ));
        }
        let run =
            Archive::open(&self.config, recording.process.clone())?.run(Some(recording.run))?;
        if run.reference != recording {
            return Err(stale());
        }
        let resolve = |r: OccurrenceRef| {
            if r.recording != recording {
                return Err(stale());
            }
            run.validate_hit(r.hit)?;
            Ok(r.hit)
        };
        let position = match position {
            Anchor::Nearest => Position::Nearest,
            Anchor::First => Position::First,
            Anchor::Last => Position::Last,
            Anchor::At(r) => Position::At(resolve(r)?),
        };
        let examples = examples
            .into_iter()
            .map(|e| {
                if !(1..=64).contains(&e.terms.len())
                    || e.terms
                        .iter()
                        .enumerate()
                        .any(|(i, t)| e.terms[..i].contains(t))
                {
                    return Err(invalid("Invalid exclusion in search bookmark."));
                }
                Ok(Example {
                    hit: resolve(e.occurrence)?,
                    terms: e.terms,
                })
            })
            .collect::<ActionResult<Vec<_>>>()?;
        self.start_search(run, settings, position, examples)
    }
}
