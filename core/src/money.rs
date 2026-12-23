//! Decimal text to PVault minor units and back.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    NotANumber,
    TooPrecise,
    TooLarge,
}

/// What PVault reports about its currency.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unit {
    pub symbol: String,
    pub digits: u32,
}

/// Parses a non-negative amount. Digits beyond the currency's precision are an error, never
/// rounded. Commas are refused because `1,000` means different things to different players.
///
/// # Errors
/// When the text is not such an amount.
pub fn parse(text: &str, digits: u32) -> Result<i64, ParseError> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || (text.contains('.') && fraction.is_empty())
        || !whole
            .chars()
            .chain(fraction.chars())
            .all(|c| c.is_ascii_digit())
    {
        return Err(ParseError::NotANumber);
    }
    let digits = digits as usize;
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > digits {
        return Err(ParseError::TooPrecise);
    }
    format!("{whole}{fraction:0<digits$}")
        .parse()
        .map_err(|_| ParseError::TooLarge)
}

impl Unit {
    #[must_use]
    pub fn plain(&self, amount: i64) -> String {
        let digits = self.digits as usize;
        let sign = if amount < 0 { "-" } else { "" };
        let raw = format!("{:0>width$}", amount.unsigned_abs(), width = digits + 1);
        let (whole, fraction) = raw.split_at(raw.len() - digits);
        if digits == 0 {
            format!("{sign}{whole}")
        } else {
            format!("{sign}{whole}.{fraction}")
        }
    }

    #[must_use]
    pub fn format(&self, amount: i64) -> String {
        format!("{}{}", self.symbol, self.plain(amount))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_fraction_digits() {
        assert_eq!(parse("10", 2), Ok(1000));
        assert_eq!(parse("0.05", 2), Ok(5));
        assert_eq!(parse("1.500", 1), Ok(15));
        assert_eq!(parse("1.5", 0), Err(ParseError::TooPrecise));
        assert_eq!(parse("0.001", 2), Err(ParseError::TooPrecise));
    }

    #[test]
    fn refuses_anything_that_is_not_a_plain_amount() {
        for bad in ["", "-1", "1,000", "1e5", ".5", "5.", "NaN", "+1", "1.2.3"] {
            assert_eq!(parse(bad, 2), Err(ParseError::NotANumber), "{bad}");
        }
        assert_eq!(parse("92233720368547758.08", 2), Err(ParseError::TooLarge));
        assert_eq!(parse("92233720368547758.07", 2), Ok(i64::MAX));
    }

    #[test]
    fn formats_like_pvault() {
        let unit = Unit {
            symbol: "$".into(),
            digits: 2,
        };
        assert_eq!(unit.format(5), "$0.05");
        assert_eq!(unit.format(123_456), "$1234.56");
        assert_eq!(
            Unit {
                symbol: "₺".into(),
                digits: 0
            }
            .format(12),
            "₺12"
        );
    }
}
