//! What an agent sees of the fleet (mcp-tools spec, `list_printers` and
//! `get_printer_status`): the fleet service filters by the grant's
//! allow-list, and the status carries the current job and whether a camera
//! is set up, never a camera address.

use refab_protocol::events::Telemetry;

use super::*;
use crate::fleet;

/// A new MCP agent whose allow-list is `printers`, as a principal.
async fn agent_for(t: &T, printers: Option<Vec<PrinterId>>) -> Principal {
    let grant = AgentGrant {
        agent_id: crate::ids::agent(),
        name: "Claude Desktop".into(),
        scopes: vec![GrantScope::View, GrantScope::Control],
        printers,
        revoked: false,
        suspended: false,
    };
    let mut tx = t.app.db.write().await.unwrap();
    grants::insert(&mut tx, &grant, AgentKind::Mcp)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = t.app.db.read().await.unwrap();
    let record = grants::get(&mut tx, &grant.agent_id)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(record.grant.printers, grant.printers);
    Principal::Agent(record.principal())
}

/// The printers' IDs, sorted.
fn ids(printers: &[fleet::PrinterRecord]) -> Vec<String> {
    let mut ids: Vec<String> = printers.iter().map(|p| p.printer_id.clone()).collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn allow_list_filter_in_fleet_service() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let a = t.add_printer(&bridge.device_id, ender3()).await;
    let b = t.add_printer(&bridge.device_id, ender3()).await;

    // A person sees every printer; an agent with no list (`null`) too.
    let mut all = vec![a.to_string(), b.to_string()];
    all.sort();
    for who in [t.tray(), t.phone().await.0, agent_for(&t, None).await] {
        let seen = fleet::list_printers_for(&t.app, &who).await.unwrap();
        assert_eq!(ids(&seen), all);
        for p in [&a, &b] {
            fleet::get_printer_for(&t.app, &who, p).await.unwrap();
            fleet::printer_status(&t.app, &who, p).await.unwrap();
        }
    }

    // An agent limited to A sees only A, in the service itself.
    let only_a = agent_for(&t, Some(vec![a.clone()])).await;
    let seen = fleet::list_printers_for(&t.app, &only_a).await.unwrap();
    assert_eq!(ids(&seen), vec![a.to_string()]);
    fleet::get_printer_for(&t.app, &only_a, &a).await.unwrap();
    let e = fleet::get_printer_for(&t.app, &only_a, &b)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "not_found");
    let e = fleet::printer_status(&t.app, &only_a, &b)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "not_found");

    // An empty list: nothing.
    let none = agent_for(&t, Some(vec![])).await;
    assert!(
        fleet::list_printers_for(&t.app, &none)
            .await
            .unwrap()
            .is_empty()
    );

    // The tool shows the same.
    let Principal::Agent(agent) = &only_a else {
        unreachable!()
    };
    let out = crate::tools::call(&t.app, agent.agent_id(), "list_printers", json!({}))
        .await
        .unwrap();
    let listed: Vec<&str> = out.result["printers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["printer_id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, vec![a.as_str()]);
}

#[tokio::test]
async fn get_printer_status_has_current_job() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    let Principal::Agent(a) = &agent else {
        unreachable!()
    };
    let status = |t: &T| {
        let id = a.agent_id().clone();
        let printer = printer.clone();
        let app = t.app.clone();
        async move {
            let out = crate::tools::call(
                &app,
                &id,
                "get_printer_status",
                json!({"printer_id": printer}),
            )
            .await
            .unwrap();
            crate::tools::check_output("get_printer_status", &out.result).unwrap();
            out
        }
    };

    // Idle, no job, no camera.
    let out = status(&t).await;
    assert_eq!(out.result["current_job"], Value::Null);
    assert_eq!(out.result["camera"], json!(false));
    assert_eq!(out.result["printer"]["printer_id"], json!(printer));

    // A camera set up: `true`, and never its address.
    let mut settings = ender3_with("camera.source", json!("url"));
    settings["camera.url"] = json!("http://192.168.1.50:8080/stream");
    t.set_printer_layer(&printer, settings).await;
    let out = status(&t).await;
    assert_eq!(out.result["camera"], json!(true));
    assert!(
        !out.result.to_string().contains("192.168.1.50"),
        "{}",
        out.result
    );

    // A job printing, with the progress the bridge reported for it.
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    let out = status(&t).await;
    assert_eq!(out.result["current_job"]["job_id"], json!(job));
    assert_eq!(out.result["current_job"]["name"], json!("bracket.gcode"));
    assert_eq!(out.result["current_job"]["state"], json!("printing"));
    assert_eq!(out.result["current_job"]["progress_pct"], Value::Null);
    client
        .send(
            Some(printer.clone()),
            BridgeBody::PrinterTelemetry(Telemetry {
                temps: vec![],
                progress_pct: Some(42.5),
                layer: Some(12),
                eta_s: Some(300),
                job_id: Some(job.clone()),
            }),
        )
        .await;
    until(async || {
        fleet::printer_status(&t.app, &t.tray(), &printer)
            .await
            .unwrap()
            .current_job
            .is_some_and(|j| j.progress_pct == Some(42.5))
    })
    .await;
    let out = status(&t).await;
    assert_eq!(out.result["current_job"]["progress_pct"], json!(42.5));
    assert!(out.summary.contains("printing"), "{}", out.summary);
    assert!(out.summary.contains("42% done") || out.summary.contains("43% done"));

    // Paused, then finished: no current job.
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: refab_protocol::events::PauseReason::Command,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;
    assert_eq!(
        status(&t).await.result["current_job"]["state"],
        json!("paused")
    );
    crate::jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
    t.wait(&job, JobState::Cancelled).await;
    assert_eq!(status(&t).await.result["current_job"], Value::Null);
}
