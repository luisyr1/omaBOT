//! Caché de peticiones condicionales a la forja (#390).
//!
//! `prsync`, la CI que vigilan las rutinas y `task_check` leen los mismos PR, revisiones y
//! checks cada pocos segundos. Cada GET guarda su `ETag` y su `Last-Modified`; el siguiente
//! los manda como `If-None-Match` / `If-Modified-Since` y, si la forja contesta 304, se
//! reutiliza el cuerpo guardado: no se descarga otra vez y, en GitHub, un 304 autenticado no
//! gasta cuota. Lo guardado nunca se sirve sin preguntar a la forja.
//!
//! La caché vive en memoria, es del proceso (el daemon construye un adaptador por llamada) y
//! separa las entradas por token con una huella de semilla aleatoria: no guarda credenciales.
//! Tiene tope de entradas y de bytes; al pasarlo, sale la menos usada recientemente.

use std::{
    collections::HashMap,
    hash::RandomState,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// Entradas como mucho.
const MAX_ENTRIES: usize = 1024;
/// Bytes de cuerpos guardados como mucho, entre todas las entradas.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Una respuesta más grande que esto no se guarda.
const MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    pub token: u64,
    pub url: String,
}

/// Una respuesta 2xx guardada.
#[derive(Debug, Clone)]
pub(crate) struct Cached {
    pub status: u16,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// La cabecera `Link` traía `rel="next"`.
    pub next: bool,
    pub body: Arc<[u8]>,
}

/// Contadores de la caché desde que arrancó el proceso (para `omabot doctor`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// GET que se han mandado con validador (`If-None-Match` o `If-Modified-Since`).
    pub conditional: u64,
    /// De esos, los que la forja ha contestado con 304.
    pub not_modified: u64,
    /// Respuestas guardadas ahora mismo.
    pub entries: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<CacheKey, (Cached, u64)>,
    bytes: usize,
    clock: u64,
}

#[derive(Default)]
pub(crate) struct ResponseCache {
    inner: Mutex<Inner>,
    conditional: AtomicU64,
    not_modified: AtomicU64,
}

static SHARED: OnceLock<Arc<ResponseCache>> = OnceLock::new();
static HASHER: OnceLock<RandomState> = OnceLock::new();

impl ResponseCache {
    /// La caché del proceso.
    pub fn shared() -> Arc<Self> {
        SHARED.get_or_init(Arc::default).clone()
    }

    /// Semilla aleatoria del proceso para la huella del token.
    pub fn hasher() -> &'static RandomState {
        HASHER.get_or_init(RandomState::new)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lo guardado para `key`, si tiene con qué validarse. Cuenta como petición condicional.
    pub fn get(&self, key: &CacheKey) -> Option<Cached> {
        let mut inner = self.lock();
        inner.clock += 1;
        let now = inner.clock;
        let (cached, used) = inner.entries.get_mut(key)?;
        *used = now;
        let cached = cached.clone();
        self.conditional.fetch_add(1, Ordering::Relaxed);
        Some(cached)
    }

    pub fn note_not_modified(&self) {
        self.not_modified.fetch_add(1, Ordering::Relaxed);
    }

    /// Guarda una respuesta 2xx. Sin `ETag` ni `Last-Modified` no hay con qué preguntar
    /// después: se olvida lo que hubiera.
    pub fn store(&self, key: CacheKey, cached: &Cached) {
        let mut inner = self.lock();
        if let Some((old, _)) = inner.entries.remove(&key) {
            inner.bytes -= old.body.len();
        }
        let validated = cached.etag.is_some() || cached.last_modified.is_some();
        if !validated || cached.body.len() > MAX_ENTRY_BYTES {
            return;
        }
        while !inner.entries.is_empty()
            && (inner.entries.len() >= MAX_ENTRIES || inner.bytes + cached.body.len() > MAX_BYTES)
        {
            let Some(oldest) = inner
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((old, _)) = inner.entries.remove(&oldest) {
                inner.bytes -= old.body.len();
            }
        }
        inner.clock += 1;
        let now = inner.clock;
        inner.bytes += cached.body.len();
        inner.entries.insert(key, (cached.clone(), now));
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            conditional: self.conditional.load(Ordering::Relaxed),
            not_modified: self.not_modified.load(Ordering::Relaxed),
            entries: self.lock().entries.len() as u64,
        }
    }
}

/// Contadores de la caché de peticiones condicionales de este proceso.
pub fn cache_stats() -> CacheStats {
    ResponseCache::shared().stats()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached(body: &[u8], etag: Option<&str>) -> Cached {
        Cached {
            status: 200,
            etag: etag.map(str::to_owned),
            last_modified: None,
            next: false,
            body: Arc::from(body),
        }
    }

    fn key(url: &str) -> CacheKey {
        CacheKey {
            token: 1,
            url: url.into(),
        }
    }

    #[test]
    fn keeps_only_validated_and_evicts_least_recent() {
        let cache = ResponseCache::default();
        cache.store(key("a"), &cached(b"x", None));
        assert!(cache.get(&key("a")).is_none());
        cache.store(key("a"), &cached(b"x", Some("\"1\"")));
        assert_eq!(&*cache.get(&key("a")).unwrap().body, b"x");
        // Otra respuesta sin validador borra la anterior.
        cache.store(key("a"), &cached(b"y", None));
        assert!(cache.get(&key("a")).is_none());

        for i in 0..MAX_ENTRIES {
            cache.store(key(&format!("u{i}")), &cached(b"z", Some("\"e\"")));
        }
        // Se usa la primera: la que sale es la segunda.
        assert!(cache.get(&key("u0")).is_some());
        cache.store(key("nueva"), &cached(b"z", Some("\"e\"")));
        assert!(cache.get(&key("u0")).is_some());
        assert!(cache.get(&key("u1")).is_none());
        assert_eq!(cache.stats().entries, MAX_ENTRIES as u64);
    }

    #[test]
    fn separates_tokens() {
        let cache = ResponseCache::default();
        cache.store(key("a"), &cached(b"x", Some("\"1\"")));
        let other = CacheKey {
            token: 2,
            url: "a".into(),
        };
        assert!(cache.get(&other).is_none());
    }
}
