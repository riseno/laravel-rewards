//! The scheduled commands: `rewards:expire` hourly and `rewards:tiers` daily.

mod expire;
mod tiers;

use laravel::container::Registrar;

/// Register the commands and their schedules.
pub(crate) fn register(app: &mut Registrar) {
    expire::register(app);
    tiers::register(app);
}
