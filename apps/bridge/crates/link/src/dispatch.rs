//! Handing commands to the handler without a slow check holding up a stop
//! (G-07; spec "Delivery rules", "Order and stops").
//!
//! Each command goes to the [`CommandHandler`] the moment it is read, in the
//! order read: `handle` is called at once, so the handler notes what it must
//! at receipt. What the handler returns then runs on its own task, and its
//! ack goes to the outbox when it is ready:
//! - a stop-direction command ([`is_stop_direction`]) runs at once and waits
//!   for nothing;
//! - any other command for a printer waits for the one before it for that
//!   printer, and for the last device-scoped command;
//! - a device-scoped command waits for every earlier one of these, and every
//!   later one waits for it.
//!
//! Commands for different printers do not wait for each other. Nothing is
//! kept for later or sent again: a command is handled once, whatever happens
//! to the socket meanwhile, and its ack waits in the outbox like any event.

use std::collections::HashMap;

use refab_protocol::{BridgeBody, Command, CommandBody, PrinterId};
use tokio::sync::watch;

use crate::buffer::Outbox;
use crate::clock::Clock;
use crate::handler::CommandHandler;
use crate::link::new_message;

/// Whether `body` is stop-direction: `job.pause`, `job.cancel`,
/// `printer.emergency_stop`, `printer.set_temperature` to 0 (safety policy,
/// "Action classes"; the gate's `ActionClass::Stop`).
pub fn is_stop_direction(body: &CommandBody) -> bool {
    match body {
        CommandBody::JobPause(_)
        | CommandBody::JobCancel(_)
        | CommandBody::PrinterEmergencyStop(_) => true,
        CommandBody::PrinterSetTemperature(t) => t.target_c == 0.0,
        _ => false,
    }
}

/// Set to `true` when a command's check has finished (or its task ended).
type Done = watch::Receiver<bool>;

/// The last command still being checked per printer, and the last
/// device-scoped one.
#[derive(Debug, Default)]
pub(crate) struct Lanes {
    printers: HashMap<PrinterId, Done>,
    device: Option<Done>,
}

fn finished(done: &Done) -> bool {
    *done.borrow() || done.has_changed().is_err()
}

impl Lanes {
    /// Hand `command` to `handler` now and run what it returns on its own
    /// task, after the commands it must follow; its ack goes to `outbox`.
    pub(crate) fn dispatch<H: CommandHandler>(
        &mut self,
        handler: &H,
        command: Command,
        outbox: &Outbox,
        clock: &Clock,
    ) {
        let command_id = command.id().clone();
        let printer_id = command.printer_id().cloned();
        let stop = is_stop_direction(command.body());
        let check = handler.handle(command);

        self.printers.retain(|_, done| !finished(done));
        if self.device.as_ref().is_some_and(finished) {
            self.device = None;
        }
        let mut after: Vec<Done> = Vec::new();
        let mut signal = None;
        if !stop {
            let (tx, rx) = watch::channel(false);
            after.extend(self.device.clone());
            match &printer_id {
                Some(p) => after.extend(self.printers.insert(p.clone(), rx)),
                None => {
                    after.extend(self.printers.drain().map(|(_, done)| done));
                    self.device = Some(rx);
                }
            }
            signal = Some(tx);
        }

        let outbox = outbox.clone();
        let clock = clock.clone();
        tokio::spawn(async move {
            for mut done in after {
                // An error: the task it waited for ended; go on.
                let _ = done.wait_for(|d| *d).await;
            }
            let ack = check.await;
            if ack.command_id != command_id {
                tracing::warn!(%command_id, "the handler acked another command ID");
            }
            match new_message(&clock, printer_id, BridgeBody::Ack(ack)) {
                Ok(message) => outbox.push(message),
                Err(_) => tracing::warn!(%command_id, "cannot build the ack"),
            }
            if let Some(signal) = signal {
                let _ = signal.send(true);
            }
        });
    }
}
