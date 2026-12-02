//! Layers and the resolver (ADR-0010): install → location → bridge →
//! printer → job. Each layer stores only the keys it overrides; for each
//! field the latest layer that sets it wins, and an unset field inherits
//! (its `inherits` field, else its default).

use std::collections::BTreeMap;

use refab_protocol::PrinterId;
use serde_json::{Map, Value};

use crate::error::{Refusal, RefusalReason};
use crate::fields::{FIELDS, FieldSpec, field, set_path, view_default};
use crate::owner::{Owner, Scope, View};
use crate::views::{
    MAX_COMMAND_EXPIRY_S, ResolvedBridge, ResolvedInstall, ResolvedJob, ResolvedLocation,
    ResolvedPrinter, SettingsView,
};

/// One layer: the keys it overrides and their values. Every key is a field
/// settable in this layer's scope; `local` fields can never be in a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub(crate) scope: Scope,
    pub(crate) printer: Option<PrinterId>,
    pub(crate) values: BTreeMap<String, Value>,
}

impl Layer {
    /// An empty layer of a scope.
    pub fn new(scope: Scope) -> Self {
        Layer {
            scope,
            printer: None,
            values: BTreeMap::new(),
        }
    }

    /// An empty printer layer.
    pub fn for_printer(printer: PrinterId) -> Self {
        Layer {
            printer: Some(printer),
            ..Layer::new(Scope::Printer)
        }
    }

    /// A stored layer, as a flat map of key → value. Refuses unknown keys,
    /// `local` fields and keys not settable in this scope (so a job layer
    /// never holds a safety field). Value types are checked when a view is
    /// built.
    pub fn from_map(
        scope: Scope,
        printer: Option<PrinterId>,
        map: Map<String, Value>,
    ) -> Result<Self, Refusal> {
        for key in map.keys() {
            check_key(key, scope)?;
        }
        Ok(Layer {
            scope,
            printer,
            values: map.into_iter().collect(),
        })
    }

    /// The layer's scope.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The printer of a printer layer.
    pub fn printer(&self) -> Option<&PrinterId> {
        self.printer.as_ref()
    }

    /// The value this layer sets for a key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// The flat map this layer stores.
    pub fn to_map(&self) -> Map<String, Value> {
        self.values
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// Is `key` a field that a layer of `scope` may hold?
pub(crate) fn check_key(key: &str, scope: Scope) -> Result<&'static FieldSpec, Refusal> {
    let spec = field(key).ok_or_else(|| Refusal::new(key, RefusalReason::UnknownField))?;
    if spec.owner == Owner::Local {
        return Err(Refusal::new(key, RefusalReason::LocalOnly));
    }
    if !spec.settable_at(scope) {
        return Err(Refusal::new(key, RefusalReason::NotSettableHere { scope }));
    }
    Ok(spec)
}

/// The layers that apply to one object, in resolver order, each scope at
/// most once (e.g. install, location, bridge, printer, job for a job).
#[derive(Clone, Debug, PartialEq)]
pub struct LayerStack {
    layers: Vec<Layer>,
}

/// A layer stack out of order or with a scope twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackError;

impl std::fmt::Display for StackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("layers must be in the order install, location, bridge, printer, job, each at most once")
    }
}

impl std::error::Error for StackError {}

impl LayerStack {
    /// A stack; the layers must be in resolver order, each scope at most once.
    pub fn new(layers: Vec<Layer>) -> Result<Self, StackError> {
        if layers.windows(2).all(|w| w[0].scope < w[1].scope) {
            Ok(LayerStack { layers })
        } else {
            Err(StackError)
        }
    }

    /// The layers, in order.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The layer of a scope.
    pub fn layer(&self, scope: Scope) -> Option<&Layer> {
        self.layers.iter().find(|l| l.scope == scope)
    }

    /// The same stack with one layer replaced (same scope).
    pub(crate) fn with_layer(&self, layer: Layer) -> LayerStack {
        LayerStack {
            layers: self
                .layers
                .iter()
                .map(|l| {
                    if l.scope == layer.scope {
                        layer.clone()
                    } else {
                        l.clone()
                    }
                })
                .collect(),
        }
    }

    /// Resolve every field.
    pub fn resolve(&self) -> Resolved {
        Resolved {
            values: resolve_with(FIELDS, &self.layers),
        }
    }
}

/// The resolver over a field table: for each field, the value of the last
/// layer that may set it and does; else its `inherits` field's resolved
/// value; else its default. `local` fields (no scopes) never appear.
pub(crate) fn resolve_with(
    fields: &'static [FieldSpec],
    layers: &[Layer],
) -> BTreeMap<&'static str, Value> {
    fn own<'a>(spec: &FieldSpec, layers: &'a [Layer]) -> Option<&'a Value> {
        layers
            .iter()
            .rev()
            .filter(|l| spec.settable_at(l.scope))
            .find_map(|l| l.values.get(spec.key))
    }

    fn one(
        fields: &'static [FieldSpec],
        spec: &FieldSpec,
        layers: &[Layer],
        depth: usize,
    ) -> Value {
        if let Some(v) = own(spec, layers) {
            return v.clone();
        }
        if let Some(parent) = spec
            .inherits
            .and_then(|k| fields.iter().find(|f| f.key == k))
            && depth < fields.len()
        {
            return one(fields, parent, layers, depth + 1);
        }
        spec.default_value().clone()
    }

    fields
        .iter()
        .filter(|f| f.owner != Owner::Local)
        .map(|f| (f.key, one(fields, f, layers, 0)))
        .collect()
}

