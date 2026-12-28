//! Changes the user sees at once, before the server has them (the app's "Show changes instantly").

use std::{
    collections::HashMap,
    future::Future,
    hash::Hash,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{CoreError, runtime};

static ON: AtomicBool = AtomicBool::new(true);

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// A value being changed.
struct Changing<V> {
    /// How many changes were shown. Held while one is shown, so a late undo can't cover a newer one.
    shown: tokio::sync::Mutex<u64>,
    /// What the server has. Held while a change is sent, so they go one at a time.
    server: tokio::sync::Mutex<V>,
}

type ByKey<K, V> = HashMap<K, Arc<Changing<V>>>;

/// The changes under way to values `V`, by what they're about (`K`).
pub struct Changes<K, V>(Mutex<ByKey<K, V>>);

impl<K, V> Default for Changes<K, V> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K, V> Changes<K, V>
where
    K: Clone + Eq + Hash + Send + 'static,
    V: Clone + Send + 'static,
{
    /// Shows `after`, then sends it, unless a newer change to the same value came meanwhile: that
    /// one is sent instead. If sending fails, what the server has shows again. `before` is what
    /// shows now. Goes on when the caller stops waiting.
    /// With instant changes off, it's sent first and shown once the server has it.
    pub async fn change<S, F>(
        self: &Arc<Self>,
        key: K,
        before: V,
        after: V,
        show: S,
        send: impl Future<Output = Result<(), CoreError>> + Send + 'static,
    ) -> Result<(), CoreError>
    where
        S: Fn(V) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), CoreError>> + Send,
    {
        if !on() {
            send.await?;
            return show(after).await;
        }
        let value = self
            .lock()
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(Changing { shown: 0.into(), server: tokio::sync::Mutex::new(before) })
            })
            .clone();
        let this = self.clone();
        let change = async move {
            let result = value.change(after, show, send).await;
            let mut changes = this.lock();
            // Only the map and this change have it: none is under way after it.
            if Arc::strong_count(&value) == 2 {
                changes.remove(&key);
            }
            result
        };
        runtime::handle()
            .spawn(change)
            .await
            .map_err(|e| CoreError::Task { reason: e.to_string() })?
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ByKey<K, V>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<V: Clone + Send> Changing<V> {
    async fn change<F: Future<Output = Result<(), CoreError>> + Send>(
        &self,
        after: V,
        show: impl Fn(V) -> F + Send + Sync,
        send: impl Future<Output = Result<(), CoreError>> + Send,
    ) -> Result<(), CoreError> {
        let mine = {
            let mut shown = self.shown.lock().await;
            show(after.clone()).await?;
            *shown += 1;
            *shown
        };
        let mut server = self.server.lock().await;
        if *self.shown.lock().await != mine {
            return Ok(());
        }
        let result = send.await;
        if result.is_ok() {
            *server = after;
        } else {
            let shown = self.shown.lock().await;
            if *shown == mine {
                show(server.clone()).await?;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::oneshot;

    use super::*;

    type Shown = Arc<Mutex<Vec<bool>>>;

    fn show(shown: &Shown) -> impl Fn(bool) -> std::future::Ready<Result<(), CoreError>> + use<> {
        let shown = shown.clone();
        move |value| {
            shown.lock().unwrap().push(value);
            std::future::ready(Ok(()))
        }
    }

    /// Changes a value to `after`; the server answers when told, with whether it accepts.
    fn change(
        changes: &Arc<Changes<u8, bool>>,
        shown: &Shown,
        after: bool,
    ) -> (oneshot::Sender<bool>, tokio::task::JoinHandle<Result<(), CoreError>>) {
        let (answer, answered) = oneshot::channel();
        let (changes, show) = (changes.clone(), show(shown));
        let task = tokio::spawn(async move {
            let send = async move {
                if answered.await.unwrap() { Ok(()) } else { Err(CoreError::network("no")) }
            };
            changes.change(1, !after, after, show, send).await
        });
        (answer, task)
    }

    async fn until(shown: &Shown, expected: &[bool]) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while *shown.lock().unwrap() != expected {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{:?}, not {expected:?}", shown.lock().unwrap()));
    }

    #[tokio::test]
    async fn shows_first_and_goes_back_if_refused() {
        let (changes, shown) = (Arc::default(), Shown::default());
        let (answer, task) = change(&changes, &shown, true);
        until(&shown, &[true]).await;
        answer.send(true).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(*shown.lock().unwrap(), [true]);

        let (answer, task) = change(&changes, &shown, false);
        until(&shown, &[true, false]).await;
        answer.send(false).unwrap();
        assert!(task.await.unwrap().is_err());
        assert_eq!(*shown.lock().unwrap(), [true, false, true]);
        assert!(changes.lock().is_empty());
    }

    #[tokio::test]
    async fn on_and_off_again_both_refused_ends_as_it_was() {
        let (changes, shown) = (Arc::default(), Shown::default());
        let (first, on) = change(&changes, &shown, true);
        until(&shown, &[true]).await;
        let (second, off) = change(&changes, &shown, false);
        until(&shown, &[true, false]).await;
        first.send(false).unwrap();
        assert!(on.await.unwrap().is_err());
        // The later change still shows.
        assert_eq!(*shown.lock().unwrap(), [true, false]);
        second.send(false).unwrap();
        assert!(off.await.unwrap().is_err());
        // Off, as on the server: not back to the "on" that never got there.
        assert_eq!(shown.lock().unwrap().last(), Some(&false));
    }

    #[tokio::test]
    async fn only_the_last_of_quick_changes_is_sent() {
        let (changes, shown) = (Arc::default(), Shown::default());
        let (first, on) = change(&changes, &shown, true);
        until(&shown, &[true]).await;
        let (skipped, off) = change(&changes, &shown, false);
        until(&shown, &[true, false]).await;
        let (last, on_again) = change(&changes, &shown, true);
        until(&shown, &[true, false, true]).await;
        first.send(true).unwrap();
        last.send(true).unwrap();
        for task in [on, off, on_again] {
            task.await.unwrap().unwrap();
        }
        // Never asked.
        assert!(skipped.is_closed());
        assert_eq!(*shown.lock().unwrap(), [true, false, true]);
        assert!(changes.lock().is_empty());
    }

    #[tokio::test]
    async fn goes_back_even_if_nobody_waits() {
        let (changes, shown) = (Arc::default(), Shown::default());
        let (answer, task) = change(&changes, &shown, true);
        until(&shown, &[true]).await;
        task.abort();
        let _ = task.await;
        answer.send(false).unwrap();
        until(&shown, &[true, false]).await;
    }
}
