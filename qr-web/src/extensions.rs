//! Typed service registry: how a module gets things the core `AppState`
//! does not know about.
//!
//! `AppState` holds only what every edition has (repositories, renderer,
//! storage, config). A module that needs more (the hosted domain-management
//! gRPC client, a billing provider, ...) defines its own service type; the
//! **binary** constructs it and registers it here, and the module's
//! handlers extract it with [`Ext<T>`]. Core crates never name hosted types
//! and `AppState` never grows a field per feature.
//!
//! ```ignore
//! let ext = Extensions::new().with(Arc::new(DomainClient::connect(addr).await?));
//! let state = AppState { ext, ..state };
//! // in a handler:
//! async fn list(Ext(domains): Ext<DomainClient>, page: PageContext) -> ... {}
//! ```
//! A module that cannot work without a service says so in
//! [`Module::startup_check`](crate::Module::startup_check), so a missing
//! registration fails at boot, not on the first request.

use crate::state::AppState;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use qr_core::Error;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Extensions {
    map: Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl Extensions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a service, replacing any earlier one of the same type.
    pub fn with<T: Send + Sync + 'static>(self, service: Arc<T>) -> Self {
        let mut map = (*self.map).clone();
        map.insert(TypeId::of::<T>(), service);
        Extensions { map: Arc::new(map) }
    }

    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.map
            .get(&TypeId::of::<T>())
            .cloned()
            .and_then(|a| a.downcast::<T>().ok())
    }

    pub fn contains<T: Send + Sync + 'static>(&self) -> bool {
        self.map.contains_key(&TypeId::of::<T>())
    }
}

/// Extractor for a registered service. Missing registration is a
/// configuration bug: it answers 500 (and logs), never a panic.
pub struct Ext<T>(pub Arc<T>);

#[axum::async_trait]
impl<T: Send + Sync + 'static> FromRequestParts<AppState> for Ext<T> {
    type Rejection = crate::WebError;

    async fn from_request_parts(
        _parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        state.ext.get::<T>().map(Ext).ok_or_else(|| {
            tracing::error!(
                service = std::any::type_name::<T>(),
                "service not registered"
            );
            crate::WebError(Error::Storage(format!(
                "service {} not registered",
                std::any::type_name::<T>()
            )))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct A(u8);
    struct B;

    #[test]
    fn register_and_get_by_type() {
        let e = Extensions::new().with(Arc::new(A(7)));
        assert_eq!(e.get::<A>().unwrap().0, 7);
        assert!(e.get::<B>().is_none());
        assert!(e.contains::<A>() && !e.contains::<B>());
        // Replacing keeps one entry; clones share nothing mutable.
        let e2 = e.clone().with(Arc::new(A(9)));
        assert_eq!(e.get::<A>().unwrap().0, 7);
        assert_eq!(e2.get::<A>().unwrap().0, 9);
    }
}
