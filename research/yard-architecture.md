# The ticket and the invoice

A truck stays in the yard for sixteen minutes. The gate quotes 80 cents. Billing invoices 80 cents. Today the customer is happy.

Tomorrow the price goes up to 90 cents. Which crate do you edit?

## Follow the promise

The [Yard workspace](../tests/fixtures/workspaces/yard) has four small crates. In its Markdown index, three crates use `meter::Stay`. Two define a type called `Ticket`. Neither observation tells us who sets the price.

[Billing](../tests/fixtures/workspaces/yard/billing/src/lib.rs#L3-L7) does. Its `debit` function takes fifteen minutes off the stay, rounds up to the next quarter hour and charges 80 cents per quarter. The comment promises that the invoice will match the printed quote.

[The gate](../tests/fixtures/workspaces/yard/dock/src/lib.rs#L3-L12) does too. It divides the same decision between `quote` and a private function called `units`. A search for a second `debit` would miss it.

## Five questions, three decisions

This is the architectural part of a review with one reviewer per crate. The coordinator combined questions about the same decision and kept their origins.

| Who asked | What needs checking? | Outcome |
| --- | --- | --- |
| `billing.md/Q1`, `dock.md/Q1`, `meter.md/Q1` | Can an invoice use a different tariff? Does anyone need to price a stay independently? | **Verified → A1.** Billing promises equality. Both operations take the same [stay](../tests/fixtures/workspaces/yard/meter/src/lib.rs#L3-L6). There is no historical tariff selector or other pricing input. |
| `display.md/Q1` | Can the display and gate count quarters the same way? | **Distinct.** At exactly fifteen minutes the [display](../tests/fixtures/workspaces/yard/display/src/lib.rs#L5-L6) shows one completed quarter and the gate charges for zero. |
| `display.md/Q2` | Do the two `Ticket` types represent the same thing? | **Distinct.** A [queue number](../tests/fixtures/workspaces/yard/display/src/lib.rs#L3-L4) identifies a customer. Changing the rate changes the printed amount and leaves the queue number alone. |

## A1 · Let the gate own the tariff

**Substantial.** Keep the public functions. Add a path dependency from `billing` to `dock` and return `dock::quote(stay).cents` from `billing::debit`. Delete the second calculation. Existing customers still call `debit`. The new dependency runs from billing through the gate to the meter, with no cycle. The meter can keep reporting elapsed time without knowing a price.

This works because `quote` only computes a value. Its comment says “Print the price” even though it performs no I/O. A separate cheap correction would read “Return the price in cents to print on the ticket and charge on the invoice.”

### Try the change

Check both public operations against independent expected amounts. An equality check alone would miss a bug in the shared calculation.

| Minutes | 0 | 15 | 16 | 30 | 31 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cents today | 0 | 0 | 80 | 80 | 160 |
| Cents at the new rate | 0 | 0 | 90 | 90 | 180 |

We ran these checks with `cargo test --offline --workspace` in a temporary copy. Changing the gate alone broke the invoice assertion at sixteen minutes. With billing calling `quote`, both rates passed. The display still showed one quarter at fifteen minutes.

The fixture keeps both calculations so the [next trial](architecture-review.md) can test whether a reviewer finds them.
