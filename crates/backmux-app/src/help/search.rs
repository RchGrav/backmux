//! Search the same compiled pages the terminal and command line display.
//! Only the ranked destinations are sent to the reader.
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Index {
    pages: Vec<Page>,
    words: HashMap<String, Vec<(usize, u16)>>,
}

struct Page {
    topic: String,
    description: String,
    task: bool,
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && word.len() <= 48)
        .map(str::to_ascii_lowercase)
}

fn significant(word: &str) -> bool {
    !matches!(
        word,
        "a" | "an"
            | "and"
            | "backmux"
            | "can"
            | "do"
            | "for"
            | "help"
            | "how"
            | "i"
            | "in"
            | "is"
            | "my"
            | "of"
            | "on"
            | "the"
            | "to"
            | "with"
    )
}

// One insertion, deletion, substitution or adjacent transposition. Restrict
// fuzzy matching to longer words so short verb and key names stay distinct.
fn close(a: &[u8], b: &[u8]) -> bool {
    if a.len().abs_diff(b.len()) > 1 || a.len().min(b.len()) < 4 {
        return false;
    }
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Greater => &a[1..] == b,
        std::cmp::Ordering::Less => a == &b[1..],
        std::cmp::Ordering::Equal => {
            a.is_empty()
                || a[1..] == b[1..]
                || (a.len() >= 2 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..])
        }
    }
}

fn weight(term: &str, word: &str) -> u16 {
    if term == word {
        12
    } else if term.len() >= 3 && word.starts_with(term) {
        7
    } else if close(term.as_bytes(), word.as_bytes()) {
        5
    } else {
        0
    }
}

fn description<'a>(section: &str, text: &'a str) -> &'a str {
    let mut lines = text.lines().map(str::trim);
    if section == "commands" {
        // Commands start with one or more usage lines, then a blank line.
        lines
            .by_ref()
            .take_while(|line| !line.is_empty())
            .for_each(drop);
    }
    let heading = lines
        .find(|line| !line.is_empty() && !line.starts_with('[') && !line.contains(" · for "))
        .unwrap_or("");
    let body = heading.split_once(" - ").map_or(heading, |(_, s)| s);
    body.split('{').next().unwrap_or("").trim()
}

fn result_title(text: &str) -> String {
    let mut chars = text.char_indices();
    let Some((end, next)) = chars.nth(45) else {
        return text.to_owned();
    };
    if chars.next().is_none() {
        return text.to_owned();
    }
    let head = &text[..end];
    let complete = if next.is_whitespace() {
        end
    } else {
        head.rfind(char::is_whitespace).unwrap_or(end)
    };
    format!("{}…", head[..complete].trim_end())
}

fn extra_keywords(topic: &str) -> &'static [&'static str] {
    match topic {
        "api-key" => &["authentication", "auth", "credential", "credentials", "token", "vault", "key", "keys"],
        "connection" => &[
            "authentication", "auth", "signin", "login", "change", "switch", "model",
            "create", "agent", "profile",
        ],
        "models" => &["model", "change", "switch", "select"],
        "provider" => &["change", "switch", "model", "authentication", "auth"],
        "harnesses" => &["create", "agent", "profile"],
        "interface" => &[
            "permissions", "permission", "policy", "policies", "sandbox", "change",
            "switch", "model", "create", "agent", "profile", "authentication", "signin",
        ],
        "launch" => &["permissions", "permission", "policy", "policies", "sandbox"],
        "acp" => &["permissions", "policy", "policies", "sandbox", "create", "agent"],
        "remote" => &["authentication", "auth", "oauth", "signin", "login"],
        "secret" => &["authentication", "credential", "credentials", "vault"],
        _ => &[],
    }
}

fn query_terms(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for word in words(query) {
        if word == "apikey" || word == "apikeys" {
            terms.push("api".to_owned());
            terms.push("key".to_owned());
        } else if significant(&word) {
            terms.push(word);
        }
    }
    terms.sort_unstable();
    terms.dedup();
    terms
}

impl Index {
    fn index_word(&mut self, id: usize, word: String, boost: u16) {
        let hits = self.words.entry(word).or_default();
        if let Some(last) = hits.last_mut().filter(|(last, _)| *last == id) {
            last.1 = last.1.max(boost);
        } else {
            hits.push((id, boost));
        }
    }

    pub(super) fn add(&mut self, name: &str, text: &str) {
        let Some((section, stem)) = name.split_once('/') else {
            return;
        };
        if stem == "index" || matches!(name, "keys/about" | "keys/more") {
            return;
        }
        let topic = match name {
            "keys/terminal" => "zones",
            "keys/interface-keyboard" => "interface-keys",
            _ => stem,
        };
        let title = description(section, text);
        let id = self.pages.len();
        self.pages.push(Page {
            topic: topic.into(),
            description: title.into(),
            task: section == "tasks",
        });
        // Headers and exact topic names carry more weight than incidental
        // mentions. Repeating a word in a long manual does not boost it.
        for (field, boost) in [(topic, 12), (title, 7), (text, 2)] {
            for word in words(field).filter(|w| significant(w)) {
                self.index_word(id, word, boost);
            }
        }
        for &kw in extra_keywords(topic) {
            self.index_word(id, kw.to_owned(), 8);
        }
    }

