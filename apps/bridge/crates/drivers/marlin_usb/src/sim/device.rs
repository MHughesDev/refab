//! The fake Marlin device's firmware loop.
//!
//! Written for Refab from the host-side protocol (line numbers, checksums,
//! `ok`, `Resend:`, `busy:`, temperature reports, `M115`, `M112`) as the
//! driver spec and research notes describe it. It is a model of what a host
//! sees, not a port of any firmware: commands take simulated time, heaters
//! warm at a fixed rate, and moves go nowhere.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_driver::transport::memory::{DeviceConnection, DevicePort};
use refab_driver::{Heater, SharedClock};
use tokio::io::DuplexStream;
use tokio::io::{AsyncWriteExt, WriteHalf};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::FakeMarlinConfig;
use super::script::{Fault, Inject, Record, Trigger};
use crate::framing::{checksum, command_word, param, strip_comment};
use crate::lines::LineReader;

const HEAT_REPORT: Duration = Duration::from_secs(1);

pub(crate) struct Device {
    pub(crate) config: FakeMarlinConfig,
    pub(crate) clock: SharedClock,
    pub(crate) record: Arc<Mutex<Record>>,
    pub(crate) inject: mpsc::UnboundedReceiver<Inject>,
    pub(crate) handles_alive: bool,
}

