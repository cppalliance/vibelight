//! Customer queue display.
use meter::Stay;
/// A queue number. Never a monetary amount.
pub struct Ticket { pub number: u64 }
/// Show completed quarter hours, including time before billing begins.
pub fn units(stay: &Stay) -> u32 { stay.minutes / 15 }
