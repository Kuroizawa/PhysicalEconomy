//! What a player typed after `/bank deposit` and `/bank withdraw`.

use crate::money::{self, ParseError};

pub const RESERVED: [&str; 2] = ["all", "hand"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deposit {
    All,
    Hand,
    Currency(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Withdraw {
    /// Worth this much, split into the fewest items.
    Amount(i64),
    /// This many items of one currency.
    Items { currency: String, count: u32 },
}

#[must_use]
pub fn deposit(text: &str) -> Deposit {
    match text.trim() {
        "all" => Deposit::All,
        "hand" => Deposit::Hand,
        other => Deposit::Currency(other.to_owned()),
    }
}

/// Reads `<amount>` or `<currency> [count]`.
///
/// # Errors
/// When neither form fits.
pub fn withdraw(text: &str, digits: u32) -> Result<Withdraw, ParseError> {
    let mut words = text.split_whitespace();
    let first = words.next().ok_or(ParseError::NotANumber)?;
    let second = words.next();
    if words.next().is_some() {
        return Err(ParseError::NotANumber);
    }
    if first.chars().any(|c| c.is_ascii_alphabetic()) {
        let count = second
            .map_or(Ok(1), str::parse)
            .map_err(|_| ParseError::NotANumber)?;
        if count == 0 {
            return Err(ParseError::NotANumber);
        }
        return Ok(Withdraw::Items {
            currency: first.to_owned(),
            count,
        });
    }
    if second.is_some() {
        return Err(ParseError::NotANumber);
    }
    match money::parse(first, digits)? {
        0 => Err(ParseError::NotANumber),
        amount => Ok(Withdraw::Amount(amount)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_withdraw_forms() {
        assert_eq!(withdraw("12.50", 2), Ok(Withdraw::Amount(1250)));
        assert_eq!(
            withdraw("note_100 3", 2),
            Ok(Withdraw::Items {
                currency: "note_100".into(),
                count: 3
            })
        );
        assert_eq!(
            withdraw("note", 2),
            Ok(Withdraw::Items {
                currency: "note".into(),
                count: 1
            })
        );
        for bad in [
            "", "0", "-5", "5 5", "note 0", "note -1", "note x", "note 1 1", "1,000",
        ] {
            assert_eq!(withdraw(bad, 2), Err(ParseError::NotANumber), "{bad}");
        }
    }
}
