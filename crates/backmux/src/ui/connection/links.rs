//! Optional public links never delay the account check or change its results.
use super::*;
use crate::bmux::{
    models_dev::Catalog,
    provider_info::{Directory, Info},
};
use std::process::{Command, Stdio};

impl Browser {
    pub(super) fn load_info(&mut self, force: bool, wake: Option<WakeSender>) {
        if self.info_rx.is_some() {
            return;
        }
        let store = self.store.clone();
        let (tx, rx) = channel();
        self.info_rx = Some(rx);
        std::thread::spawn(move || {
            Directory::refresh(&store, force, &CancelPipe::new_or_unarmed());
            let _ = tx.send(Directory::read(&store));
            if let Some(w) = wake {
                w.wake()
            }
        });
    }

    pub(super) fn pump_info(&mut self) -> bool {
        let Some(rx) = &self.info_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(mut dir) => {
                dir.merge(Catalog::read(&self.store).info);
                self.info = dir;
            }
            Err(TryRecvError::Empty) => return false,
            Err(_) => {}
        }
        self.info_rx = None;
        true
    }

    pub(super) fn proxy_info(&self, ep: &Endpoint) -> Info {
        let var = ep.catalog_variable.as_deref().or_else(|| {
            if matches!(ep.id.as_str(), "openrouter" | "venice") {
                crate::acp::provider_keys::by_name(&ep.id).map(|k| k.variable)
            } else {
                None
            }
        });
        self.info
            .info(&ep.id, var.unwrap_or_default(), None, Some(&ep.base))
    }

    pub(super) fn direct_info(&self, b: &crate::acp::provider_setup::Binding) -> Info {
        self.info
            .info(&b.key.provider, &b.key.variable, b.key.doc.as_deref(), None)
    }

    pub(super) fn selected_info(&self) -> Option<Info> {
        if self.page == Page::Key {
            return self.form_info();
        }
        if self.page == Page::Models {
            return self
                .providers
                .get(self.provider)
                .map(|p| self.proxy_info(p));
        }
        let choices = self.choices();
        match choices.get(self.index) {
            Some((_, signin::Choice::Key(b, _, _))) => Some(self.direct_info(b)),
            Some(_) => None,
            None => {
                let &i = self
                    .proxy_indices()
                    .get(self.index.checked_sub(choices.len())?)?;
                Some(self.proxy_info(&self.providers[i]))
            }
        }
    }
    pub(super) fn open_link(&mut self, c: char, wake: Option<WakeSender>) {
        let Some(info) = self.selected_info() else {
            return;
        };
        let url = match c {
            'w' => info.home,
            'b' => info.website,
            'd' => info.docs,
            _ => None,
        };
        let Some(url) = url else { return };
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        self.note = "Opening the browser…".into();
        self.spawn(wake, move || {
            let ok = Command::new(exe)
                .arg("_open-url")
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            Reply::Link(if ok {
                format!("Opened {url}")
            } else {
                format!("Open in a browser · {url}")
            })
        });
    }
}

pub(super) fn links(info: &Info, typing: bool) -> String {
    [
        (if typing { "F2 Site" } else { "w Site" }, &info.home),
        (
            if typing { "F3 Website" } else { "b Website" },
            &info.website,
        ),
        (if typing { "F4 Docs" } else { "d Docs" }, &info.docs),
    ]
    .into_iter()
    .filter_map(|(label, url)| {
        let domain = reqwest::Url::parse(url.as_ref()?).ok()?;
        Some(format!("{label} {}", domain.domain()?))
    })
    .collect::<Vec<_>>()
    .join("   ")
}

impl Browser {
    pub(super) fn link_at(&self, row: usize, col: usize) -> Option<KeyCode> {
        let hit = self.link_row.borrow();
        let (y, labels) = hit.as_ref()?;
        if row != *y
            || !matches!(self.page, Page::Providers | Page::Models | Page::Key)
            || self.editing
        {
            return None;
        }
        let mut left = 1;
        for part in labels.split("   ") {
            let right = left + part.len(); // URL hosts use ASCII.
            if (left..right).contains(&col) {
                return match part.split_once(' ')?.0 {
                    "F2" => Some(KeyCode::F(2)),
                    "F3" => Some(KeyCode::F(3)),
                    "F4" => Some(KeyCode::F(4)),
                    key => key.chars().next().map(KeyCode::Char),
                };
            }
            left = right + 3;
        }
        None
    }
}
