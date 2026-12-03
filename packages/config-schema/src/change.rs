//! Changing settings: the ownership rule, agent bounds, the auto-approve
//! acknowledgment and the cross-field rules (configuration spec, safety
//! policy "Approval modes", ADR-0010, ADR-0023).
//!
//! Pure: the caller passes the current layers, the actor and `now`, and
//! gets back the new layer to store (or the refusal). Nothing is written
//! unless every write in the change passes.

use std::collections::BTreeSet;

use refab_protocol::Timestamp;
use serde::Serialize;
use serde_json::Value;

use crate::error::{Refusal, RefusalReason};
use crate::fields::{FieldSpec, get_path};
use crate::layer::{LayerStack, Resolved, check_key, type_check};
use crate::owner::{Actor, AgentBounds, Owner, Scope};
use crate::values::{ApprovalMode, BedClearAck, MmRange};

/// Key of the approval mode.
pub const APPROVAL_MODE_KEY: &str = "approval_mode";
/// Key of the standing bed-clear acknowledgment.
pub const BED_CLEAR_ACK_KEY: &str = "auto_approve.bed_clear_ack";

/// One write in a change.
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    /// The field key.
    pub key: String,
    /// The new value; `None` removes the key from the layer (inherit).
    pub value: Option<Value>,
}

impl Write {
    /// Set a key to a value.
    pub fn set(key: impl Into<String>, value: impl Serialize) -> Self {
        Write {
            key: key.into(),
            value: Some(serde_json::to_value(value).expect("a settings value serializes")),
        }
    }

    /// Remove a key from the layer, so it inherits again.
    pub fn unset(key: impl Into<String>) -> Self {
        Write {
            key: key.into(),
            value: None,
        }
    }
}

/// An accepted change: the new layer to store and every write it made,
/// including the ones the rules added (turning auto-approve off clears the
/// acknowledgment). The caller records them with the actor and `now`.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The new layer.
    pub layer: crate::Layer,
    /// The writes applied, in order.
    pub writes: Vec<Write>,
}

/// Apply `writes` to the `target` layer of `stack` as `actor` at `now`.
///
/// Refused, with nothing changed, when any write:
/// - names an unknown field, a `local` field, or a field not settable in
///   `target` (a job never overrides a safety field);
/// - is to a field the actor may not write (an agent writing a user field
///   gets `settings_change_refused`);
/// - has the wrong type or range;
/// - is an agent's calibration value outside the user's range;
/// - turns auto-approve on without the acknowledgment by this user, for
///   this printer, at `now`;
/// - leaves a rule newly broken (a temperature cap above the printer's max,
///   an auto-approve limit above a cap).
pub fn apply_change(
    stack: &LayerStack,
    target: Scope,
    actor: &Actor,
    now: Timestamp,
    writes: &[Write],
) -> Result<Applied, Refusal> {
    let Some(current) = stack.layer(target) else {
        return Err(Refusal::new(
            format!("{target:?}").to_lowercase(),
            RefusalReason::InvalidValue("the stack has no layer of this scope".into()),
        ));
    };

    let mut seen = BTreeSet::new();
    let mut specs = Vec::with_capacity(writes.len());
    for w in writes {
        let spec = check_write(w, target, actor)?;
        if !seen.insert(w.key.as_str()) {
            return Err(Refusal::new(
                &w.key,
                RefusalReason::InvalidValue("written twice in one change".into()),
            ));
        }
        specs.push(spec);
    }

    let mut layer = current.clone();
    let mut applied = writes.to_vec();
    for w in writes {
        match &w.value {
            Some(v) => layer.values.insert(w.key.clone(), v.clone()),
            None => layer.values.remove(&w.key),
        };
    }

    let before = stack.resolve();
    if target == Scope::Printer {
        approval_rules(&before, &mut layer, &mut applied, stack, actor, now)?;
    }
    let after_stack = stack.with_layer(layer.clone());
    let after = after_stack.resolve();

    if let Actor::Agent(_) = actor {
        for (w, spec) in writes.iter().zip(&specs) {
            agent_bounds(w, spec, &before, &after)?;
        }
    }

    // Detected and system values are facts: they are range-checked, and the
    // effective caps take the lower value if they move under a user limit.
    let with_cap_rules = matches!(actor, Actor::User(_) | Actor::Agent(_));
    let old = before.all_violations(with_cap_rules);
    if let Some(v) = after
        .all_violations(with_cap_rules)
        .into_iter()
        .find(|v| !old.contains(v))
    {
        return Err(v);
    }

    Ok(Applied {
        layer,
        writes: applied,
    })
}

/// Field, scope, owner and type of one write.
fn check_write(w: &Write, target: Scope, actor: &Actor) -> Result<&'static FieldSpec, Refusal> {
    let spec = match check_key(&w.key, target) {
        // The owner rule is reported first: an agent asking for a user
        // field anywhere gets `settings_change_refused`.
        Err(r) if matches!(r.reason, RefusalReason::NotSettableHere { .. }) => {
            let spec = crate::fields::field(&w.key).expect("known field");
            owner_rule(spec, actor)?;
            return Err(r);
        }
        other => other?,
    };
    owner_rule(spec, actor)?;
    if let Some(v) = &w.value {
        type_check(spec, v)?;
    }
    Ok(spec)
}

