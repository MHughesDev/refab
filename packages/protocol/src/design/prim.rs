//! The design document's building blocks: names, bounded numbers, strings
//! and lists, values (number, parameter reference or expression) and points.
//!
//! Each type refuses on deserialization exactly what its JSON Schema refuses,
//! so a value of the type is always inside the schema. Messages of the
//! validators never contain document text (`design-document.md`, "Checking
//! and refusal").

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// Deserializes an optional field that may be absent but never `null`
/// (every optional field of the design document). Use with
/// `#[serde(default, deserialize_with = "present")]`.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// A JSON number that is a whole number, as JSON Schema's `integer` sees it:
/// `2` and `2.0` are both the integer 2; `2.5` is not.
pub(crate) fn whole_number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    struct WholeVisitor;
    impl Visitor<'_> for WholeVisitor {
        type Value = i64;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an integer")
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<i64, E> {
            Ok(v)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<i64, E> {
            // Larger than any bound the document uses; saturate.
            Ok(i64::try_from(v).unwrap_or(i64::MAX))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<i64, E> {
            if v.is_finite() && v.fract() == 0.0 {
                // Saturating cast: far outside every bound either way.
                Ok(v as i64)
            } else {
                Err(E::invalid_type(de::Unexpected::Float(v), &self))
            }
        }
    }
    deserializer.deserialize_any(WholeVisitor)
}

/// A JSON number as `f64` (integers included), and nothing else.
fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    f64::deserialize(deserializer)
}

// ------------------------------------------------------------------ names

/// A name: what sketches, references, features and parameters are called
/// (`^[a-z][a-z0-9_]{0,31}$`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    /// The JSON Schema pattern.
    pub const PATTERN: &'static str = "^[a-z][a-z0-9_]{0,31}$";

    /// Parse and validate.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        let valid = (1..=32).contains(&b.len())
            && b[0].is_ascii_lowercase()
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_');
        valid.then(|| Self(s.to_owned()))
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({:?})", self.0)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for Name {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(deserializer)?;
        Self::parse(&s).ok_or_else(|| {
            de::Error::custom(
                "must be a name: a lower-case letter, then up to 31 lower-case letters, digits or _",
            )
        })
    }
}

impl JsonSchema for Name {
    fn schema_name() -> Cow<'static, str> {
        "DesignName".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A name in a design document: a lower-case letter, then up to 31 lower-case letters, digits or underscores.",
            "type": "string",
            "pattern": Self::PATTERN,
        })
    }
}

/// 1 to 20 names: a pattern's sources or a boolean's bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Names(pub List<Name, 1, 20>);

impl JsonSchema for Names {
    fn schema_name() -> Cow<'static, str> {
        "DesignNames".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = <List<Name, 1, 20>>::json_schema(generator);
        schema.insert("description".into(), "1 to 20 names.".into());
        schema
    }
}

// ---------------------------------------------------------- bounded types

/// A list of `MIN` to `MAX` items.
#[derive(Clone, PartialEq)]
pub struct List<T, const MIN: usize, const MAX: usize>(Vec<T>);

impl<T, const MIN: usize, const MAX: usize> List<T, MIN, MAX> {
    /// From a vector; `None` if its length is outside `MIN..=MAX`.
    pub fn new(items: Vec<T>) -> Option<Self> {
        (MIN..=MAX).contains(&items.len()).then_some(Self(items))
    }

    /// The items.
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    /// The items, by value.
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

impl<T, const MIN: usize, const MAX: usize> std::ops::Deref for List<T, MIN, MAX> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: fmt::Debug, const MIN: usize, const MAX: usize> fmt::Debug for List<T, MIN, MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: Serialize, const MIN: usize, const MAX: usize> Serialize for List<T, MIN, MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>, const MIN: usize, const MAX: usize> Deserialize<'de>
    for List<T, MIN, MAX>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<T>::deserialize(deserializer)?;
        Self::new(items).ok_or_else(|| de::Error::custom(format!("must have {MIN} to {MAX} items")))
    }
}

impl<T: JsonSchema, const MIN: usize, const MAX: usize> JsonSchema for List<T, MIN, MAX> {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        format!("List_{}_{MIN}_{MAX}", T::schema_name()).into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = json_schema!({
            "type": "array",
            "items": generator.subschema_for::<T>(),
            "maxItems": MAX,
        });
        if MIN > 0 {
            schema.insert("minItems".into(), MIN.into());
        }
        schema
    }
}

/// A string of `MIN` to `MAX` characters (Unicode code points, as JSON
/// Schema counts them).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Text<const MIN: usize, const MAX: usize>(String);

impl<const MIN: usize, const MAX: usize> Text<MIN, MAX> {
    /// From a string; `None` if its length is outside `MIN..=MAX`.
    pub fn new(s: impl Into<String>) -> Option<Self> {
        let s = s.into();
        (MIN..=MAX).contains(&s.chars().count()).then_some(Self(s))
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<const MIN: usize, const MAX: usize> fmt::Debug for Text<MIN, MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<const MIN: usize, const MAX: usize> Serialize for Text<MIN, MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de, const MIN: usize, const MAX: usize> Deserialize<'de> for Text<MIN, MAX> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::new(s)
            .ok_or_else(|| de::Error::custom(format!("must be {MIN} to {MAX} characters long")))
    }
}

