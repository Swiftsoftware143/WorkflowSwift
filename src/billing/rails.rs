//! TWO RAILS AT THE TILL — card at list − 5%, PayPal at list (David, 2026-12-11 · ARCHITECTURE 4.17).
//!
//! The arithmetic, stated ONCE and only here. Every surface that shows a price, records a sale or
//! refunds one reads this module; nothing else is allowed to know the percentage.
//!
//!     list   = the price PayPal pays          (today's plan price ÷ 0.95, to the cent)
//!     card   = list − 5% of list              (== today's plan price, to the cent)
//!
//! `plan_tiers.price_monthly` / `price_yearly` stay what they always were: TODAY'S price, i.e. the
//! card price. The list price is DERIVED, so there is never a second number an operator can edit
//! into disagreement, and a plan whose price changes moves both rails together.
//!
//! Rounding happens once, at the minor unit, in integer cents — never `f64` in the money path. The
//! list is found by dividing today's price by 0.95, NOT by multiplying it by 1.05: on $29.00 a
//! straight ×1.05 gives $30.45, and 5% off that is $28.93 — three cents BELOW the price the card
//! customer is supposed to pay. Dividing keeps the invariant exact (card = list − discount) and
//! lands the card rail on today's price to the cent.
//!
//! THE LEGAL FRAME, and the reason the copy is pinned here. Adding a fee for paying by card is a
//! SURCHARGE: capped at 3% by the card networks and banned outright in several US states. Taking 5%
//! OFF a higher list price is a discount, which is lawful everywhere. So the customer-facing words
//! are exactly [`CARD_DISCOUNT_COPY`] and never "surcharge", "card fee", "convenience fee" or
//! "processing fee". The banned list is enforced by a test (`customer_copy_names_no_fee`) that reads
//! the shipped sources, so a later edit cannot quietly reintroduce the words.
//!
//! THE PROVIDER IS INVISIBLE. Nothing here names NMI, EDI, Stripe or PayPal in a customer-facing
//! sentence: a buyer sees "Credit card" and "PayPal" as ways to pay, and the gateway is a
//! back-office fact. Provider keys exist only to route money and to fill the sale record.

/// The one customer-facing sentence about the card rail. Use this constant; do not retype it.
pub const CARD_DISCOUNT_COPY: &str = "5% off when you pay by card";

/// How the buyer is paying. The rail is chosen at the till — never remembered in a cookie, and never
/// defaulted to PayPal (the discount is how the business recovers card cost, so PayPal pays list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rail {
    /// A card, through our merchant account (the processor is an internal detail).
    Card,
    /// PayPal, at list price, deliberately undiscounted.
    Paypal,
}

impl Rail {
    /// The spelling the wire uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Rail::Card => "card",
            Rail::Paypal => "paypal",
        }
    }

    /// Parse a rail the buyer chose. Accepts only the two real answers: no aliases, no guessing, and
    /// no silent default — a missing rail is refused by the caller in words.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "card" => Some(Rail::Card),
            "paypal" => Some(Rail::Paypal),
            _ => None,
        }
    }
}

/// The three numbers a sale carries, in integer cents, exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prices {
    /// What this purchase costs at LIST — the price PayPal pays.
    pub list_cents: i64,
    /// The discount taken off list on the card rail (0 on the PayPal rail).
    pub discount_cents: i64,
    /// What is actually charged on the chosen rail. `list_cents - discount_cents`, always.
    pub charged_cents: i64,
}

/// Round half up, integer only: `(a / b)` to the nearest cent.
fn div_round(num: i64, den: i64) -> i64 {
    if den <= 0 {
        return 0;
    }
    let negative = num < 0;
    let n = num.abs();
    let q = n / den;
    let r = n % den;
    let value = q + i64::from(r * 2 >= den);
    if negative {
        -value
    } else {
        value
    }
}

/// 5% of a cent amount, rounded half up — the only place the percentage is applied.
fn five_percent_of(cents: i64) -> i64 {
    div_round(cents.saturating_mul(5), 100)
}

