//! A dispatch board for a carrier's customers. Other applications link this
//! library. A shipment belongs to one account and one depot.

/// A billing account. Account and depot numbers occupy separate namespaces.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AccountId(pub u64);

/// A depot. Assigning a depot number as an account is a billing error.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DepotId(pub u64);

/// A parcel booking. Customers can amend the weight before dispatch.
pub struct Booking {
    pub account: AccountId,
    pub depot: DepotId,
    /// Billable weight in grams. Always in the range 1 through 30,000.
    pub grams: u32,
}

impl Booking {
    /// Rejects weights outside the carrier's accepted range.
    pub fn new(account: AccountId, depot: DepotId, grams: u32) -> Option<Self> {
        (1..=30_000).contains(&grams).then_some(Self {
            account,
            depot,
            grams,
        })
    }

    /// Changes the weight only if the new value is valid.
    pub fn reweigh(&mut self, grams: u32) -> bool {
        if !(1..=30_000).contains(&grams) {
            return false;
        }
        self.grams = grams;
        true
    }
}

/// An in-process list of bookings in arrival order.
#[derive(Default)]
pub struct Board {
    bookings: Vec<Booking>,
}

impl Board {
    /// Creates an empty board for a new day.
    pub fn new() -> Self {
        Self::default()
    }

    /// Resumes a day with the supplied bookings in arrival order.
    pub fn resume(bookings: Vec<Booking>) -> Self {
        Self { bookings }
    }

    /// Adds a booking at the end of the board.
    pub fn book(&mut self, booking: Booking) {
        self.bookings.push(booking);
    }

    /// Number of bookings still on the board.
    pub fn len(&self) -> usize {
        self.bookings.len()
    }

    /// Number of bookings still on the board.
    pub fn pending_count(&self) -> usize {
        self.len()
    }

    /// Removes all bookings for this account, preserving the other bookings' order.
    pub fn cancel(&mut self, account: AccountId) -> bool {
        let before = self.bookings.len();
        self.bookings.retain(|b| b.account != account);
        before != self.bookings.len()
    }

    /// Returns the oldest booking, leaving it on the board.
    pub fn peek(&self) -> Option<&Booking> {
        self.bookings.first()
    }

    /// Removes the oldest booking.
    pub fn dispatch(&mut self) -> Option<Booking> {
        if self.bookings.is_empty() {
            None
        } else {
            Some(self.bookings.remove(0))
        }
    }
}

/// Format a label for the nightly batch.
fn batch_label(b: &Booking) -> String {
    format!("{}-{}", b.depot.0, b.account.0)
}

/// Formats one label for each booking in arrival order.
pub fn labels(board: &Board) -> Vec<String> {
    board.bookings.iter().map(batch_label).collect()
}

/// Formats the label for a single booking using the same format as the batch.
pub fn label(booking: &Booking) -> String {
    batch_label(booking)
}