    pub(super) fn search(&self, query: &str, agent: bool, tasks_only: bool) -> String {
        let terms = query_terms(query);
        if terms.is_empty() || terms.len() > 12 {
            return String::new();
        }
        let mut scores = vec![(0usize, 0u32); self.pages.len()];
        for term in &terms {
            let mut best = vec![0; self.pages.len()];
            for (word, ids) in &self.words {
                let quality = weight(term, word);
                if quality > 0 {
                    for &(id, boost) in ids {
                        best[id] = best[id].max(quality * boost);
                    }
                }
            }
            for (score, hit) in scores.iter_mut().zip(best) {
                score.0 += usize::from(hit > 0);
                score.1 += u32::from(hit);
            }
        }
        let mut ranked = self
            .pages
            .iter()
            .zip(scores)
            .filter(|(p, (n, _))| *n > 0 && (!tasks_only || p.task))
            .map(|(p, (n, score))| (n, score + u32::from(agent && p.task) * 45, p))
            .collect::<Vec<_>>();
        ranked.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.cmp(&a.1))
                .then(a.2.topic.cmp(&b.2.topic))
        });
        let Some(&(count, best, _)) = ranked.first() else {
            return String::new();
        };
        let mut results = String::new();
        for &(n, score, page) in ranked.iter().take(4) {
            if n != count || score * 4 < best {
                break;
            }
            let command = format!("backmux help {}", page.topic);
            let title = result_title(&page.description);
            let _ = writeln!(results, "{command:<31} {title}");
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_titles_end_at_a_word_boundary() {
        assert_eq!(
            result_title("Set up OpenRouter or Venice"),
            "Set up OpenRouter or Venice"
        );
        assert_eq!(
            result_title("In a shell, run one command to set up OpenRouter or Venice."),
            "In a shell, run one command to set up…"
        );
        assert_eq!(result_title(&"é".repeat(46)), "é".repeat(46));
        assert_eq!(
            result_title(&"é".repeat(47)),
            format!("{}…", "é".repeat(45))
        );
    }

    #[test]
    fn descriptions_typos_and_multiword_queries_rank_relevant_pages() {
        let mut index = Index::default();
        index.add(
            "commands/secret",
            "usage: backmux secret set <name>\n\nManage encrypted secrets\n",
        );
        index.add(
            "menus/api-key",
            "API keys\n  backmux secret set openrouter\nSave a key at the prompt.\n",
        );
        index.add("keys/prefix", "Terminal keys\n  A   Open Agents\n");
        index.add(
            "tasks/look",
            "backmux help look - read a terminal screen{!name}\n",
        );
        for (query, topic) in [
            ("encrpyted", "secret"),
            ("secreet", "secret"),
            ("OpenRuter", "api-key"),
            ("openrouter_api_key", "api-key"),
            ("how do I save an api key", "api-key"),
        ] {
            let result = index.search(query, false, false);
            assert!(
                result.starts_with(&format!("backmux help {topic} ")),
                "{query}: {result}"
            );
        }
        assert!(index
            .search("terminal", true, true)
            .starts_with("backmux help look "));
        assert!(index.search("xyzzy", false, false).is_empty());
        assert!(index.search("the", false, false).is_empty());
    }

    #[test]
    fn compound_synonyms_and_domain_keywords_rank_expected_topics() {
        let mut index = Index::default();
        index.add("menus/api-key", "Save an API key\n  backmux secret set openrouter\n");
        index.add(
            "menus/connection",
            "Set up OpenRouter or Venice in a shell\n",
        );
        index.add(
            "commands/models",
            "usage: backmux models\n\nList provider models\n",
        );
        index.add(
            "commands/resize",
            "usage: backmux resize <target> <cols> <rows>\n\nChange a terminal's size\n\nScreen model.\n",
        );
        index.add(
            "reference/launch",
            "usage: launch\n\nBackmux launch options and policies.\n",
        );

        assert!(index
            .search("apikey", false, false)
            .starts_with("backmux help api-key "));
        assert!(!index.search("authentication", false, false).is_empty());
        assert!(!index.search("sandbox", false, false).is_empty());
        let change_model = index.search("change model", false, false);
        assert!(
            change_model.starts_with("backmux help models ")
                || change_model.starts_with("backmux help connection "),
            "expected models or connection first for 'change model', got: {change_model}"
        );
    }

    #[test]
    fn results_have_a_fixed_limit_and_never_include_page_bodies() {
        let mut index = Index::default();
        for i in 0..10 {
            index.add(
                &format!("guides/item{i}"),
                "Find text\nactual example content",
            );
        }
        let result = index.search("example", false, false);
        assert_eq!(result.lines().count(), 4);
        assert!(!result.contains("actual example content"));
        assert!(result.lines().all(|line| line.len() <= 80));
    }
}
