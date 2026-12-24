use std::sync::Arc;

use ::laravel::config::{Config, Env};
use ::laravel::container::Registrar;
use ::laravel::foundation::ServiceProvider;

use crate::client::Client;
use crate::dedupe::MemoryDedupe;
use crate::inbox::Inbox;
use crate::laravel::config::WabaConfig;
use crate::numbers::Numbers;
use crate::outbox::{Limits, Outbox};

/// Registers the `waba` config section; the [`Numbers`], default [`Client`], [`Outbox`],
/// [`Verifier`](crate::webhook::Verifier), [`MemoryDedupe`] and [`Inbox`] singletons; and the `waba:test` command.
///
/// Replace any of them in `with_services`, for example with a [`crate::fake::Fake`] client in
/// tests, or a shared dedupe store when you run several servers.
#[derive(Debug, Clone, Copy, Default)]
pub struct WabaServiceProvider;

impl ServiceProvider for WabaServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| Ok(app.config().section::<WabaConfig>().numbers()?));
        app.singleton(async |_app| Ok(::laravel::resolve::<Numbers>().await?.default_client()?.clone()));
        app.singleton(async |_app| {
            Ok(Outbox::new((*::laravel::resolve::<Client>().await?).clone(), Limits::default()))
        });
        app.singleton(async |app| Ok(app.config().section::<WabaConfig>().verifier()));
        app.singleton(async |_app| Ok(Arc::new(MemoryDedupe::default())));
        app.singleton(async |_app| Ok(Arc::new(Inbox::new())));
        app.discover(env!("CARGO_CRATE_NAME"));
    }
}
