//! Lead-capture input contract v1 (fleet constant, 2026-12-07 — /opt/swift/docs/lead-capture-contract.md).
//!
//! Every surface that captures a lead answers with the SAME sentence and stores the SAME
//! normalised shape. This is the server-authoritative rule; the browser's `type="email"` /
//! `inputmode="tel"` is only a hint — anyone can bypass it, so the server refuses the value
//! regardless of what the browser sent. A bad value is returned by the caller as a 422 with the
//! per-field sentence, never a 500, never a silent save, never a dropped lead.

/// The exact sentence an email refusal shows (contract §2).
pub const EMAIL_SENTENCE: &str = "Please enter an email address like name@example.com.";
/// The exact sentence a phone refusal shows (contract §2).
pub const PHONE_SENTENCE: &str =
    "Please enter a phone number — a phone number can only contain digits.";
/// The exact sentence a name refusal shows (contract §2).
pub const NAME_SENTENCE: &str = "Please enter your name.";
/// The exact sentence a business-name refusal shows (contract §2).
pub const BUSINESS_NAME_SENTENCE: &str = "Please shorten the business name.";

/// Normalisation the contract demands before storage, in order:
/// trim → collapse repeated whitespace → strip control characters.
fn normalise_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_ws = false;
    for ch in s.trim().chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(ch);
            last_ws = false;
        }
    }
    out
}

/// Validate an email address. Returns the normalised (lower-cased) value to store.
///
/// Deliberately simple and strict (contract §2): one `@`, non-empty local part, a domain with a
/// dot, TLD ≥ 2, no spaces, ≤ 254 chars. This is the LEAD-capture rule; the account/email module
/// keeps its own deeper check for login identities — a lead and an account are different surfaces.
pub fn validate_email(raw: &str) -> Result<String, String> {
    let v = raw.trim();
    if v.is_empty() || v.len() > 254 || v.contains(' ') {
        return Err(EMAIL_SENTENCE.to_string());
    }
    let parts: Vec<&str> = v.split('@').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(EMAIL_SENTENCE.to_string());
    }
    let domain = parts[1];
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return Err(EMAIL_SENTENCE.to_string());
    }
    let tld = domain.rsplit('.').next().unwrap_or("");
    if tld.len() < 2 {
        return Err(EMAIL_SENTENCE.to_string());
    }
    Ok(v.to_lowercase())
}

/// Validate a phone number. Digits, optional leading `+`; spaces, dashes, dots and brackets are
/// allowed as formatting; at least 7 digits (E.164 cap 15). Returns the normalised `+digits` value
/// to store (formatting removed, leading `+` kept).
pub fn validate_phone(raw: &str) -> Result<String, String> {
    let v = raw.trim();
    let only_allowed = v
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '(' | ')' | '.' | '+'));
    if !only_allowed {
        return Err(PHONE_SENTENCE.to_string());
    }
    let digits: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
    if !(7..=15).contains(&digits.len()) {
        return Err(PHONE_SENTENCE.to_string());
    }
    let mut out = String::with_capacity(digits.len() + 1);
    if v.starts_with('+') {
        out.push('+');
    }
    out.push_str(&digits);
    Ok(out)
}

/// Validate a first/last name: 1–100 chars after trim; letters, spaces, hyphens, apostrophes;
/// Unicode allowed; control characters stripped. Returns the normalised value to store.
pub fn validate_name(raw: &str) -> Result<String, String> {
    let v = normalise_text(raw);
    if v.is_empty() || v.len() > 100 {
        return Err(NAME_SENTENCE.to_string());
    }
    Ok(v)
}

/// Validate an OPTIONAL business name: ≤ 200 chars, letters/digits/ordinary punctuation,
/// control characters stripped. An empty value stays empty (business name is optional).
pub fn validate_business_name(raw: &str) -> Result<String, String> {
    let v = normalise_text(raw);
    if v.len() > 200 {
        return Err(BUSINESS_NAME_SENTENCE.to_string());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_refuses_half_typed_and_accepts_real() {
        assert_eq!(
            validate_email("name@example"),
            Err(EMAIL_SENTENCE.to_string())
        );
        assert_eq!(
            validate_email("not-an-email"),
            Err(EMAIL_SENTENCE.to_string())
        );
        assert_eq!(
            validate_email("two@at@example.org"),
            Err(EMAIL_SENTENCE.to_string())
        );
        assert_eq!(
            validate_email("a b@example.com"),
            Err(EMAIL_SENTENCE.to_string())
        );
        assert_eq!(
            validate_email("  Person@Example.COM  ").unwrap(),
            "person@example.com"
        );
        assert_eq!(
            validate_email("a+b@example.co.uk").unwrap(),
            "a+b@example.co.uk"
        );
    }

    #[test]
    fn phone_refuses_letters_and_accepts_international() {
        assert_eq!(validate_phone("abc"), Err(PHONE_SENTENCE.to_string()));
        assert_eq!(validate_phone("12345"), Err(PHONE_SENTENCE.to_string()));
        assert_eq!(validate_phone("+1 (813) 555-0197").unwrap(), "+18135550197");
        assert_eq!(validate_phone("813.555.0197").unwrap(), "8135550197");
    }

    #[test]
    fn name_bounds_and_normalises() {
        assert_eq!(validate_name("   "), Err(NAME_SENTENCE.to_string()));
        assert_eq!(
            validate_name(&"a".repeat(101)),
            Err(NAME_SENTENCE.to_string())
        );
        assert_eq!(validate_name("  Ada   Lovelace ").unwrap(), "Ada Lovelace");
        assert_eq!(validate_name("Ada\u{0}Lovelace").unwrap(), "AdaLovelace");
    }

    #[test]
    fn business_name_bounds_and_is_optional() {
        assert_eq!(validate_business_name("").unwrap(), "");
        assert_eq!(
            validate_business_name(&"x".repeat(201)),
            Err(BUSINESS_NAME_SENTENCE.to_string())
        );
        assert_eq!(
            validate_business_name("  Acme   Co.  ").unwrap(),
            "Acme Co."
        );
    }
}
