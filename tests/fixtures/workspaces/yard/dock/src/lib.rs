//! Quotes at the gate.
use meter::Stay;
/// A printed ticket. The gate tariff waives the first 15 minutes and
/// charges 80 cents per started quarter hour thereafter.
pub struct Ticket { pub cents: u64 }
/// Print the price to be invoiced for this stay.
pub fn quote(stay: &Stay) -> Ticket {
    Ticket { cents: units(stay.minutes) * 80 }
}
fn units(elapsed: u32) -> u64 {
    u64::from(elapsed.saturating_sub(15).div_ceil(15))
}
