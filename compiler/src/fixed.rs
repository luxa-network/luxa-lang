//! Aritmetica a virgola fissa condivisa dai due generatori.
//!
//! `fixed` e `confidence` sono interi scalati di 10^18 su ENTRAMBI i target:
//! lo stesso contratto LX deve dare gli stessi numeri su CosmWasm e su EVM.

pub const DECIMALS: usize = 18;

/// "1.618033988749894848" -> "1618033988749894848" (18 decimali, senza zeri iniziali).
/// "99.5" -> "99500000000000000000".
pub fn literal_to_raw(literal: &str) -> String {
    let clean = literal.replace('_', "");
    let (int_part, frac_part) = clean.split_once('.').unwrap_or((clean.as_str(), ""));
    let mut frac: String = frac_part.chars().take(DECIMALS).collect();
    while frac.len() < DECIMALS {
        frac.push('0');
    }
    let raw = format!("{int_part}{frac}");
    let trimmed = raw.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Il tipo LX e' a virgola fissa?
pub fn is_fixed_type_name(name: &str) -> bool {
    name == "fixed" || name == "confidence"
}

#[cfg(test)]
mod tests {
    use super::literal_to_raw;

    #[test]
    fn scales_to_18_decimals() {
        assert_eq!(literal_to_raw("1.618033988749894848"), "1618033988749894848");
        assert_eq!(literal_to_raw("99.5"), "99500000000000000000");
        assert_eq!(literal_to_raw("0.5"), "500000000000000000");
        assert_eq!(literal_to_raw("0"), "0");
        assert_eq!(literal_to_raw("2"), "2000000000000000000");
    }
}
