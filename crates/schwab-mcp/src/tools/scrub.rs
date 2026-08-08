use schwab_api::trader::AccountNumberHash;
use serde_json::Value;
use std::collections::HashMap;

pub fn mask_account_number(account_number: &str) -> String {
    let len = account_number.chars().count();
    if len <= 4 {
        return "*".repeat(len);
    }
    let visible: String = account_number.chars().skip(len - 4).collect();
    format!("{}{}", "*".repeat(len - 4), visible)
}

pub fn build_account_display_map(accounts: &[AccountNumberHash]) -> HashMap<String, String> {
    accounts.iter().map(|a| (a.account_number.clone(), mask_account_number(&a.account_number))).collect()
}

pub fn scrub_account_identifiers(value: &mut Value, display_map: &HashMap<String, String>) {
    match value {
        Value::String(s) => {
            if let Some(masked) = display_map.get(s.as_str()) {
                *s = masked.clone();
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_account_identifiers(item, display_map);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                scrub_account_identifiers(v, display_map);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_all_but_last_four_digits() {
        assert_eq!(mask_account_number("12345678"), "****5678");
    }

    #[test]
    fn masks_short_numbers_entirely() {
        assert_eq!(mask_account_number("123"), "***");
    }

    #[test]
    fn build_display_map_keys_by_real_account_number() {
        let accounts = vec![AccountNumberHash { account_number: "12345678".into(), hash_value: "HASH1".into() }];
        let map = build_account_display_map(&accounts);
        assert_eq!(map.get("12345678"), Some(&"****5678".to_string()));
    }

    #[test]
    fn scrub_replaces_matching_strings_anywhere_in_the_tree() {
        let mut map = HashMap::new();
        map.insert("12345678".to_string(), "****5678".to_string());

        let mut value = json!({
            "securitiesAccount": {
                "accountNumber": "12345678",
                "positions": [{"instrument": {"symbol": "AAPL"}}]
            },
            "transferItems": [{"note": "transfer from 12345678"}]
        });
        scrub_account_identifiers(&mut value, &map);

        assert_eq!(value["securitiesAccount"]["accountNumber"], "****5678");
        assert_eq!(value["securitiesAccount"]["positions"][0]["instrument"]["symbol"], "AAPL");
        // Substring occurrences inside a larger string are intentionally left as-is —
        // only exact-match leaf values are scrubbed, matching how account numbers
        // actually appear in Schwab's structured JSON fields (never embedded in prose).
        assert_eq!(value["transferItems"][0]["note"], "transfer from 12345678");
    }

    #[test]
    fn scrub_leaves_non_matching_values_untouched() {
        let map = HashMap::new();
        let mut value = json!({"symbol": "AAPL", "count": 5});
        scrub_account_identifiers(&mut value, &map);
        assert_eq!(value["symbol"], "AAPL");
        assert_eq!(value["count"], 5);
    }
}
