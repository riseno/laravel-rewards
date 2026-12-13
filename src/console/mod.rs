//! The scheduled commands: `rewards:expire` hourly and `rewards:tiers` daily.

mod expire;
mod tiers;

use laravel::container::Registrar;

/// Register the commands and their schedules.
pub(crate) fn register(app: &mut Registrar) {
    expire::register(app);
    tiers::register(app);
}

/// `n` accounts, or `1 account`.
fn accounts(n: usize) -> String {
    format!("{n} account{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_account_is_singular() {
        assert_eq!(super::accounts(1), "1 account");
        assert_eq!(super::accounts(0), "0 accounts");
        assert_eq!(super::accounts(12), "12 accounts");
    }
}
