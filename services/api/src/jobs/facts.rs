//! The inputs of a policy decision (safety policy, "Server policy (layer
//! 1)"): who asks, the printer's resolved settings, its last reported state
//! and local opt-in, and the install (kill switch, local time). Gathered
//! here, decided by `refab-policy`; nothing here decides.

use std::sync::Arc;

use refab_config::{
    Layer, LayerStack, LocalPrinterSettings, ResolvedInstall, ResolvedPrinter, Scope,
};
use refab_policy::{Actor, InstallFacts, Via};
use refab_protocol::events::PrinterState;
use refab_protocol::{DeviceId, PrinterId, Timestamp, UserId};
use serde_json::{Map, Value};

use crate::db::Tx;
use crate::error::ServiceError;
use crate::grants;
use crate::listen::conns::Connections;
use crate::pairing::Phones;
use crate::principal::{Person, PersonVia, Principal};
use crate::state::AppState;

/// A printer of this install as the server knows it now.
#[derive(Clone, Debug)]
pub(crate) struct PrinterCtx {
    pub printer_id: PrinterId,
    pub device_id: DeviceId,
    pub name: String,
    pub settings: ResolvedPrinter,
    pub local: LocalPrinterSettings,
    pub state: PrinterState,
}

async fn layer_map(tx: &mut Tx, scope: &str, id: &str) -> Result<Map<String, Value>, ServiceError> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT settings FROM settings_layers WHERE scope = ? AND scope_id = ?")
            .bind(scope)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(match row.and_then(|(s,)| serde_json::from_str(&s).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    })
}

fn layer(
    scope: Scope,
    printer: Option<PrinterId>,
    map: Map<String, Value>,
) -> Result<Layer, ServiceError> {
    Layer::from_map(scope, printer, map)
        .map_err(|r| ServiceError::Internal(format!("a stored settings layer is invalid: {r}")))
}

/// The install layer alone.
pub(crate) async fn install_stack(tx: &mut Tx) -> Result<LayerStack, ServiceError> {
    let install = layer(
        Scope::Install,
        None,
        layer_map(tx, "install", "install").await?,
    )?;
    LayerStack::new(vec![install]).map_err(ServiceError::internal)
}

/// A printer's settings stack: install, its bridge, the printer.
pub(crate) async fn printer_stack(
    tx: &mut Tx,
    printer: &PrinterId,
    device: &DeviceId,
) -> Result<LayerStack, ServiceError> {
    let install = layer(
        Scope::Install,
        None,
        layer_map(tx, "install", "install").await?,
    )?;
    let bridge = layer(
        Scope::Bridge,
        None,
        layer_map(tx, "bridge", device.as_str()).await?,
    )?;
    let p = layer(
        Scope::Printer,
        Some(printer.clone()),
        layer_map(tx, "printer", printer.as_str()).await?,
    )?;
    LayerStack::new(vec![install, bridge, p]).map_err(ServiceError::internal)
}

/// The install's resolved settings.
pub(crate) async fn install_settings(tx: &mut Tx) -> Result<ResolvedInstall, ServiceError> {
    install_stack(tx)
        .await?
        .resolve()
        .install()
        .map_err(|v| ServiceError::Internal(format!("install settings break {} rule(s)", v.len())))
}

