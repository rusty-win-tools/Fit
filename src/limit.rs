#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Bytes,
    KiB,
    MB,
}

impl Unit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::KiB => "KiB",
            Self::MB => "MB",
        }
    }

    pub fn parse(self, value: &str) -> Result<u64, &'static str> {
        let value = value.trim();
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        if (whole.is_empty() && fraction.is_empty())
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            || (self == Self::Bytes && value.contains('.'))
        {
            return Err("Enter a positive number. Bytes must be whole.");
        }
        if fraction.len() > 10 {
            return Err("Use at most 10 decimal places.");
        }
        let factor = match self {
            Self::Bytes => 1,
            Self::KiB => 1024,
            Self::MB => 1_000_000,
        };
        let integer = if whole.is_empty() {
            0
        } else {
            whole.parse::<u64>().map_err(|_| "Size is too large.")?
        };
        // Decimal arithmetic: never round a fractional byte above the requested limit.
        let extra =
            fraction.parse::<u64>().unwrap_or(0) * factor / 10u64.pow(fraction.len() as u32);
        let bytes = integer
            .checked_mul(factor)
            .and_then(|n| n.checked_add(extra))
            .ok_or("Size is too large.")?;
        if bytes == 0 {
            return Err("Choose a limit of at least one byte.");
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::Unit::*;

    #[test]
    fn precise_decimal_targets_never_round_up() {
        assert_eq!(MB.parse("1.000001"), Ok(1_000_001));
        assert_eq!(MB.parse(".0000019"), Ok(1));
        assert_eq!(KiB.parse("0.0009765625"), Ok(1));
        assert_eq!(KiB.parse("1.1"), Ok(1126));
        assert_eq!(Bytes.parse("9007199254740993"), Ok(9_007_199_254_740_993));
        assert!(Bytes.parse("1.1").is_err());
        for value in ["0", "-", "1e2", "1.0.0", "18446744073709551615", ".0000009"] {
            assert!(MB.parse(value).is_err());
        }
    }
}