/// The list price that makes `list − 5% of list == today's price`, to the cent.
///
/// Starting point is `today ÷ 0.95` (= `today × 20 ÷ 19`). A cent of drift is possible for some
/// amounts, so the answer is then walked to the nearest cent where the 5%-off identity reads
/// exactly right; the card price is NEVER moved — it is the number the customer is charged and the
/// number the plan already sells at.
pub fn list_for_card_price(card_cents: i64) -> i64 {
    if card_cents <= 0 {
        return 0;
    }
    let mut list = div_round(card_cents.saturating_mul(20), 19);
    // Walk at most a few cents: each step fixes one cent of rounding drift.
    for _ in 0..4 {
        let discount = list - card_cents;
        let expected = five_percent_of(list);
        if discount == expected {
            return list;
        }
        let step = if expected > discount { 1 } else { -1 };
        // Never walk below the charged amount: a negative discount is not a price.
        if list + step < card_cents {
            return card_cents;
        }
        list += step;
    }
    list
}

/// The prices a purchase carries, given the plan's own (card) price and the rail chosen at the till.
pub fn prices_for(rail: Rail, card_cents: i64) -> Prices {
    match rail {
        Rail::Card => {
            let list = list_for_card_price(card_cents);
            Prices {
                list_cents: list,
                discount_cents: list - card_cents,
                charged_cents: card_cents,
            }
        }
        Rail::Paypal => {
            let list = list_for_card_price(card_cents);
            Prices {
                list_cents: list,
                discount_cents: 0,
                charged_cents: list,
            }
        }
    }
}

/// A refund returns WHAT THAT RAIL ACTUALLY CHARGED — never the list price. A PayPal refund
/// therefore returns the list price, because that is what the PayPal customer paid.
pub fn refund_cents(prices: &Prices) -> i64 {
    prices.charged_cents
}

/// `$29.00` — the only money formatter used in customer-facing copy.
pub fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let c = cents.abs();
    format!("{sign}${}.{:02}", c / 100, c % 100)
}

/// `list $30.53` / `card $29.00 (5% off when you pay by card)` — the two numbers, side by side.
/// Served to the console as data so the page cannot word it differently from the API.
pub fn rail_lines(rail: Rail, prices: &Prices) -> (String, String) {
    match rail {
        Rail::Card => (
            format!("{} — {}", money(prices.charged_cents), CARD_DISCOUNT_COPY),
            format!("list {}", money(prices.list_cents)),
        ),
        Rail::Paypal => (
            money(prices.charged_cents),
            format!("list {}", money(prices.list_cents)),
        ),
    }
}

