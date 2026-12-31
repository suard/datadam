//! Saving the connections and the settings. Each save has a number that goes
//! up with every one. One file is written at a time, and a save that is older
//! than one already handled is not written.

use std::sync::Arc;

use datadam_core::domain::{AppConfig, Settings};
use datadam_core::error::ConfigError;
use datadam_core::ports::{ConfigStore, SettingsStore};

/// Which file was saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    Config,
    Settings,
}

/// Where what was in the file is kept, when it could not be read, or why the
/// save failed.
pub(crate) type Outcome = Result<Option<String>, String>;

/// The number of the last save of a file, locked while it is written.
type Last = Arc<tokio::sync::Mutex<u64>>;

#[derive(Clone)]
pub(crate) struct Saving {
    config: Arc<dyn ConfigStore>,
    settings: Arc<dyn SettingsStore>,
    last_config: Last,
    last_settings: Last,
}

impl Saving {
    pub(crate) fn new(config: Arc<dyn ConfigStore>, settings: Arc<dyn SettingsStore>) -> Self {
        Self {
            config,
            settings,
            last_config: Last::default(),
            last_settings: Last::default(),
        }
    }

    pub(crate) async fn config(self, number: u64, config: AppConfig) -> Outcome {
        let store = self.config;
        write(self.last_config, number, move || {
            store.save(&config).map(|()| None)
        })
        .await
    }

    pub(crate) async fn settings(self, number: u64, settings: Settings) -> Outcome {
        let store = self.settings;
        write(self.last_settings, number, move || store.save(&settings)).await
    }
}

/// Runs `save` in a blocking task, unless a newer one was handled: then there
/// is nothing left to do.
async fn write(
    last: Last,
    number: u64,
    save: impl FnOnce() -> Result<Option<String>, ConfigError> + Send + 'static,
) -> Outcome {
    let mut last = last.lock_owned().await;
    if number <= *last {
        return Ok(None);
    }
    // The lock goes along: it is held until the file is written, also when
    // nobody waits for the answer any more.
    let written = tokio::task::spawn_blocking(move || {
        *last = number;
        save().map_err(|e| e.to_string())
    });
    // The app waits for an answer, also when the store panics.
    written
        .await
        .unwrap_or_else(|_| Err("Something went wrong in Datadam".into()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use datadam_core::domain::{AppConfig, ConnectionConfig, DriverKind, Settings, UpdateSettings};
    use datadam_core::error::ConfigError;
    use datadam_core::ports::{ConfigStore, Ports};
    use datadam_core::testing::{MemoryConfig, MemorySettings, ports};

    use crate::{Request, Response, Saved, Worker};

    /// Connections with one of this name.
    fn named(name: &str) -> AppConfig {
        let mut connection = ConnectionConfig::new(DriverKind::MariaDb);
        connection.name = name.into();
        let mut config = AppConfig::default();
        config.upsert(connection);
        config
    }

    fn names(config: &AppConfig) -> Vec<&str> {
        config.connections.iter().map(|c| c.name.as_str()).collect()
    }

    fn save(number: u64, name: &str) -> Request {
        Request::SaveConfig {
            number,
            config: named(name),
        }
    }

    fn saved(response: Response) -> (Saved, Result<Option<String>, String>) {
        match response {
            Response::Saved { what, result } => (what, result),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_older_save_never_wins() {
        let config = Arc::new(MemoryConfig::default());
        let settings = Arc::new(MemorySettings::default());
        let worker = Worker::new(Ports {
            config: config.clone(),
            settings: settings.clone(),
            ..ports()
        });
        for (number, name) in [(2, "newer"), (1, "older")] {
            let response = worker.run(save(number, name)).await;
            assert_eq!(saved(response), (Saved::Config, Ok(None)), "{name}");
        }
        assert_eq!(names(&config.saved.lock().unwrap()), ["newer"]);

        // The other file has numbers of its own.
        let off = Settings {
            updates: UpdateSettings {
                check_updates: false,
                ..UpdateSettings::default()
            },
            ..Settings::default()
        };
        let request = Request::SaveSettings {
            number: 1,
            settings: off.clone(),
        };
        let response = worker.run(request).await;
        assert_eq!(saved(response), (Saved::Settings, Ok(None)));
        assert_eq!(*settings.saved.lock().unwrap(), off);
    }

    /// Takes a while to save, and records when it began and ended.
    #[derive(Default)]
    struct Recording {
        events: Mutex<Vec<String>>,
        fails_once: AtomicBool,
    }

    impl ConfigStore for Recording {
        fn load(&self) -> AppConfig {
            AppConfig::default()
        }

        fn save(&self, config: &AppConfig) -> Result<(), ConfigError> {
            let name = names(config).join(",");
            self.events.lock().unwrap().push(format!("begin {name}"));
            std::thread::sleep(Duration::from_millis(50));
            self.events.lock().unwrap().push(format!("end {name}"));
            if self.fails_once.swap(false, Ordering::SeqCst) {
                return Err(ConfigError::Write("disk full".into()));
            }
            Ok(())
        }

        fn location(&self) -> Option<String> {
            None
        }
    }

    fn worker_with(store: &Arc<Recording>) -> Worker {
        Worker::new(Ports {
            config: store.clone(),
            ..ports()
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn saves_do_not_overlap() {
        let store = Arc::new(Recording::default());
        let worker = worker_with(&store);
        let first = tokio::spawn(worker.run(save(1, "a")));
        // The second one is asked for while the first is being written.
        while store.events.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        worker.run(save(2, "b")).await;
        first.await.unwrap();
        let events = store.events.lock().unwrap();
        assert_eq!(*events, ["begin a", "end a", "begin b", "end b"]);
    }

    #[tokio::test]
    async fn a_save_after_a_failed_one_is_written() {
        let store = Arc::new(Recording::default());
        store.fails_once.store(true, Ordering::SeqCst);
        let worker = worker_with(&store);
        let failed = worker.run(save(2, "a")).await;
        assert_eq!(saved(failed), (Saved::Config, Err("disk full".into())));
        // An older one is not written after the failure of a newer one.
        let older = worker.run(save(1, "old")).await;
        assert_eq!(saved(older), (Saved::Config, Ok(None)));
        let next = worker.run(save(3, "b")).await;
        assert_eq!(saved(next), (Saved::Config, Ok(None)));
        let events = store.events.lock().unwrap();
        assert_eq!(*events, ["begin a", "end a", "begin b", "end b"]);
    }
}
