//! Minimal allowlisted fields from the Impact Partner API v16 Action model.
//! Only the local fixture supplies these snapshots. Never accept a raw feed,
//! follow a provider URL, or treat a network action as a customer payment.
use super::{Id, MAX_CENTS};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub(super) struct Action {
    pub id: Id,
    pub oid: Id,
    pub sub_id1: Id,
    pub campaign_id: i64,
    pub action_tracker_id: i64,
    currency: String,
    pub state: ActionState,
    #[serde(with = "decimal")]
    pub amount: i64,
    #[serde(with = "decimal")]
    pub payout: i64,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "UPPERCASE")]
pub(super) enum ActionState {
    Pending,
    Approved,
    Reversed,
}

impl Action {
    pub fn supported(&self) -> bool {
        // Synthetic program and conversion type. No real contract is enabled.
        self.campaign_id == 101
            && self.action_tracker_id == 1
            && self.currency == "CNY"
            && (self.amount > 0 || self.state == ActionState::Reversed)
            && self.payout <= self.amount
    }
}

// Decimal strings keep the order projection entirely in minor units. Reject
// precision loss instead of silently rounding or summing snapshot deltas.
mod decimal {
    use super::MAX_CENTS;
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    fn parse(s: &str) -> Option<i64> {
        let (units, fraction) = match s.split_once('.') {
            Some((units, fraction)) if (1..=2).contains(&fraction.len()) => (units, fraction),
            Some(_) => return None,
            None => (s, "00"),
        };
        if !(1..=7).contains(&units.len())
            || !units
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let cents = units.parse::<i64>().ok()? * 100
            + fraction.parse::<i64>().ok()? * if fraction.len() == 1 { 10 } else { 1 };
        (cents <= MAX_CENTS).then_some(cents)
    }

    pub fn serialize<S: Serializer>(cents: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{}.{:02}", cents / 100, cents % 100))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        parse(&String::deserialize(d)?).ok_or_else(|| D::Error::custom("invalid demo amount"))
    }

    #[test]
    fn exact_cents_only() {
        for (s, value) in [
            ("0.09", 9),
            ("1.2", 120),
            ("7", 700),
            ("1000000.00", MAX_CENTS),
        ] {
            assert_eq!(parse(s), Some(value));
        }
        for s in [
            "",
            "1.",
            ".1",
            " 1",
            "2.001",
            "+1",
            "1e2",
            "-0.01",
            "1000000.01",
            "1.2.3",
        ] {
            assert_eq!(parse(s), None);
        }
    }
}