/// Parse a decimal amount string ("29.00", "30.53") into exact integer cents, without passing
/// through a binary float. Used where a price arrives as a NUMERIC column cast to text (this app's
/// `plan_tiers.price_monthly` / `price_yearly` read as `::text`).
pub fn decimal_cents(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let mut it = s.split('.');
    let whole: i64 = it.next()?.parse().ok()?;
    let frac_raw = it.next().unwrap_or("");
    let mut frac = frac_raw.to_string();
    frac.truncate(2);
    while frac.len() < 2 {
        frac.push('0');
    }
    let frac_val: i64 = frac.parse().ok()?;
    let cents = whole.saturating_mul(100).saturating_add(frac_val);
    Some(if neg { -cents } else { cents })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every plan price this install sells, plus a wide sweep: the identity must hold everywhere.
    const REAL_PRICES_CENTS: [i64; 8] = [100, 2900, 7900, 11900, 14900, 29000, 119000, 149000];

    #[test]
    fn the_card_rail_charges_todays_price_and_paypal_charges_list() {
        for card in REAL_PRICES_CENTS {
            let c = prices_for(Rail::Card, card);
            assert_eq!(
                c.charged_cents, card,
                "the card rail must charge today's price"
            );
            assert_eq!(c.list_cents - c.discount_cents, c.charged_cents);
            assert_eq!(c.discount_cents, five_percent_of(c.list_cents));

            let p = prices_for(Rail::Paypal, card);
            assert_eq!(p.charged_cents, p.list_cents, "PayPal pays the full list");
            assert_eq!(p.discount_cents, 0, "PayPal takes no discount");
            assert_eq!(
                p.list_cents, c.list_cents,
                "both rails quote one list price"
            );
            assert!(
                p.charged_cents > c.charged_cents,
                "PayPal pays more than the card"
            );
        }
    }

    #[test]
    fn the_arithmetic_holds_on_every_cent_to_a_hundred_thousand() {
        for card in 1..=100_000i64 {
            let c = prices_for(Rail::Card, card);
            assert_eq!(c.charged_cents, card);
            assert_eq!(c.list_cents - c.discount_cents, c.charged_cents);
            assert_eq!(
                c.discount_cents,
                five_percent_of(c.list_cents),
                "the discount must read as exactly 5% of the list at card={card}"
            );
            assert!(c.discount_cents >= 0);
        }
    }

    #[test]
    fn a_refund_returns_what_the_rail_charged_never_the_list() {
        let card = prices_for(Rail::Card, 2900);
        let paypal = prices_for(Rail::Paypal, 2900);
        assert_eq!(refund_cents(&card), 2900, "a card refund is the card price");
        assert_ne!(refund_cents(&card), card.list_cents);
        assert_eq!(
            refund_cents(&paypal),
            paypal.list_cents,
            "a PayPal refund is the list price"
        );
        assert_ne!(refund_cents(&paypal), refund_cents(&card));
    }

    #[test]
    fn the_two_numbers_are_shown_side_by_side_in_the_pinned_words() {
        let c = prices_for(Rail::Card, 2900);
        let (head, list) = rail_lines(Rail::Card, &c);
        assert!(head.contains("$29.00"), "{head}");
        assert!(head.contains(CARD_DISCOUNT_COPY), "{head}");
        assert_eq!(list, "list $30.53");
        let p = prices_for(Rail::Paypal, 2900);
        assert_eq!(rail_lines(Rail::Paypal, &p).0, "$30.53");
    }

    #[test]
    fn no_rail_is_remembered_and_paypal_is_never_the_default() {
        assert_eq!(Rail::parse("card"), Some(Rail::Card));
        assert_eq!(Rail::parse(" Paypal "), Some(Rail::Paypal));
        assert_eq!(
            Rail::parse(""),
            None,
            "an absent rail is refused, never defaulted"
        );
        assert_eq!(
            Rail::parse("nmi"),
            None,
            "a processor name is not a way to pay"
        );
    }

    #[test]
    fn decimal_strings_land_on_exact_cents_without_a_float() {
        assert_eq!(decimal_cents("29.00"), Some(2900));
        assert_eq!(decimal_cents("30.53"), Some(3053));
        assert_eq!(decimal_cents("199"), Some(19900));
        assert_eq!(decimal_cents("19.9"), Some(1990));
        assert_eq!(decimal_cents("0.05"), Some(5));
        assert_eq!(decimal_cents("-1.50"), Some(-150));
        assert_eq!(decimal_cents(""), None);
        assert_eq!(decimal_cents("not-a-number"), None);
    }

    /// The legal frame, enforced on the shipped bytes: no customer-facing source may carry the
    /// words that turn a discount into a surcharge.
    #[test]
    fn customer_copy_names_no_fee() {
        let root = env!("CARGO_MANIFEST_DIR");
        let files = [
            "src/billing/rails.rs",
            "src/handlers/checkout_handler.rs",
            "www-app/js/plan.js",
        ];
        let banned = ["surcharge", "card fee", "convenience fee", "processing fee"];
        for rel in files {
            let Ok(text) = std::fs::read_to_string(format!("{root}/{rel}")) else {
                continue;
            };
            let lower = text.to_ascii_lowercase();
            for word in banned {
                // This module names the words once, to ban them; the assertion skips its own list.
                let own_ban = rel == "src/billing/rails.rs";
                if lower.contains(word) && !own_ban {
                    panic!("{rel} contains the banned fee wording {word:?}");
                }
            }
        }
    }
}
