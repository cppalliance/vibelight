//! Accounts receivable.
use meter::Stay;
/// Invoice a bay stay in cents. Apply the gate tariff including its
/// 15 minute grace period. The invoice must match the printed quote.
pub fn debit(stay: &Stay) -> u64 {
    let chargeable = u64::from(stay.minutes).saturating_sub(15);
    chargeable.div_ceil(15) * 80
}
