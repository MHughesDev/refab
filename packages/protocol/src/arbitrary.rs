//! Test-only proptest strategies for the leaf types (IDs, timestamps, secrets,
//! settings). Composite types derive `Arbitrary`.

use proptest::prelude::*;

use crate::commands::Settings;
use crate::ids::{
    AccountId, AgentId, DeviceId, DriverName, GcodeLine, JobId, KeyId, MessageId, PrinterId,
    Sha256Hex, TokenId, UserId,
};
use crate::secret::Secret;
use crate::time::Timestamp;

const ULID: &str = "[0-7][0-9A-HJKMNP-TV-Z]{25}";

macro_rules! arbitrary_from_regex {
    ($($ty:ty => $regex:expr;)*) => {$(
        impl Arbitrary for $ty {
            type Parameters = ();
            type Strategy = BoxedStrategy<Self>;
            fn arbitrary_with((): ()) -> Self::Strategy {
                proptest::string::string_regex(&$regex)
                    .expect("valid regex")
                    .prop_map(|s| <$ty>::parse(&s).expect("generated value is valid"))
                    .boxed()
            }
        }
    )*};
}

arbitrary_from_regex! {
    AccountId => format!("acc_{ULID}");
    UserId => format!("usr_{ULID}");
    DeviceId => format!("dev_{ULID}");
    PrinterId => format!("prn_{ULID}");
    JobId => format!("job_{ULID}");
    TokenId => format!("tok_{ULID}");
    AgentId => format!("agt_{ULID}");
    MessageId => format!("[a-z]{{3}}_{ULID}");
    Sha256Hex => "[0-9a-f]{64}";
    KeyId => "[A-Za-z0-9._-]{1,64}";
    DriverName => "[a-z0-9_]{1,32}";
    GcodeLine => "[^\r\n]{0,64}";
}

impl Arbitrary for Timestamp {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;
    fn arbitrary_with((): ()) -> Self::Strategy {
        (Timestamp::MIN.unix_seconds()..=Timestamp::MAX.unix_seconds())
            .prop_map(|s| Timestamp::from_unix_seconds(s).unwrap())
            .boxed()
    }
}

impl Arbitrary for Secret {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;
    fn arbitrary_with((): ()) -> Self::Strategy {
        any::<String>().prop_map(Secret::new).boxed()
    }
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    let leaf = prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::from),
        any::<i64>().prop_map(serde_json::Value::from),
        any::<f64>().prop_map(serde_json::Value::from),
        any::<String>().prop_map(serde_json::Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(serde_json::Value::from),
            proptest::collection::btree_map("[a-z_]{1,12}", inner, 0..4).prop_map(|m| {
                let mut value = serde_json::Value::Object(m.into_iter().collect());
                // Local-owned fields never survive; keep generated values valid.
                if let serde_json::Value::Object(map) = &mut value {
                    *map = Settings::new(std::mem::take(map)).as_map().clone();
                }
                value
            }),
        ]
    })
}

impl Arbitrary for Settings {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;
    fn arbitrary_with((): ()) -> Self::Strategy {
        proptest::collection::btree_map("[a-z_]{1,12}", json_value(), 0..6)
            .prop_map(|m| Settings::new(m.into_iter().collect()))
            .boxed()
    }
}