impl<const MIN: usize, const MAX: usize> JsonSchema for Text<MIN, MAX> {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        format!("Text_{MIN}_{MAX}").into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let mut schema = json_schema!({ "type": "string", "maxLength": MAX });
        if MIN > 0 {
            schema.insert("minLength".into(), MIN.into());
        }
        schema
    }
}

/// A whole number from `MIN` to `MAX`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Int<const MIN: i64, const MAX: i64>(i64);

impl<const MIN: i64, const MAX: i64> Int<MIN, MAX> {
    /// From an integer; `None` outside `MIN..=MAX`.
    pub fn new(v: i64) -> Option<Self> {
        (MIN..=MAX).contains(&v).then_some(Self(v))
    }

    /// The number.
    pub fn get(self) -> i64 {
        self.0
    }
}

impl<const MIN: i64, const MAX: i64> fmt::Debug for Int<MIN, MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<const MIN: i64, const MAX: i64> Serialize for Int<MIN, MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.0)
    }
}

impl<'de, const MIN: i64, const MAX: i64> Deserialize<'de> for Int<MIN, MAX> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = whole_number(deserializer)?;
        Self::new(v).ok_or_else(|| de::Error::custom(format!("must be from {MIN} to {MAX}")))
    }
}

impl<const MIN: i64, const MAX: i64> JsonSchema for Int<MIN, MAX> {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        format!("Int_{MIN}_{MAX}").into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "integer", "minimum": MIN, "maximum": MAX })
    }
}

// ----------------------------------------------------------------- values

/// A plain number from −10 000 to 10 000.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub struct Number(f64);

impl Number {
    /// The bound on either side.
    pub const LIMIT: f64 = 10_000.0;

    /// From a float; `None` if not finite or outside ±10 000.
    pub fn new(v: f64) -> Option<Self> {
        (v.is_finite() && (-Self::LIMIT..=Self::LIMIT).contains(&v)).then_some(Self(v))
    }

    /// The number.
    pub fn get(self) -> f64 {
        self.0
    }
}

impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Whole numbers stay whole (`5`, not `5.0`), as people write them.
        if self.0.fract() == 0.0 && self.0.abs() <= Self::LIMIT {
            serializer.serialize_i64(self.0 as i64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = number(deserializer)?;
        Self::new(v).ok_or_else(|| de::Error::custom("must be a number from -10000 to 10000"))
    }
}

impl JsonSchema for Number {
    fn schema_name() -> Cow<'static, str> {
        "DesignNumber".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A plain number from -10000 to 10000.",
            "type": "number",
            "minimum": -10000,
            "maximum": 10000,
        })
    }
}

/// A reference to a parameter: `{"param": "thickness"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignParamRef")]
pub struct ParamRef {
    /// The parameter's name.
    pub param: Name,
}

/// One of the four arithmetic operations of an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignOp")]
pub enum Op {
    /// a + b
    Add,
    /// a − b
    Sub,
    /// a × b
    Mul,
    /// a ÷ b (a zero divisor is refused when evaluated).
    Div,
}

/// An expression: one arithmetic operation on two values. A JSON tree,
/// never text: nothing is parsed or evaluated as code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignExpr")]
pub struct Expr {
    /// The operation.
    pub op: Op,
    /// Its two operands, in order.
    pub args: [Value; 2],
}

/// A value: a number, a parameter reference or an expression.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    /// A plain number.
    Number(Number),
    /// A parameter's value.
    Param(ParamRef),
    /// An arithmetic expression.
    Expr(Box<Expr>),
}

impl Value {
    /// A plain number; `None` outside ±10 000.
    pub fn number(v: f64) -> Option<Self> {
        Number::new(v).map(Value::Number)
    }
}

impl JsonSchema for Value {
    fn schema_name() -> Cow<'static, str> {
        "DesignValue".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A value: a number, a parameter reference or an expression.",
            "oneOf": [
                generator.subschema_for::<Number>(),
                generator.subschema_for::<ParamRef>(),
                generator.subschema_for::<Expr>(),
            ]
        })
    }
}

/// A pattern's count: 2 to 100, or a reference to a `count` parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Count {
    /// A fixed count.
    Fixed(Int<2, 100>),
    /// A `count` parameter.
    Param(ParamRef),
}

impl JsonSchema for Count {
    fn schema_name() -> Cow<'static, str> {
        "DesignCount".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A count from 2 to 100, or a reference to a count parameter.",
            "oneOf": [
                generator.subschema_for::<Int<2, 100>>(),
                generator.subschema_for::<ParamRef>(),
            ]
        })
    }
}

/// A 2D point `[u, v]` in a sketch plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Point2(pub [Value; 2]);

/// A 3D point `[x, y, z]`, in millimetres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Point3(pub [Value; 3]);

macro_rules! point_schema {
    ($ty:ty, $name:literal, $n:literal, $description:literal) => {
        impl JsonSchema for $ty {
            fn schema_name() -> Cow<'static, str> {
                $name.into()
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "description": $description,
                    "type": "array",
                    "minItems": $n,
                    "maxItems": $n,
                    "items": generator.subschema_for::<Value>(),
                })
            }
        }
    };
}

point_schema!(
    Point2,
    "DesignPoint2",
    2,
    "A 2D point [u, v] in a sketch plane."
);
point_schema!(
    Point3,
    "DesignPoint3",
    3,
    "A 3D point [x, y, z], in millimetres."
);