/// A printer of this install, or `None` if it does not exist (or was
/// removed). Its settings must resolve: a printer whose settings break a
/// rule is refused every physical action by the caller.
pub(crate) async fn printer_ctx(
    tx: &mut Tx,
    printer: &PrinterId,
) -> Result<Option<PrinterCtx>, ServiceError> {
    let row: Option<(String, String, Option<String>, Option<String>)> = sqlx::query_as(concat!(
        "SELECT p.device_id, ",
        crate::fleet::display_name_sql!(),
        ", s.state, s.local_settings
         FROM printers p LEFT JOIN printer_shadow s ON s.printer_id = p.printer_id
         WHERE p.printer_id = ? AND p.removed_at IS NULL",
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    let Some((device, name, state, local)) = row else {
        return Ok(None);
    };
    let device_id = DeviceId::parse(&device).map_err(ServiceError::internal)?;
    let settings = printer_stack(tx, printer, &device_id)
        .await?
        .resolve()
        .printer()
        .map_err(|v| ServiceError::Conflict {
            code: "printer_settings_invalid",
            message: format!(
                "the printer's settings break {} rule(s); fix them in the app or the tray",
                v.len()
            ),
        })?;
    let state = state
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(PrinterState::Offline);
    let local = local
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(Some(PrinterCtx {
        printer_id: printer.clone(),
        device_id,
        name,
        settings,
        local,
        state,
    }))
}

/// The UTC offset of an IANA time zone at `now` (daylight saving included),
/// from the bundled time-zone database. An unknown or missing name is
/// `None`: the policy then refuses starts inside a schedule or quiet hours,
/// and allowed hours cannot hold (the safe direction).
pub(crate) fn utc_offset_s(tz: Option<&str>, now: Timestamp) -> Option<i32> {
    let tz = jiff::tz::TimeZone::get(tz?).ok()?;
    let at = jiff::Timestamp::from_second(now.unix_seconds()).ok()?;
    Some(tz.to_offset(at).seconds())
}

/// The install facts at `now`: the kill switch as given, the default
/// access level (Full; [`install_facts`] reads the stored one), and the UTC
/// offset of the install's time zone `tz` at `now`, worked out here so the
/// policy keeps receiving a plain offset (ADR-0049).
pub(crate) fn install_facts_at(
    kill_switch: bool,
    tz: Option<&str>,
    now: Timestamp,
) -> InstallFacts {
    InstallFacts {
        kill_switch,
        agent_access: refab_config::AgentAccess::default(),
        utc_offset_s: utc_offset_s(tz, now),
    }
}

/// The install facts at `now`.
pub(crate) async fn install_facts(
    tx: &mut Tx,
    now: Timestamp,
) -> Result<InstallFacts, ServiceError> {
    let settings = install_settings(tx).await?;
    let mut facts = install_facts_at(
        crate::kill_switch::engaged(tx).await?,
        settings.time_zone.as_deref(),
        now,
    );
    // The install's one access level decides every agent's scopes (ADR-0059).
    facts.agent_access = crate::grants::access(tx).await?;
    Ok(facts)
}

/// A paired phone's person ID, or `None` if it is not paired (removed).
pub(crate) async fn phone_user(
    app: &AppState,
    phone_id: &str,
) -> Result<Option<UserId>, ServiceError> {
    let phones = Phones::new(
        app.secrets.clone(),
        app.clock.clone(),
        Arc::new(Connections::default()),
    );
    let list = phones
        .list()
        .await
        .map_err(|e| ServiceError::Unavailable(e.to_string()))?;
    Ok(list
        .into_iter()
        .find(|p| p.phone_id == phone_id)
        .and_then(|p| UserId::parse(&p.user_id).ok()))
}

/// Can the person with this `usr_…` ID still act: the tray's person, or a
/// phone that is still paired? A removed phone's ID is no longer in the
/// list, so an approval it gave is withdrawn (safety policy, "A removed
/// phone's approval").
pub(crate) async fn person_still_paired(
    app: &AppState,
    user: &UserId,
) -> Result<bool, ServiceError> {
    if *user == app.install.person_id {
        return Ok(true);
    }
    let phones = Phones::new(
        app.secrets.clone(),
        app.clock.clone(),
        Arc::new(Connections::default()),
    );
    let list = phones
        .list()
        .await
        .map_err(|e| ServiceError::Unavailable(e.to_string()))?;
    Ok(list.iter().any(|p| p.user_id == user.as_str()))
}

/// The policy's actor for a person: the tray (the install's fixed person
/// ID) or a paired phone (its own person ID; removed if it is no longer
/// paired).
pub(crate) async fn person_actor(app: &AppState, person: &Person) -> Result<Actor, ServiceError> {
    Ok(match person.via() {
        PersonVia::Tray => Actor::tray(app.install.person_id.clone()),
        PersonVia::Phone(id) => match phone_user(app, id).await? {
            Some(user) => Actor::phone(user),
            None => Actor::Person {
                user: app.install.person_id.clone(),
                via: Via::Phone { removed: true },
            },
        },
    })
}

/// The policy's actor for a principal. An agent's grant is loaded afresh,
/// so a revoked or suspended grant counts at once.
pub(crate) async fn actor(app: &AppState, who: &Principal) -> Result<Actor, ServiceError> {
    match who {
        Principal::Person(p) => person_actor(app, p).await,
        Principal::Agent(a) => {
            let mut tx = app.db.read().await?;
            let grant = grants::get(&mut tx, a.agent_id()).await?;
            tx.rollback().await?;
            Ok(match grant {
                Some(g) => Actor::Agent(g.grant),
                None => Actor::Unauthenticated,
            })
        }
    }
}

/// The policy's actor for whoever asked to print a job, as they stand now:
/// an agent's grant is loaded afresh (a suspended or revoked grant counts at
/// once); a phone that is no longer paired is removed.
pub(crate) async fn requester(
    app: &AppState,
    job: &super::store::JobRow,
) -> Result<Actor, ServiceError> {
    let (Some(kind), Some(id)) = (
        job.requested_by_kind.as_deref(),
        job.requested_by_id.as_deref(),
    ) else {
        return Ok(Actor::Unauthenticated);
    };
    match kind {
        "agent" => {
            let Ok(agent) = refab_protocol::AgentId::parse(id) else {
                return Ok(Actor::Unauthenticated);
            };
            let mut tx = app.db.read().await?;
            let grant = grants::get(&mut tx, &agent).await?;
            tx.rollback().await?;
            Ok(grant.map_or(Actor::Unauthenticated, |g| Actor::Agent(g.grant)))
        }
        "person" => {
            let via = match id.strip_prefix("phone:") {
                Some(phone) => PersonVia::Phone(phone.to_owned()),
                None => PersonVia::Tray,
            };
            person_actor(app, &Person::new(via, app.install.person_id.clone())).await
        }
        _ => Ok(Actor::Unauthenticated),
    }
}

/// A name for people of whoever asked: an agent grant's name, or "Tray" /
/// "Phone" for a person.
pub(crate) async fn requester_name(
    tx: &mut Tx,
    kind: &str,
    id: Option<&str>,
) -> Result<String, ServiceError> {
    Ok(match (kind, id) {
        ("agent", Some(id)) => match refab_protocol::AgentId::parse(id) {
            Ok(agent) => grants::get(tx, &agent)
                .await?
                .map_or_else(|| id.to_owned(), |g| g.grant.name),
            Err(_) => id.to_owned(),
        },
        ("person", Some(id)) if id.starts_with("phone:") => "Phone".into(),
        ("person", _) => "Tray".into(),
        _ => "Refab".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_offsets_from_the_bundled_database() {
        let winter: Timestamp = "2026-01-15T12:00:00Z".parse().unwrap();
        let summer: Timestamp = "2026-07-15T12:00:00Z".parse().unwrap();
        assert_eq!(utc_offset_s(Some("UTC"), winter), Some(0));
        assert_eq!(utc_offset_s(Some("Etc/GMT+5"), winter), Some(-5 * 3600));
        assert_eq!(utc_offset_s(Some("Etc/GMT-2"), winter), Some(2 * 3600));
        // Daylight saving follows the date asked about.
        assert_eq!(utc_offset_s(Some("Europe/Berlin"), winter), Some(3600));
        assert_eq!(utc_offset_s(Some("Europe/Berlin"), summer), Some(2 * 3600));
        assert_eq!(
            utc_offset_s(Some("America/New_York"), winter),
            Some(-5 * 3600)
        );
        assert_eq!(
            utc_offset_s(Some("America/New_York"), summer),
            Some(-4 * 3600)
        );
        assert_eq!(utc_offset_s(Some("Asia/Kolkata"), summer), Some(19800));
        // Unknown names stay unknown (the safe direction).
        assert_eq!(utc_offset_s(Some("Mars/Olympus_Mons"), winter), None);
        assert_eq!(utc_offset_s(Some("Etc/GMT+99"), winter), None);
        assert_eq!(utc_offset_s(Some(""), winter), None);
        assert_eq!(utc_offset_s(None, winter), None);
    }

    // From the install's zone name to the policy's decision, through the
    // same conversion the server uses: auto-approve's allowed hours and a
    // printer's schedule are read in the install's local time.
    mod policy_in_a_zone {
        use refab_config::{
            AgentGrant, ApprovalMode, BedClearAck, BuildVolume, ClockTime, LoadedMaterial,
            LocalPrinterSettings, ResolvedPrinter, TimeWindow,
        };
        use refab_policy::{
            Action, Actor, Decision, JobFacts, PrinterFacts, PrinterRef, Request, StartRequest,
        };
        use refab_protocol::events::PrinterState;
        use refab_protocol::{AgentId, JobId, PrinterId, Timestamp, UserId};

        use super::super::install_facts_at;

        fn hm(h: u16, m: u16) -> ClockTime {
            ClockTime::new(h, m).unwrap()
        }

        fn window(start: ClockTime, end: ClockTime) -> TimeWindow {
            TimeWindow { start, end }
        }

        fn at(s: &str) -> Timestamp {
            s.parse().unwrap()
        }

        fn printer_id() -> PrinterId {
            PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T0001").unwrap()
        }

        fn person_id() -> UserId {
            UserId::parse("usr_01JD7X8K3M5N6P7Q8R9S0T0001").unwrap()
        }

        fn grant() -> AgentGrant {
            AgentGrant::refab_assistant(AgentId::parse("agt_01JD7X8K3M5N6P7Q8R9S0T0003").unwrap())
        }

        /// An Ender 3 in `auto_approve` for the Assistant: PLA, 250/70 °C,
        /// 8 h, inside `hours`; acknowledged and (below) ticked on the PC.
        fn auto_printer(hours: TimeWindow) -> ResolvedPrinter {
            let mut p = ResolvedPrinter::default();
            p.identity.name = Some("Ender 3".into());
            p.machine.build_volume_mm = Some(BuildVolume {
                x: 220.0,
                y: 220.0,
                z: 250.0,
            });
            p.machine.nozzle_diameter_mm = Some(0.4);
            p.machine.max_nozzle_c = Some(260);
            p.machine.max_bed_c = Some(110);
            p.materials_loaded = vec![LoadedMaterial {
                slot: 0,
                material: "PLA".into(),
                color: None,
                brand: None,
                remaining_g: None,
            }];
            p.approval_mode = ApprovalMode::AutoApprove;
            let a = &mut p.auto_approve;
            a.allowed_agents = vec![grant().agent_id];
            a.materials = vec!["PLA".into()];
            a.max_nozzle_c = Some(250);
            a.max_bed_c = Some(70);
            a.max_duration_s = Some(8 * 3600);
            a.allowed_hours = Some(hours);
            a.bed_clear_ack = Some(BedClearAck {
                user: person_id(),
                printer: printer_id(),
                at: at("2026-01-01T09:00:00Z"),
            });
            p
        }

        fn start() -> Action {
            Action::Start(StartRequest {
                job: JobFacts {
                    job_id: JobId::parse("job_01JD7X8K3M5N6P7Q8R9S0T0001").unwrap(),
                    material: "PLA".into(),
                    nozzle_c: 210,
                    bed_c: 60,
                    duration_s: Some(2 * 3600),
                    extents_mm: Some(BuildVolume {
                        x: 100.0,
                        y: 100.0,
                        z: 50.0,
                    }),
                    nozzle_diameter_mm: Some(0.4),
                },
                human_approval: None,
            })
        }

        /// `actor` asks to start on `settings` at `now`, the install on `tz`
        /// (converted as the server does).
        fn decide_as(
            actor: &Actor,
            settings: &ResolvedPrinter,
            tz: Option<&str>,
            now: &str,
        ) -> Decision {
            let now = at(now);
            // The acknowledgment is a day old at `now`, inside its 7 days
            // (ADR-0047), so only the time zone and the hours decide.
            let mut settings = settings.clone();
            if let Some(ack) = settings.auto_approve.bed_clear_ack.as_mut() {
                ack.at = Timestamp::from_unix_seconds(now.unix_seconds() - 86_400).unwrap();
            }
            let settings = &settings;
            let install = install_facts_at(false, tz, now);
            let local = LocalPrinterSettings {
                allow_auto_approve: true,
            };
            let id = printer_id();
            refab_policy::decide(&Request {
                actor,
                install: &install,
                printer: PrinterRef::OnInstall(PrinterFacts {
                    printer_id: &id,
                    settings,
                    local: &local,
                    state: &PrinterState::Idle,
                    standing_starts_24h: 0,
                }),
                action: &start(),
                now,
            })
        }

        /// The Assistant asks.
        fn decide(settings: &ResolvedPrinter, tz: Option<&str>, now: &str) -> Decision {
            decide_as(&Actor::Agent(grant()), settings, tz, now)
        }

        /// Outside auto-approve's allowed hours: a person must approve.
        fn outside_hours(d: &Decision) -> bool {
            d.is_needs_human()
                && d.reason().map(refab_policy::Reason::code) == Some("outside_allowed_hours")
                && d.reason().and_then(refab_policy::Reason::limit)
                    == Some("auto_approve.allowed_hours")
        }

        /// Allowed hours 08:00–20:00 in Europe/London: GMT in winter, BST
        /// (UTC+1) from the last Sunday of March to the last of October.
        #[test]
        fn allowed_hours_in_europe_london_across_the_dst_change() {
            let p = auto_printer(window(hm(8, 0), hm(20, 0)));
            let tz = Some("Europe/London");
            // Spring: the clocks go forward at 01:00 UTC on 2027-03-28.
            // 07:30 UTC the day before is 07:30 GMT: outside.
            let d = decide(&p, tz, "2027-03-27T07:30:00Z");
            assert!(outside_hours(&d), "{d:?}");
            assert!(d.reason().unwrap().to_string().contains("07:30"), "{d:?}");
            // The same UTC time the day after is 08:30 BST: inside.
            let d = decide(&p, tz, "2027-03-29T07:30:00Z");
            assert!(d.is_allow(), "{d:?}");
            // On the day itself, before and after the change: 19:30 UTC is
            // 19:30 GMT on the 27th (inside) and 20:30 BST on the 28th.
            assert!(decide(&p, tz, "2027-03-27T19:30:00Z").is_allow());
            assert!(outside_hours(&decide(&p, tz, "2027-03-28T19:30:00Z")));
            // Autumn: back to GMT at 01:00 UTC on 2026-10-25. 19:30 UTC is
            // 20:30 BST the day before (outside) and 19:30 GMT the day after.
            let d = decide(&p, tz, "2026-10-24T19:30:00Z");
            assert!(outside_hours(&d), "{d:?}");
            assert!(d.reason().unwrap().to_string().contains("20:30"), "{d:?}");
            assert!(decide(&p, tz, "2026-10-26T19:30:00Z").is_allow());
            // A fixed UTC offset would have read the summer day wrong.
            assert!(decide(&p, Some("UTC"), "2026-10-24T19:30:00Z").is_allow());
        }

        /// Overnight allowed hours 22:00–06:00 in America/Los_Angeles: PST
        /// (UTC−8) in winter, PDT (UTC−7) in summer.
        #[test]
        fn allowed_hours_in_america_los_angeles() {
            let p = auto_printer(window(hm(22, 0), hm(6, 0)));
            let tz = Some("America/Los_Angeles");
            // Winter: 07:00 UTC is 23:00 PST, inside; 22:30 UTC is 14:30.
            let d = decide(&p, tz, "2026-12-03T07:00:00Z");
            assert!(d.is_allow(), "{d:?}");
            let d = decide(&p, tz, "2026-12-02T22:30:00Z");
            assert!(outside_hours(&d), "{d:?}");
            assert!(d.reason().unwrap().to_string().contains("14:30"), "{d:?}");
            // Summer: 13:30 UTC is 06:30 PDT, outside (it would be 05:30
            // PST, inside: daylight saving decides); 12:30 UTC is 05:30 PDT.
            let d = decide(&p, tz, "2026-07-15T13:30:00Z");
            assert!(outside_hours(&d), "{d:?}");
            assert!(d.reason().unwrap().to_string().contains("06:30"), "{d:?}");
            assert!(decide(&p, tz, "2026-07-15T12:30:00Z").is_allow());
            // Read in UTC the same instant is 07:00: the zone matters.
            assert!(outside_hours(&decide(
                &p,
                Some("UTC"),
                "2026-12-03T07:00:00Z"
            )));
        }

        /// A zone the database does not know is no time zone: allowed hours
        /// cannot hold (`outside_allowed_hours`, ADR-0047, naming
        /// `time_zone`), and a printer's schedule refuses every start, even
        /// a person's (`time_zone_unknown`).
        #[test]
        fn unknown_zone_still_fails_closed() {
            let all_day = window(hm(0, 0), hm(23, 59));
            let p = auto_printer(all_day);
            let now = "2026-12-02T12:00:00Z";
            for tz in [
                Some("Mars/Olympus_Mons"),
                Some("Europe/Londn"),
                Some("Etc/GMT+99"),
                Some(""),
                None,
            ] {
                let d = decide(&p, tz, now);
                assert!(d.is_needs_human(), "{tz:?}: {d:?}");
                assert_eq!(
                    d.reason().map(refab_policy::Reason::code),
                    Some("outside_allowed_hours"),
                    "{tz:?}"
                );
                assert_eq!(
                    d.reason().and_then(refab_policy::Reason::limit),
                    Some("time_zone"),
                    "{tz:?}"
                );
            }
            assert!(decide(&p, Some("Europe/London"), now).is_allow());

            // A schedule set and the zone unknown: refused, for a person too.
            let mut s = auto_printer(all_day);
            s.approval_mode = ApprovalMode::AlwaysAsk;
            s.queue.schedule = Some(all_day);
            let person = Actor::tray(person_id());
            let d = decide_as(&person, &s, Some("Not/A_Zone"), now);
            assert!(d.is_refuse(), "{d:?}");
            assert_eq!(
                d.reason().map(refab_policy::Reason::code),
                Some("time_zone_unknown")
            );
            assert!(decide_as(&person, &s, Some("Europe/London"), now).is_allow());
        }
    }
}