fn owner_rule(spec: &FieldSpec, actor: &Actor) -> Result<(), Refusal> {
    // The class is the ceiling (ADR-0037): no agent writes a safety field,
    // whatever its owner says.
    let class_allows = !matches!(actor, Actor::Agent(_)) || spec.class == crate::Class::Setup;
    if class_allows && actor.may_write(spec.owner) {
        Ok(())
    } else {
        Err(Refusal::new(
            spec.key,
            RefusalReason::OwnerOnly {
                owner: spec.owner.name(),
                actor: actor.kind(),
            },
        ))
    }
}

fn mode_of(r: &Resolved) -> Option<ApprovalMode> {
    r.get(APPROVAL_MODE_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

/// Turning auto-approve on needs the acknowledgment, written in the same
/// change by this user, for this printer, at `now`; turning it off clears it.
fn approval_rules(
    before: &Resolved,
    layer: &mut crate::Layer,
    applied: &mut Vec<Write>,
    stack: &LayerStack,
    actor: &Actor,
    now: Timestamp,
) -> Result<(), Refusal> {
    let after = stack.with_layer(layer.clone()).resolve();
    let was_on = mode_of(before) == Some(ApprovalMode::AutoApprove);
    let is_on = mode_of(&after) == Some(ApprovalMode::AutoApprove);
    let ack_write = applied
        .iter()
        .find(|w| w.key == BED_CLEAR_ACK_KEY)
        .and_then(|w| w.value.clone())
        .filter(|v| !v.is_null());

    if !is_on {
        if ack_write.is_some() {
            return Err(Refusal::new(
                BED_CLEAR_ACK_KEY,
                RefusalReason::AckMismatch(
                    "the acknowledgment is given only when turning auto-approve on",
                ),
            ));
        }
        if layer
            .values
            .get(BED_CLEAR_ACK_KEY)
            .is_some_and(|v| !v.is_null())
        {
            layer.values.remove(BED_CLEAR_ACK_KEY);
            applied.retain(|w| w.key != BED_CLEAR_ACK_KEY);
            applied.push(Write::unset(BED_CLEAR_ACK_KEY));
        }
        return Ok(());
    }

    let Some(ack) = ack_write else {
        if !was_on {
            return Err(Refusal::new(BED_CLEAR_ACK_KEY, RefusalReason::AckRequired));
        }
        return Ok(());
    };
    let ack: BedClearAck = serde_json::from_value(ack).map_err(|e| {
        Refusal::new(
            BED_CLEAR_ACK_KEY,
            RefusalReason::InvalidValue(e.to_string()),
        )
    })?;
    let mismatch = |why| {
        Err(Refusal::new(
            BED_CLEAR_ACK_KEY,
            RefusalReason::AckMismatch(why),
        ))
    };
    match actor {
        Actor::User(user) if *user == ack.user => {}
        _ => return mismatch("the acknowledgment must name the user making the change"),
    }
    if layer.printer.as_ref() != Some(&ack.printer) {
        return mismatch("the acknowledgment must name this printer");
    }
    if ack.at != now {
        return mismatch("the acknowledgment must carry the time of the change");
    }
    Ok(())
}

/// An agent may change a `UserRange` field's numbers only within the range.
fn agent_bounds(
    w: &Write,
    spec: &FieldSpec,
    before: &Resolved,
    after: &Resolved,
) -> Result<(), Refusal> {
    let Owner::AgentBounded {
        bounds: AgentBounds::UserRange { range_key },
    } = spec.owner
    else {
        return Ok(());
    };
    let Some(new) = &w.value else {
        return Ok(());
    };
    let range: MmRange = after
        .get(range_key)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or_else(|| Refusal::new(range_key, RefusalReason::InvalidValue("no range".into())))?;
    let old = before.get(spec.key).cloned().unwrap_or(Value::Null);
    let mut out = Ok(());
    walk_numbers(new, &mut String::new(), &mut |path, n| {
        let unchanged = get_path(&old, path).and_then(Value::as_f64) == Some(n);
        if out.is_ok() && !unchanged && !range.contains(n) {
            out = Err(Refusal::new(
                spec.key,
                RefusalReason::OutsideAgentBounds {
                    min: range.min_mm,
                    max: range.max_mm,
                },
            ));
        }
    });
    out
}

/// Call `f(path, number)` for every number in `v` (object paths dotted).
fn walk_numbers(v: &Value, path: &mut String, f: &mut dyn FnMut(&str, f64)) {
    match v {
        Value::Number(n) => f(path, n.as_f64().unwrap_or(f64::NAN)),
        Value::Object(map) => {
            for (k, child) in map {
                let len = path.len();
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(k);
                walk_numbers(child, path, f);
                path.truncate(len);
            }
        }
        // Arrays never hold calibration numbers; treat them as changed.
        Value::Array(items) => items
            .iter()
            .for_each(|i| walk_numbers(i, &mut "\u{0}".to_owned(), f)),
        _ => {}
    }
}