impl Device {
    /// Serves every connection the host opens, until the transport is
    /// dropped.
    pub(crate) async fn serve(mut self, mut port: DevicePort) {
        while let Some(conn) = port.accept().await {
            // Stale injections are for an earlier connection.
            while self.handles_alive {
                match self.inject.try_recv() {
                    Ok(_) => {}
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => self.handles_alive = false,
                }
            }
            // A board that resets on connect starts fresh; one that does not
            // stays halted (and silent) until its reset button.
            let halted = {
                let mut r = self.record.lock().unwrap_or_else(|e| e.into_inner());
                r.connections += 1;
                if self.config.resets_on_connect {
                    r.halted = false;
                }
                r.halted
            };
            Session::new(&mut self, conn, halted).run().await;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Heat {
    actual: f32,
    target: f32,
    pinned: Option<f32>,
    /// Marlin's heater watch: after a target is raised, the reading must
    /// rise 2 °C by this time (from this reading) or the firmware halts.
    watch: Option<(Instant, f32)>,
}

/// Marlin's heater watch periods (stock Creality builds).
const NOZZLE_WATCH: Duration = Duration::from_secs(20);
const BED_WATCH: Duration = Duration::from_secs(60);
const WATCH_RISE_C: f32 = 2.0;

#[derive(Debug)]
enum Work {
    Normal,
    /// Waiting for a heater to reach its target (`M109`/`M190`).
    HeatWait,
}

#[derive(Debug)]
struct Exec {
    gcode: String,
    done_at: Instant,
    next_busy: Instant,
    next_heat_report: Instant,
    work: Work,
}

/// One connection: the firmware starts fresh (a USB connect resets the
/// board), so line numbers, heaters, halts and silence do not carry over.
/// On a board that does not reset on connect (`resets_on_connect: false`)
/// there is no boot, and a halt carries over.
struct Session<'a> {
    dev: &'a mut Device,
    reader: LineReader<tokio::io::ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    closed: refab_driver::DisconnectSignal,
    last_line: u32,
    accepted_moves: usize,
    silent: bool,
    halted: bool,
    boot_until: Instant,
    booted: bool,
    queue: VecDeque<(String, Duration)>,
    current: Option<Exec>,
    autoreport: Option<(Duration, Instant)>,
    heaters: Vec<(Heater, Heat)>,
    heat_updated: Instant,
}

impl<'a> Session<'a> {
    fn new(dev: &'a mut Device, conn: DeviceConnection, halted: bool) -> Self {
        let (r, w) = tokio::io::split(conn.stream);
        let now = dev.clock.now();
        let ambient = dev.config.ambient_c;
        let mut heaters: Vec<(Heater, Heat)> = (0..dev.config.firmware.extruders())
            .map(|n| {
                (
                    Heater::Nozzle(n),
                    Heat {
                        actual: ambient,
                        target: 0.0,
                        pinned: None,
                        watch: None,
                    },
                )
            })
            .collect();
        heaters.push((
            Heater::Bed,
            Heat {
                actual: ambient,
                target: 0.0,
                pinned: None,
                watch: None,
            },
        ));
        let boot_until = now + dev.config.boot_time;
        let booted = !dev.config.resets_on_connect;
        Session {
            dev,
            reader: LineReader::new(r),
            writer: w,
            closed: conn.closed,
            last_line: 0,
            accepted_moves: 0,
            silent: false,
            halted,
            boot_until,
            booted,
            queue: VecDeque::new(),
            current: None,
            autoreport: None,
            heaters,
            heat_updated: now,
        }
    }

    fn record(&self) -> std::sync::MutexGuard<'_, Record> {
        self.dev.record.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn run(mut self) {
        loop {
            if self.step().await.is_err() {
                return;
            }
            let wake = self.next_wake();
            let sleep = match wake {
                Some(at) => self.dev.clock.sleep_until(at),
                None => Box::pin(std::future::pending()),
            };
            tokio::select! {
                biased;
                () = self.closed.wait() => return,
                inj = self.dev.inject.recv(), if self.dev.handles_alive => match inj {
                    Some(inj) => {
                        if self.injected(inj).await.is_err() {
                            return;
                        }
                    }
                    // Every handle was dropped: nothing more to inject, the
                    // device keeps serving.
                    None => self.dev.handles_alive = false,
                },
                line = self.reader.next_line() => match line {
                    Ok(Some(line)) => {
                        if self.receive(&line).await.is_err() {
                            return;
                        }
                    }
                    _ => return,
                },
                () = sleep => {}
            }
        }
    }

    fn next_wake(&self) -> Option<Instant> {
        let mut wake: Option<Instant> = None;
        let mut at = |t: Instant| wake = Some(wake.map_or(t, |w| w.min(t)));
        if !self.booted {
            at(self.boot_until);
        }
        if self.silent || self.halted {
            return wake;
        }
        if let Some(e) = &self.current {
            at(e.done_at);
            match e.work {
                Work::Normal => at(e.next_busy),
                Work::HeatWait => at(e.next_heat_report),
            }
        }
        if let Some((_, next)) = self.autoreport {
            at(next);
        }
        for (_, h) in &self.heaters {
            if let Some((deadline, _)) = h.watch {
                at(deadline);
            }
        }
        wake
    }

    async fn write(&mut self, line: &str) -> std::io::Result<()> {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await?;
        self.writer.flush().await
    }

    /// Time-driven work: boot, finishing commands, keepalives, reports.
    async fn step(&mut self) -> std::io::Result<()> {
        let now = self.dev.clock.now();
        self.update_heat(now);
        if !self.booted && now >= self.boot_until {
            self.booted = true;
            let fw = &self.dev.config.firmware;
            let banner = format!(
                "echo:{} {}",
                fw.report.firmware_name, fw.report.firmware_version
            );
            self.write("start").await?;
            self.write(&banner).await?;
            self.write("echo:Refab fake Marlin device ready").await?;
        }
        if self.silent || self.halted {
            return Ok(());
        }
        if let Some(id) = self.heater_watch_failed(now) {
            return self
                .kill(Some(format!(
                    "Heating failed, system stopped! Heater_ID: {id}"
                )))
                .await;
        }
        loop {
            if self.current.is_none() {
                let Some((gcode, extra)) = self.queue.pop_front() else {
                    break;
                };
                self.start(gcode, extra, now).await?;
                if self.halted {
                    return Ok(());
                }
                continue;
            }
            let done = self.current.as_ref().is_some_and(|e| now >= e.done_at);
            if !done {
                break;
            }
            let exec = self.current.take().expect("checked above");
            self.complete(&exec.gcode).await?;
        }
        let mut keepalive = None;
        if let Some(e) = &mut self.current {
            match e.work {
                Work::Normal if now >= e.next_busy => {
                    e.next_busy = now + self.dev.config.busy_interval;
                    keepalive = Some(Work::Normal);
                }
                Work::HeatWait if now >= e.next_heat_report => {
                    e.next_heat_report = now + HEAT_REPORT;
                    keepalive = Some(Work::HeatWait);
                }
                _ => {}
            }
        }
        match keepalive {
            Some(Work::Normal) => self.write("echo:busy: processing").await?,
            Some(Work::HeatWait) => {
                // Marlin prints the temperatures while it waits for a heater.
                let line = format!("{} W:?", self.report_line());
                self.write(&line).await?;
            }
            None => {}
        }
        if let Some((interval, next)) = self.autoreport
            && now >= next
        {
            self.autoreport = Some((interval, now + interval));
            let line = self.report_line();
            self.write(&line).await?;
        }
        Ok(())
    }

    // -- heaters ------------------------------------------------------------

    fn update_heat(&mut self, now: Instant) {
        let dt = (now - self.heat_updated).as_secs_f32();
        self.heat_updated = now;
        let rate = self.dev.config.heat_rate_c_per_s;
        let ambient = self.dev.config.ambient_c;
        // Without its power supply a heater cannot heat.
        let powered = !self.record().no_power;
        for (_, h) in &mut self.heaters {
            if let Some(p) = h.pinned {
                h.actual = p;
            } else {
                let goal = if powered {
                    h.target.max(ambient)
                } else {
                    ambient
                };
                let step = rate * dt;
                if h.actual < goal {
                    h.actual = (h.actual + step).min(goal);
                } else {
                    h.actual = (h.actual - step / 4.0).max(goal);
                }
            }
            if let Some((_, from)) = h.watch
                && h.actual >= from + WATCH_RISE_C
            {
                h.watch = None;
            }
        }
    }

    /// The heater whose watch ran out without the reading rising (Marlin's
    /// `Heater_ID`: the nozzle's number, or `bed`).
    fn heater_watch_failed(&self, now: Instant) -> Option<String> {
        self.heaters.iter().find_map(|(heater, h)| match h.watch {
            Some((deadline, _)) if now >= deadline => Some(match heater {
                Heater::Nozzle(n) => n.to_string(),
                _ => "bed".to_owned(),
            }),
            _ => None,
        })
    }

    fn heater_mut(&mut self, heater: Heater) -> Option<&mut Heat> {
        self.heaters
            .iter_mut()
            .find(|(h, _)| *h == heater)
            .map(|(_, h)| h)
    }

    fn report_line(&self) -> String {
        let mut out = String::new();
        let nozzles: Vec<&(Heater, Heat)> = self
            .heaters
            .iter()
            .filter(|(h, _)| matches!(h, Heater::Nozzle(_)))
            .collect();
        if let Some((_, t)) = nozzles.first() {
            out.push_str(&format!(" T:{:.2} /{:.2}", t.actual, t.target));
        }
        if let Some((_, b)) = self.heaters.iter().find(|(h, _)| *h == Heater::Bed) {
            out.push_str(&format!(" B:{:.2} /{:.2}", b.actual, b.target));
        }
        if nozzles.len() > 1 {
            for (h, t) in &nozzles {
                if let Heater::Nozzle(n) = h {
                    out.push_str(&format!(" T{n}:{:.2} /{:.2}", t.actual, t.target));
                }
            }
        }
        out.push_str(" @:0 B@:0");
        out
    }

    // -- receiving ----------------------------------------------------------

    async fn receive(&mut self, raw: &str) -> std::io::Result<()> {
        self.record().received.push(raw.to_owned());
        if self.silent || self.halted || !self.booted {
            // A board that is booting, silent or halted drops input.
            return Ok(());
        }
        let line = raw.trim();
        let fw_parser = self.dev.config.firmware.report.emergency_parser();
        if fw_parser && is_m112(line) {
            // The emergency parser acts on M112 as it arrives.
            return self.kill(None).await;
        }

        // Framing.
        let (number, gcode) = match parse_framing(line) {
            Framing::Plain(g) => (None, g),
            Framing::Numbered(n, g) => (Some(n), g),
            Framing::BadChecksum => return self.framing_error("checksum mismatch").await,
            Framing::NoChecksum => {
                return self.framing_error("No Checksum with line number").await;
            }
        };
        let Some(gcode) = strip_comment(&gcode).map(str::to_owned) else {
            return Ok(());
        };
        let is_move = matches!(
            command_word(&gcode).as_deref(),
            Some("G0" | "G1" | "G2" | "G3")
        );

        // Script.
        let mut extra = Duration::ZERO;
        if let Some(fault) = self.take_fault(number, &gcode, is_move) {
            match fault {
                Fault::ChecksumError => return self.framing_error("checksum mismatch").await,
                Fault::Resend(n) => {
                    self.write(&format!("Resend: {n}")).await?;
                    if self.dev.config.ok_after_resend {
                        self.write("ok").await?;
                    }
                    return Ok(());
                }
                Fault::Drop => return Ok(()),
                Fault::Silence => {
                    self.silent = true;
                    return Ok(());
                }
                Fault::Halt(message) => return self.kill(Some(message)).await,
                Fault::Busy(d) => extra = d,
            }
        }

        // Line numbers.
        if let Some(n) = number {
            if command_word(&gcode).as_deref() == Some("M110") {
                self.last_line = param(&gcode, 'N').map_or(n, |v| v as u32);
            } else if n != self.last_line.wrapping_add(1) {
                return self
                    .framing_error("Line Number is not Last Line Number+1")
                    .await;
            } else {
                self.last_line = n;
            }
        }
        if is_move {
            self.accepted_moves += 1;
        }
        self.queue.push_back((gcode, extra));
        Ok(())
    }

    fn take_fault(&mut self, number: Option<u32>, gcode: &str, is_move: bool) -> Option<Fault> {
        let next_move = self.accepted_moves + 1;
        let mut rec = self.record();
        let idx = rec.faults.iter().position(|(t, _)| match t {
            Trigger::Next => true,
            Trigger::LineNumber(n) => number == Some(*n),
            Trigger::Containing(text) => gcode.contains(text.as_str()),
            Trigger::Move(k) => is_move && *k == next_move,
        })?;
        Some(rec.faults.remove(idx).1)
    }

    async fn framing_error(&mut self, what: &str) -> std::io::Result<()> {
        let last = self.last_line;
        self.write(&format!("Error:{what}, Last Line: {last}"))
            .await?;
        self.write(&format!("Resend: {}", last.wrapping_add(1)))
            .await?;
        if self.dev.config.ok_after_resend {
            self.write("ok").await?;
        }
        Ok(())
    }

    async fn kill(&mut self, message: Option<String>) -> std::io::Result<()> {
        if let Some(m) = message {
            self.write(&format!("Error:{m}")).await?;
        }
        self.write("Error:Printer halted. kill() called!").await?;
        self.halted = true;
        self.current = None;
        self.queue.clear();
        self.autoreport = None;
        for (_, h) in &mut self.heaters {
            h.target = 0.0;
            h.watch = None;
        }
        self.record().halted = true;
        Ok(())
    }

    async fn injected(&mut self, inj: Inject) -> std::io::Result<()> {
        match inj {
            Inject::Line(line) => {
                if !self.silent && self.booted {
                    self.write(&line).await?;
                }
            }
            Inject::Temperature(heater, value) => {
                let now = self.dev.clock.now();
                self.update_heat(now);
                if let Some(h) = self.heater_mut(heater) {
                    h.pinned = value;
                    if let Some(v) = value {
                        h.actual = v;
                    }
                }
            }
            Inject::Silence => self.silent = true,
            Inject::Halt(message) => {
                if !self.halted {
                    self.kill(Some(message)).await?;
                }
            }
        }
        Ok(())
    }

    // -- executing ----------------------------------------------------------

    async fn start(&mut self, gcode: String, extra: Duration, now: Instant) -> std::io::Result<()> {
        self.record().executed.push(gcode.clone());
        let cfg = &self.dev.config;
        let word = command_word(&gcode).unwrap_or_default();
        let mut work = Work::Normal;
        let mut time = cfg.command_time;
        match word.as_str() {
            "G0" | "G1" | "G2" | "G3" => time = cfg.move_time,
            "G28" if self.record().no_power => {
                // No motor power: the axes never reach their endstops.
                self.write("echo:Homing Failed").await?;
                return self.kill(None).await;
            }
            "G28" => time = cfg.home_time,
            "G29" => time = cfg.home_time * 5,
            "G4" => {
                let ms = param(&gcode, 'P').map(|p| p as u64).unwrap_or(0)
                    + param(&gcode, 'S').map(|s| (s * 1000.0) as u64).unwrap_or(0);
                time = Duration::from_millis(ms);
            }
            "M112" => return self.kill(None).await,
            "M104" | "M109" | "M140" | "M190" => {
                let heater = if word == "M104" || word == "M109" {
                    Heater::Nozzle(param(&gcode, 'T').map_or(0, |t| t as u8))
                } else {
                    Heater::Bed
                };
                let target = param(&gcode, 'S').or_else(|| param(&gcode, 'R'));
                let rate = cfg.heat_rate_c_per_s.max(0.001);
                let mut wait = Duration::ZERO;
                let watch = if heater == Heater::Bed {
                    BED_WATCH
                } else {
                    NOZZLE_WATCH
                };
                if let Some(h) = self.heater_mut(heater)
                    && let Some(t) = target
                {
                    h.target = t;
                    // Marlin watches a raised target; any other clears it.
                    h.watch = (t > h.actual + WATCH_RISE_C).then(|| (now + watch, h.actual));
                    if word == "M109" || word == "M190" {
                        let gap = (t - h.actual).max(0.0);
                        wait = Duration::from_secs_f32(gap / rate);
                    }
                }
                if word == "M109" || word == "M190" {
                    work = Work::HeatWait;
                    time = wait;
                }
            }
            "M155" if self.dev.config.firmware.report.auto_temp_report() => {
                let secs = param(&gcode, 'S').unwrap_or(0.0);
                self.autoreport = (secs > 0.0).then(|| {
                    let every = Duration::from_secs_f32(secs);
                    (every, now + every)
                });
            }
            _ => {}
        }
        self.current = Some(Exec {
            gcode,
            done_at: now + time + extra,
            next_busy: now + self.dev.config.busy_interval,
            next_heat_report: now + HEAT_REPORT,
            work,
        });
        Ok(())
    }

    async fn complete(&mut self, gcode: &str) -> std::io::Result<()> {
        let word = command_word(gcode).unwrap_or_default();
        match word.as_str() {
            "M105" => {
                let line = format!("ok{}", self.report_line());
                return self.write(&line).await;
            }
            "M115" => {
                let text = self.dev.config.firmware.m115.clone();
                for line in text.lines() {
                    self.write(line).await?;
                }
                // The fixture ends with its own `ok`.
                if !text.lines().any(|l| l.trim() == "ok") {
                    self.write("ok").await?;
                }
                return Ok(());
            }
            "M503" | "M420" => {
                let fw = &self.dev.config.firmware;
                let reply = match word.as_str() {
                    "M503" => fw.m503.clone(),
                    _ => fw.m420_v.clone(),
                };
                let Some(text) = reply else {
                    self.write(&format!("echo:Unknown command: \"{gcode}\""))
                        .await?;
                    return self.write("ok").await;
                };
                for line in text.lines() {
                    self.write(line).await?;
                }
                if !text.lines().any(|l| l.trim() == "ok") {
                    self.write("ok").await?;
                }
                return Ok(());
            }
            "M114" => {
                self.write("X:0.00 Y:0.00 Z:0.00 E:0.00 Count X:0 Y:0 Z:0")
                    .await?;
            }
            "M119" => {
                for line in [
                    "Reporting endstop status",
                    "x_min: open",
                    "y_min: open",
                    "z_min: TRIGGERED",
                ] {
                    self.write(line).await?;
                }
            }
            w if !is_known(w)
                || (w == "M155" && !self.dev.config.firmware.report.auto_temp_report()) =>
            {
                self.write(&format!("echo:Unknown command: \"{gcode}\""))
                    .await?;
            }
            _ => {}
        }
        self.write("ok").await
    }
}

fn is_m112(line: &str) -> bool {
    // `M112`, `N12 M112*…`: the parser looks at the command, not the frame.
    let body = line.split('*').next().unwrap_or(line);
    let body = match body.strip_prefix('N') {
        Some(rest) => rest.split_once(' ').map_or("", |(_, g)| g),
        None => body,
    };
    command_word(body).as_deref() == Some("M112")
}

enum Framing {
    Plain(String),
    Numbered(u32, String),
    BadChecksum,
    NoChecksum,
}

fn parse_framing(line: &str) -> Framing {
    let Some(rest) = line.strip_prefix('N') else {
        return Framing::Plain(line.to_owned());
    };
    let Some((body, cs)) = line.rsplit_once('*') else {
        return Framing::NoChecksum;
    };
    let Ok(cs) = cs.trim().parse::<u8>() else {
        return Framing::BadChecksum;
    };
    if checksum(body) != cs {
        return Framing::BadChecksum;
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let Ok(n) = digits.parse::<u32>() else {
        return Framing::BadChecksum;
    };
    let gcode = body[1 + digits.len()..].trim().to_owned();
    Framing::Numbered(n, gcode)
}

fn is_known(word: &str) -> bool {
    matches!(
        word,
        "G0" | "G1"
            | "G2"
            | "G3"
            | "G4"
            | "G28"
            | "G29"
            | "G90"
            | "G91"
            | "G92"
            | "M18"
            | "M73"
            | "M82"
            | "M83"
            | "M84"
            | "M104"
            | "M105"
            | "M106"
            | "M107"
            | "M109"
            | "M110"
            | "M114"
            | "M115"
            | "M117"
            | "M119"
            | "M118"
            | "M140"
            | "M155"
            | "M190"
            | "M201"
            | "M203"
            | "M204"
            | "M205"
            | "M220"
            | "M221"
            | "M400"
            | "M420"
            | "M503"
            | "T0"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::frame;

    #[test]
    fn framing_is_checked() {
        assert!(matches!(
            parse_framing(&frame(7, "G1 X1")),
            Framing::Numbered(7, ref g) if g == "G1 X1"
        ));
        assert!(matches!(parse_framing("N7 G1 X1*0"), Framing::BadChecksum));
        assert!(matches!(parse_framing("N7 G1 X1"), Framing::NoChecksum));
        assert!(matches!(parse_framing("M105"), Framing::Plain(ref g) if g == "M105"));
    }

    #[test]
    fn m112_is_spotted_in_any_frame() {
        assert!(is_m112("M112"));
        assert!(is_m112(&frame(12, "M112")));
        assert!(!is_m112("M1120"));
        assert!(!is_m112(&frame(3, "M117 M112")));
    }
}