/// Every field's resolved value.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub(crate) values: BTreeMap<&'static str, Value>,
}

impl Resolved {
    /// The resolved value of a key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// The view's JSON object: its default with every resolved value placed
    /// at its path, and `command_expiry_s` clamped into 1–600 s (ADR-0016).
    pub fn view_json(&self, view: View) -> Value {
        let mut json = view_default(view).clone();
        for spec in FIELDS.iter().filter(|f| f.view == view) {
            if let Some(v) = self.values.get(spec.key) {
                set_path(&mut json, spec.path(), clamp(spec.key, v));
            }
        }
        json
    }

    /// Build and check a typed view. Errors list every broken rule.
    pub fn view<T: SettingsView>(&self) -> Result<T, Vec<Refusal>> {
        let value: T = parse_view(self.view_json(T::VIEW))?;
        let violations = value.violations();
        if violations.is_empty() {
            Ok(value)
        } else {
            Err(violations)
        }
    }

    /// The install view.
    pub fn install(&self) -> Result<ResolvedInstall, Vec<Refusal>> {
        self.view()
    }

    /// The location view.
    pub fn location(&self) -> Result<ResolvedLocation, Vec<Refusal>> {
        self.view()
    }

    /// The bridge view (the `bridge` object of `config.sync`).
    pub fn bridge(&self) -> Result<ResolvedBridge, Vec<Refusal>> {
        self.view()
    }

    /// The printer view (a printer's `settings` in `config.sync`).
    pub fn printer(&self) -> Result<ResolvedPrinter, Vec<Refusal>> {
        self.view()
    }

    /// The job view.
    pub fn job(&self) -> Result<ResolvedJob, Vec<Refusal>> {
        self.view()
    }

    /// The rules a change must not newly break, for every server view.
    /// `with_cap_rules` adds the cross-field cap rules.
    pub(crate) fn all_violations(&self, with_cap_rules: bool) -> Vec<Refusal> {
        fn of<T: SettingsView>(r: &Resolved, with_cap_rules: bool) -> Vec<Refusal> {
            match parse_view::<T>(r.view_json(T::VIEW)) {
                Ok(v) if with_cap_rules => v.change_violations(),
                Ok(v) => v.violations(),
                Err(e) => e,
            }
        }
        let mut out = of::<ResolvedInstall>(self, with_cap_rules);
        out.extend(of::<ResolvedLocation>(self, with_cap_rules));
        out.extend(of::<ResolvedBridge>(self, with_cap_rules));
        out.extend(of::<ResolvedPrinter>(self, with_cap_rules));
        out.extend(of::<ResolvedJob>(self, with_cap_rules));
        out
    }
}

fn clamp(key: &str, v: &Value) -> Value {
    match (key, v.as_i64()) {
        ("command_expiry_s", Some(n)) => Value::from(n.clamp(1, i64::from(MAX_COMMAND_EXPIRY_S))),
        _ => v.clone(),
    }
}

/// Deserialize a view, naming the view on a type error.
pub(crate) fn parse_view<T: SettingsView>(json: Value) -> Result<T, Vec<Refusal>> {
    serde_json::from_value(json).map_err(|e| {
        vec![Refusal::new(
            format!("{:?}", T::VIEW).to_lowercase(),
            RefusalReason::InvalidValue(e.to_string()),
        )]
    })
}

/// Check one written value against its field's type and range, on its own
/// (before any clamping): place it in the view's default, deserialize, and
/// keep the view's range violations for this key.
pub(crate) fn type_check(spec: &FieldSpec, value: &Value) -> Result<(), Refusal> {
    fn check<T: SettingsView>(spec: &FieldSpec, json: Value) -> Result<(), Refusal> {
        let view: T = serde_json::from_value(json)
            .map_err(|e| Refusal::new(spec.key, RefusalReason::InvalidValue(e.to_string())))?;
        let nested = format!("{}.", spec.key);
        match view.violations().into_iter().find(|v| {
            matches!(v.reason, RefusalReason::InvalidValue(_))
                && (v.key == spec.key || v.key.starts_with(&nested))
        }) {
            Some(v) => Err(Refusal::new(spec.key, v.reason)),
            None => Ok(()),
        }
    }

    let mut json = view_default(spec.view).clone();
    set_path(&mut json, spec.path(), value.clone());
    match spec.view {
        View::Install => check::<ResolvedInstall>(spec, json),
        View::Location => check::<ResolvedLocation>(spec, json),
        View::Bridge => check::<ResolvedBridge>(spec, json),
        View::Printer => check::<ResolvedPrinter>(spec, json),
        View::Job => check::<ResolvedJob>(spec, json),
        View::Local => Err(Refusal::new(spec.key, RefusalReason::LocalOnly)),
    }
}
