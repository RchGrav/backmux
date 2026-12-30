//! Close paired browser streams when their association is revoked, using directory events.
use super::auth::{AuthOrigin, AuthStore};
use crate::events::DirWatcher;
use axum::http::HeaderMap;
use std::future::Future;
use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;
use std::sync::Arc;
use tokio::io::unix::AsyncFd;

struct WatchFd(DirWatcher);
impl AsRawFd for WatchFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.fd()
    }
}

pub(super) async fn while_authorized(
    auth: Arc<AuthStore>,
    store: &Path,
    headers: HeaderMap,
    stream: impl Future<Output = ()>,
) {
    match auth.raw_session_details(&headers) {
        Some((_, AuthOrigin::PairedDevice, _)) => {}
        Some(_) => {
            stream.await;
            return;
        }
        None => return,
    }
    let web = store.join("web");
    let Ok(watcher) = DirWatcher::database_dirs(&[&web]) else {
        return;
    };
    // The wrapper owns the descriptor until the stream and its watch both finish.
    let Ok(mut events) = (unsafe {
        AsyncFd::register_with_interest(WatchFd(watcher), tokio::io::Interest::READABLE)
    }) else {
        return;
    };
    // Subscribe before checking so a revoke between upgrade and subscription is not missed.
    if auth.session_role(&headers).is_none() {
        return;
    }
    tokio::pin!(stream);
    loop {
        tokio::select! {
            _ = &mut stream => return,
            ready = events.readable_mut() => {
                let Ok(mut ready) = ready else { return; };
                ready.get_inner_mut().0.drain();
                ready.clear_ready();
                if auth.session_role(&headers).is_none() { return; }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{auth::Role, pairing};
    #[tokio::test]
    async fn revocation_cancels_idle_stream_and_rejects_stale_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _, _) = AuthStore::load_or_create(dir.path(), None, None).unwrap();
        let (device, _) =
            pairing::record_paired_device(dir.path(), "Desktop", "direct-https-browser").unwrap();
        let (sid, _) = auth.create_paired_device_session(Role::Operator, &device.device_id);
        let mut headers = HeaderMap::new();
        headers.insert(
            "cookie",
            format!("{}={sid}", crate::web::auth::SESSION_COOKIE)
                .parse()
                .unwrap(),
        );
        let (started, ready) = tokio::sync::oneshot::channel();
        let a = Arc::clone(&auth);
        let path = dir.path().to_path_buf();
        let h = headers.clone();
        let task = tokio::spawn(async move {
            while_authorized(a, &path, h, async {
                let _ = started.send(());
                std::future::pending::<()>().await;
            })
            .await;
        });
        ready.await.unwrap();
        pairing::revoke_paired_device(dir.path(), None, &device.device_id).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        while_authorized(auth, dir.path(), headers, async {
            panic!("revoked upgrade must not run");
        })
        .await;
    }
}
