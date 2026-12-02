//! S11: the kill switch (safety policy, "Agent-specific protections";
//! ADR-0023; jobs-api spec, "Kill switch").

use refab_protocol::events::PrinterState;

use super::*;
use crate::approvals::{self, Approve};
use crate::jobs::{self, ListJobs};
use crate::kill_switch;

async fn suspended(t: &T) -> Vec<(String, String, bool)> {
    sqlx::query_as("SELECT agent_id, kind, suspended FROM agent_grants ORDER BY agent_id")
        .fetch_all(t.app.db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn kill_switch_cancels_running_jobs() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    let done = kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    assert_eq!(done.cancelled, vec![job.clone()]);
    assert!(done.kill_switch.engaged);
    assert_eq!(t.state(&job).await, JobState::Cancelled);
    let cancel = client.command_of("job.cancel").await;
    assert_eq!(job_of(&cancel), job);
    let log = t.transitions(&job).await;
    let last = log.last().unwrap();
    assert_eq!(last.actor_kind, "person");
    assert_eq!(last.actor_id.as_deref(), Some("tray"));
    let events = t.events().await;
    assert!(
        events
            .iter()
            .any(|e| e.kind.name() == "kill_switch.engaged")
    );
}

#[tokio::test]
async fn kill_switch_holds_queue() {
    let t = T::new().await;
    // A bridge that is not connected: the jobs wait in the queue.
    let bridge = t.pair().await;
    let printer = t.add_printer(&bridge.device_id, ender3()).await;
    let queued = t.queued(&printer, PLA).await;
    let done = kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    assert_eq!(done.held, vec![queued.clone()]);
    assert!(t.view(&queued).await.held);
    // A job queued while it is engaged is held too.
    let later = t.queued(&printer, PLA_190).await;
    assert!(t.view(&later).await.held);
    // Nothing starts while engaged, even with the bridge back.
    let mut client = t.online(&bridge, std::slice::from_ref(&printer)).await;
    assert!(client.quiet(300).await);

    // Pressing it again changes nothing more.
    let again = kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    assert!(again.held.is_empty() && again.cancelled.is_empty());

    let released = kill_switch::release(&t.app, &t.tray()).await.unwrap();
    assert!(!released.kill_switch.engaged);
    assert_eq!(released.released, vec![queued.clone(), later.clone()]);
    assert!(!t.view(&queued).await.held);
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), queued, "queue order kept");
}

#[tokio::test]
async fn kill_switch_turns_off_auto_approve_everywhere_and_clears_ack() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let auto = t.add_printer(&bridge.device_id, ender3()).await;
    let mut layer = ender3();
    layer["approval_mode"] = json!("auto_approve");
    layer["auto_approve.bed_clear_ack"] = json!({
        "user": t.app.install.person_id,
        "printer": auto,
        "at": "2026-12-01T09:00:00Z",
    });
    t.set_printer_layer(&auto, layer).await;
    let ask = t.add_printer(&bridge.device_id, ender3()).await;

    let (phone, phone_id, _) = t.phone().await;
    let done = kill_switch::engage(&t.app, &phone).await.unwrap();
    assert_eq!(done.printers, vec![auto.clone()]);
    let layer = t.printer_layer(&auto).await;
    assert_eq!(layer["approval_mode"], json!("always_ask"));
    assert!(
        layer
            .get("auto_approve.bed_clear_ack")
            .is_none_or(Value::is_null),
        "{layer}"
    );
    // A settings version by the person, so it shows in the history.
    let (version, actor_kind, actor_id): (i64, String, Option<String>) = sqlx::query_as(
        "SELECT version, actor_kind, actor_id FROM settings_versions
         WHERE scope = 'printer' AND scope_id = ? ORDER BY version DESC LIMIT 1",
    )
    .bind(auto.as_str())
    .fetch_one(t.app.db.pool())
    .await
    .unwrap();
    assert_eq!(version, 1);
    assert_eq!(actor_kind, "person");
    assert_eq!(actor_id, Some(format!("phone:{phone_id}")));
    // The always-ask printer is untouched.
    assert_eq!(t.printer_layer(&ask).await, ender3());

    // Releasing leaves auto-approve off.
    kill_switch::release(&t.app, &t.tray()).await.unwrap();
    assert_eq!(
        t.printer_layer(&auto).await["approval_mode"],
        json!("always_ask")
    );
}

