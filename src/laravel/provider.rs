use std::sync::Arc;

use ::laravel::config::{Config, Env};
use ::laravel::container::Registrar;
use ::laravel::foundation::ServiceProvider;

use crate::analytics::CostMeter;
use crate::client::Client;
use crate::dedupe::Dedupe;
use crate::inbox::Inbox;
use crate::laravel::config::WabaConfig;
use crate::numbers::Numbers;
use crate::optout::OptOuts;
use crate::outbox::{Limits, Outbox};
use crate::store::{Store, StoreDedupe};

/// Registers the `waba` config section and these singletons: [`Numbers`], the default
/// [`Client`], [`Outbox`], [`Verifier`](crate::webhook::Verifier), `Arc<dyn Store>` (from
/// `WABA_STORE`), `Arc<dyn Dedupe>` over it, [`OptOuts`] over it, [`CostMeter`] and [`Inbox`];
/// plus the `waba:test`, `waba:templates` and `waba:campaign` commands.
///
/// Replace any of them in `with_services`, for example with a [`crate::fake::Fake`] client in
/// tests. Register a [`crate::router::Router`] instance to have the webhook route messages to
/// it.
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
        app.singleton(async |app| Ok(app.config().section::<WabaConfig>().store().await?));
        app.singleton(async |_app| {
            let store = (*::laravel::resolve::<Arc<dyn Store>>().await?).clone();
            Ok(Arc::new(StoreDedupe::new(store, std::time::Duration::from_secs(24 * 3600))) as Arc<dyn Dedupe>)
        });
        app.singleton(async |_app| Ok(OptOuts::new((*::laravel::resolve::<Arc<dyn Store>>().await?).clone())));
        app.singleton(async |_app| Ok(Arc::new(CostMeter::new())));
        app.singleton(async |_app| Ok(Arc::new(Inbox::new())));
        app.discover(env!("CARGO_CRATE_NAME"));
    }
}
