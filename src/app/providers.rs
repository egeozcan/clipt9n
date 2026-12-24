//! Providers for actions that send over another connection, or with
//! another model, than the main one (`ClipApp::provider`).
//!
//! Built on first use and only in the worker: reading a key can block or
//! make the system ask the user, and nothing else may read one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

use crate::config::{Config, ConnectionId};
use crate::error::TranslateError;
use crate::llm::LlmProvider;

/// Connection, model and timeout: all a provider is built from.
type Key = (ConnectionId, String, u64);
type Build = dyn Fn(&Config, Zeroizing<String>) -> Result<Arc<dyn LlmProvider>, TranslateError>
    + Send
    + Sync;

pub(super) struct ProviderCache {
    build: Box<Build>,
    built: Mutex<Built>,
}

#[derive(Default)]
struct Built {
    /// Bumped whenever entries are dropped: a provider whose key was read
    /// before that isn't stored after it.
    round: u64,
    providers: HashMap<Key, Arc<dyn LlmProvider>>,
}

impl Default for ProviderCache {
    fn default() -> Self {
        Self::new(|cfg, key| crate::llm::factory::build_provider(cfg, key, None))
    }
}

impl ProviderCache {
    pub(super) fn new(
        build: impl Fn(&Config, Zeroizing<String>) -> Result<Arc<dyn LlmProvider>, TranslateError>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            build: Box::new(build),
            built: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Built> {
        self.built.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The provider for `cfg`'s connection. Blocks: call it off the UI
    /// thread and the async workers.
    pub(super) fn get(&self, cfg: &Config) -> Result<Arc<dyn LlmProvider>, TranslateError> {
        let key = (
            cfg.connection_id(),
            cfg.provider.model.clone(),
            cfg.provider.timeout_seconds,
        );
        let round = {
            let built = self.lock();
            if let Some(provider) = built.providers.get(&key) {
                return Ok(Arc::clone(provider));
            }
            built.round
        };
        // Not under the lock: a keychain may ask the user first.
        let secret = crate::llm::factory::connection_key(&cfg.provider)?;
        let provider = (self.build)(cfg, secret)?;
        let mut built = self.lock();
        if built.round == round {
            built.providers.insert(key, Arc::clone(&provider));
        }
        Ok(provider)
    }

    /// Keys or connections were saved: read everything again.
    pub(super) fn clear(&self) {
        let mut built = self.lock();
        built.round += 1;
        built.providers.clear();
    }

    /// This connection's key was rejected: read it again next time.
    pub(super) fn forget(&self, connection: &ConnectionId) {
        let mut built = self.lock();
        built.round += 1;
        built.providers.retain(|(id, ..), _| id != connection);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn cfg(var: &str) -> Config {
        let mut cfg = Config::default();
        cfg.provider.api_key.source = "env".into();
        cfg.provider.api_key.env_var = var.into();
        cfg
    }

    #[test]
    fn a_key_is_read_once_per_connection_and_model() {
        std::env::set_var("CLIPT9N_CACHE_KEY", "sk-cache");
        let builds = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&builds);
        let cache = ProviderCache::new(move |cfg, key| {
            counter.fetch_add(1, Ordering::Relaxed);
            crate::llm::factory::build_provider(cfg, key, None)
        });
        let main = cfg("CLIPT9N_CACHE_KEY");
        let mut other_model = main.clone();
        other_model.provider.model = "small".into();
        let mut other_address = main.clone();
        other_address.provider.base_url = "https://llm.example.com/v1".into();
        for _ in 0..2 {
            for cfg in [&main, &other_model, &other_address] {
                cache.get(cfg).unwrap();
            }
        }
        assert_eq!(builds.load(Ordering::Relaxed), 3);
        cache.forget(&main.connection_id());
        for cfg in [&main, &other_model, &other_address] {
            cache.get(cfg).unwrap();
        }
        assert_eq!(builds.load(Ordering::Relaxed), 5, "both models over it");
        cache.clear();
        cache.get(&other_address).unwrap();
        assert_eq!(builds.load(Ordering::Relaxed), 6);
    }

    #[test]
    fn a_missing_key_is_an_error_and_is_looked_up_again() {
        let cache = ProviderCache::default();
        let mut cfg = cfg("CLIPT9N_CACHE_KEY_LATER");
        assert!(matches!(
            cache.get(&cfg),
            Err(TranslateError::MissingApiKey { .. })
        ));
        std::env::set_var("CLIPT9N_CACHE_KEY_LATER", " ");
        assert!(matches!(
            cache.get(&cfg),
            Err(TranslateError::MissingApiKey { .. })
        ));
        std::env::set_var("CLIPT9N_CACHE_KEY_LATER", "sk-later");
        assert!(cache.get(&cfg).is_ok());
        // A local model needs none.
        cfg.provider.kind = "ollama".into();
        cfg.provider.base_url = "http://localhost:11434/v1".into();
        cfg.provider.api_key.env_var = "CLIPT9N_CACHE_KEY_NEVER".into();
        assert!(cache.get(&cfg).is_ok());
    }

    #[test]
    fn a_provider_built_with_an_old_key_is_not_kept() {
        std::env::set_var("CLIPT9N_CACHE_KEY_OLD", "sk-old");
        let cache = Arc::new_cyclic(|weak: &std::sync::Weak<ProviderCache>| {
            let weak = weak.clone();
            ProviderCache::new(move |cfg, key| {
                // A save lands while the key is being read.
                weak.upgrade().unwrap().clear();
                crate::llm::factory::build_provider(cfg, key, None)
            })
        });
        let cfg = cfg("CLIPT9N_CACHE_KEY_OLD");
        cache.get(&cfg).unwrap();
        assert!(cache.lock().providers.is_empty());
    }
}