#[tokio::test]
async fn kill_switch_suspends_agent_write_scopes_keeps_view() {
    let t = T::new().await;
    let (_b, printer, _client) = t.setup(ender3()).await;
    let ready = t.queue(&t.tray(), &printer, PLA).await.job_id;
    kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    let agent = t.assistant().await;
    // View stays.
    jobs::list(&t.app, &agent, ListJobs::default())
        .await
        .unwrap();
    jobs::get(&t.app, &agent, &ready).await.unwrap();
    kill_switch::status(&t.app, &agent).await.unwrap();
    // Everything else is refused.
    let (file_id, _) = t.upload(PLA).await;
    let e = jobs::queue(
        &t.app,
        &agent,
        QueueJob {
            printer_id: printer.clone(),
            file_id,
            name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");
    let e = jobs::cancel(&t.app, &agent, &ready).await.unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");

    // Released: the grant's scopes are back.
    kill_switch::release(&t.app, &t.tray()).await.unwrap();
    let agent = t.assistant().await;
    jobs::cancel(&t.app, &agent, &ready).await.unwrap();
}

#[tokio::test]
async fn after_kill_switch_agent_start_refused() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    let job = t.queue(&agent, &printer, PLA).await.job_id;
    // An agent's job a person approved before the kill switch.
    let asked = t.queue(&agent, &printer, PLA_190).await.job_id;
    jobs::request_print(&t.app, &agent, &asked).await.unwrap();
    kill_switch::engage(&t.app, &t.tray()).await.unwrap();

    // The principal the agent held before still cannot start anything: the
    // grant is loaded afresh.
    let e = jobs::request_print(&t.app, &agent, &job).await.unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");
    assert_eq!(t.state(&job).await, JobState::Ready);
    // A person may still approve it, but nothing starts while engaged...
    let apr = jobs::record(&t.app, t.view(&asked).await)
        .await
        .unwrap()
        .approval_request_id
        .unwrap();
    approvals::approve(
        &t.app,
        &t.tray(),
        &asked,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    assert!(t.view(&asked).await.held);
    assert!(client.quiet(300).await);
    // ...and the start is checked again at release.
    kill_switch::release(&t.app, &t.tray()).await.unwrap();
    client.state(&printer, PrinterState::Idle, None).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), asked);
}

/// The tool layer reads the kill switch only through each grant's
/// `suspended` flag (orchestrator ruling, M1-13).
#[tokio::test]
async fn kill_switch_sets_suspended_on_every_grant_including_assistant() {
    let t = T::new().await;
    let claude = t.mcp_agent("Claude Desktop").await;
    let chatgpt = t.mcp_agent("ChatGPT").await;
    let before = suspended(&t).await;
    assert_eq!(before.len(), 3);
    assert!(before.iter().all(|(_, _, s)| !s));
    assert!(before.iter().any(|(_, k, _)| k == "assistant"));

    let done = kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    assert_eq!(done.grants.len(), 3);
    let after = suspended(&t).await;
    assert!(after.iter().all(|(_, _, s)| *s), "{after:?}");
    // Each logged as the person who pressed it.
    let logged = t.activity("grant.suspended").await;
    assert_eq!(logged.len(), 3);
    for (kind, id, _, _) in &logged {
        assert_eq!(kind, "person");
        assert_eq!(id.as_deref(), Some("tray"));
    }
    // What the tools read: view only.
    let mut tx = t.app.db.read().await.unwrap();
    for g in [&claude, &chatgpt] {
        let rec = crate::grants::get(&mut tx, &g.agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rec.grant.effective_scopes(), vec![GrantScope::View]);
    }
    tx.rollback().await.unwrap();

    // Released by a person: every grant it suspended is back.
    let released = kill_switch::release(&t.app, &t.tray()).await.unwrap();
    assert_eq!(released.grants.len(), 3);
    assert!(suspended(&t).await.iter().all(|(_, _, s)| !s));
}

#[tokio::test]
async fn release_keeps_grants_a_person_suspended_before() {
    let t = T::new().await;
    let claude = t.mcp_agent("Claude Desktop").await;
    sqlx::query("UPDATE agent_grants SET suspended = 1 WHERE agent_id = ?")
        .bind(claude.agent_id.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();
    kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    kill_switch::release(&t.app, &t.tray()).await.unwrap();
    let after = suspended(&t).await;
    let c = after
        .iter()
        .find(|(id, _, _)| id == claude.agent_id.as_str())
        .unwrap();
    assert!(c.2, "it was suspended before the kill switch");
}
