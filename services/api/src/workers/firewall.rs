//! Refab's Windows Firewall rules (`worker-protocol.md`, "No network" and
//! "The firewall rules"; ADR-0042, ADR-0048; P1-22, G-03): one outbound
//! block rule per program the workers run, named after the program's path
//! in the install folder, and one inbound rule that lets paired phones reach
//! the server's local-network listener, on private networks only.
//!
//! - [`rule_list`]: the workers' rules for an install folder: the workers'
//!   Python and every program `tools/engine-pack/pack.toml` lists, whether
//!   or not the engine pack is installed yet.
//! - [`server_rule`]: the server's inbound rule (`refab-api.exe`, TCP on the
//!   listener's port, Private profile only, local subnet only).
//! - [`remote_rule`]: the remote link's inbound rule (`refab-api.exe`, UDP
//!   on the link's default port, every profile; W-09, ADR-0058).
//! - [`install_rules`]: all three, the list the installer and the tray's
//!   `Fix` add, check and remove. `check` needs only the workers' and the
//!   phones' rules ([`required_rules`]): a person may have turned the remote
//!   link off, which removes its rule.
//! - [`firewall_status`]: each rule in place, missing, wrong or not
//!   checkable (`refab-api firewall status`, which the tray reads).
//! - [`NetworkFence`]: the host's check before a run, over
//!   [`FirewallRules`] (Windows Firewall on Windows, rules in memory in
//!   tests), so the logic is tested on every platform.
//! - [`command`]: `refab-api firewall add | remove | check | present |
//!   status`, which the installer's hooks and the tray run
//!   (`apps/bridge/src-tauri/windows/hooks.nsh`). `add` and `remove` need an
//!   administrator; `check`, `present` and `status` do not.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Every rule's name starts with this; the rest is the program's path in
/// the install folder.
pub const RULE_PREFIX: &str = "Refab worker network block: ";

/// The workers' Python programs, in `<install>\workers\python\`.
pub const PYTHON_PROGRAMS: &[&str] = &["python.exe", "pythonw.exe"];

/// The engine pack's programs, in `<install>\engines\alicevision\bin\`:
/// exactly `tools/engine-pack/pack.toml`'s `programs` (a test holds them
/// equal), each with `.exe`.
pub const ENGINE_PROGRAMS: &[&str] = &[
    "aliceVision_cameraInit",
    "aliceVision_featureExtraction",
    "aliceVision_imageMatching",
    "aliceVision_featureMatching",
    "aliceVision_tracksBuilding",
    "aliceVision_relativePoseEstimating",
    "aliceVision_sfmBootstrapping",
    "aliceVision_sfmExpanding",
    "aliceVision_incrementalSfM",
    "aliceVision_sfmColorizing",
    "aliceVision_sfmTransform",
    "aliceVision_intrinsicsTransforming",
    "aliceVision_exportImages",
    "aliceVision_prepareDenseScene",
    "aliceVision_depthMapEstimation",
    "aliceVision_depthMapFiltering",
    "aliceVision_meshing",
    "aliceVision_meshFiltering",
    "aliceVision_texturing",
    "aliceVision_hardwareResources",
];

/// What people are told when the rules are missing.
pub const MISSING_MESSAGE: &str = "Designs and scans are off: Refab's firewall rules that keep its workers off the network are missing on this PC. Run the Refab installer again and allow the administrator prompt.";

/// The server's inbound rule's name.
pub const SERVER_RULE_NAME: &str = "Refab phone access: refab-api.exe";

/// The server's program, in `<install>\`.
pub const SERVER_PROGRAM: &str = "refab-api.exe";

/// The remote link's inbound rule's name (the tray's own `Reach from
/// anywhere` switch adds and removes the rule of this name too).
pub const REMOTE_RULE_NAME: &str = "Refab remote link: refab-api.exe";

/// The remote link's default port (`remote_link.port`).
pub const REMOTE_PORT: u16 = refab_remote_link::DEFAULT_PORT;

/// UDP's IP protocol number.
pub const UDP: i32 = 17;

/// What a rule does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleGroup {
    /// Blocks every outbound connection of a worker program (P1-22).
    Workers,
    /// Lets paired phones reach the server's local-network listener (G-03):
    /// inbound TCP on [`port`](FenceRule::port) only, on the Private profile
    /// only, from the local subnet only.
    Phones,
    /// Lets paired phones reach the remote link (W-09, ADR-0058): inbound
    /// UDP on [`port`](FenceRule::port) only, every profile, any remote
    /// address. Nothing answers on the port while the link is off.
    Remote,
}

/// One rule of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceRule {
    /// The rule's name (`Refab worker network block: workers\python\python.exe`).
    pub name: String,
    /// The program it applies to (absolute).
    pub program: PathBuf,
    /// What it does.
    pub group: RuleGroup,
    /// The local TCP port it allows ([`RuleGroup::Phones`] only).
    pub port: Option<u16>,
}

/// The rules for the install in `install_dir`.
pub fn rule_list(install_dir: &Path) -> Vec<FenceRule> {
    rule_list_named(RULE_PREFIX, install_dir)
}

/// [`rule_list`] with another prefix (the Windows test's own rules, so it
/// never touches a real install's).
pub fn rule_list_named(prefix: &str, install_dir: &Path) -> Vec<FenceRule> {
    let mut list = Vec::new();
    let mut add = |segments: &[&str]| {
        let mut program = install_dir.to_owned();
        for s in segments {
            program.push(s);
        }
        list.push(FenceRule {
            name: format!("{prefix}{}", segments.join("\\")),
            program,
            group: RuleGroup::Workers,
            port: None,
        });
    };
    for p in PYTHON_PROGRAMS {
        add(&["workers", "python", p]);
    }
    for p in ENGINE_PROGRAMS {
        add(&["engines", "alicevision", "bin", &format!("{p}.exe")]);
    }
    list
}

/// The server's inbound rule for the install in `install_dir`: the
/// program `<install>\refab-api.exe`, TCP on the local-network listener's
/// port ([`crate::listen::DEFAULT_LAN_PORT`]), the Private profile only,
/// the local subnet only (ADR-0048). Never Public or Domain (CLAUDE.md
/// rule 4).
pub fn server_rule(install_dir: &Path) -> FenceRule {
    server_rule_named(SERVER_RULE_NAME, install_dir)
}

/// [`server_rule`] with another name (the Windows test's own rule).
pub fn server_rule_named(name: &str, install_dir: &Path) -> FenceRule {
    FenceRule {
        name: name.to_owned(),
        program: install_dir.join(SERVER_PROGRAM),
        group: RuleGroup::Phones,
        port: Some(crate::listen::DEFAULT_LAN_PORT),
    }
}

/// The remote link's inbound rule for the install in `install_dir`: the
/// program `<install>\refab-api.exe`, UDP on the link's default port, every
/// profile (W-09, ADR-0058; `remote-link.md`). The same rule the tray's
/// `Reach from anywhere` switch adds.
pub fn remote_rule(install_dir: &Path) -> FenceRule {
    FenceRule {
        name: REMOTE_RULE_NAME.to_owned(),
        program: install_dir.join(SERVER_PROGRAM),
        group: RuleGroup::Remote,
        port: Some(REMOTE_PORT),
    }
}

/// Every rule of the install in `install_dir`: the workers' rules, the
/// remote link's, then the server's for phones. `refab-api firewall ...`
/// acts on this list.
pub fn install_rules(install_dir: &Path) -> Vec<FenceRule> {
    let mut list = rule_list(install_dir);
    list.push(remote_rule(install_dir));
    list.push(server_rule(install_dir));
    list
}

/// The rules of `list` that `check` needs in place: every one but the
/// remote link's (a person turning the link off removes it, and an update
/// must not ask for the administrator prompt again for it).
pub fn required_rules(list: &[FenceRule]) -> Vec<FenceRule> {
    list.iter()
        .filter(|r| r.group != RuleGroup::Remote)
        .cloned()
        .collect()
}

/// The firewall profiles a rule is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profiles {
    /// Domain networks.
    pub domain: bool,
    /// Private networks.
    pub private: bool,
    /// Public networks.
    pub public: bool,
}

impl Profiles {
    /// Every profile.
    pub const ALL: Profiles = Profiles {
        domain: true,
        private: true,
        public: true,
    };
    /// The Private profile only.
    pub const PRIVATE: Profiles = Profiles {
        domain: false,
        private: true,
        public: false,
    };
}

/// The protocol a rule is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// Every protocol.
    Any,
    /// TCP only.
    Tcp,
    /// Another IP protocol number.
    Other(i32),
}

/// A rule as Windows Firewall holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallRule {
    /// The program it applies to, if any.
    pub program: Option<String>,
    /// It is enabled.
    pub enabled: bool,
    /// It is for outbound traffic (else inbound).
    pub outbound: bool,
    /// It blocks (else allows).
    pub block: bool,
    /// The profiles it is on.
    pub profiles: Profiles,
    /// The protocol.
    pub protocol: Protocol,
    /// The local ports, as Windows Firewall writes them (`*` for any).
    pub local_ports: String,
    /// The remote addresses, as Windows Firewall writes them (`*` for any,
    /// `LocalSubnet` for the local subnet).
    pub remote_addresses: String,
    /// Edge traversal (reachable from outside the NAT, through Teredo).
    pub edge_traversal: bool,
}

impl FirewallRule {
    /// A workers' rule exactly as `add` makes it, for `program`.
    pub fn blocking(program: &Path) -> FirewallRule {
        FirewallRule {
            program: Some(program.display().to_string()),
            enabled: true,
            outbound: true,
            block: true,
            profiles: Profiles::ALL,
            protocol: Protocol::Any,
            local_ports: "*".into(),
            remote_addresses: "*".into(),
            edge_traversal: false,
        }
    }

    /// The server's rule exactly as `add` makes it, for `program` and `port`.
    pub fn phone_access(program: &Path, port: u16) -> FirewallRule {
        FirewallRule {
            program: Some(program.display().to_string()),
            enabled: true,
            outbound: false,
            block: false,
            profiles: Profiles::PRIVATE,
            protocol: Protocol::Tcp,
            local_ports: port.to_string(),
            remote_addresses: "LocalSubnet".into(),
            edge_traversal: false,
        }
    }

    /// The remote link's rule exactly as `add` makes it, for `program` and
    /// `port`.
    pub fn remote_link(program: &Path, port: u16) -> FirewallRule {
        FirewallRule {
            program: Some(program.display().to_string()),
            enabled: true,
            outbound: false,
            block: false,
            profiles: Profiles::ALL,
            protocol: Protocol::Other(UDP),
            local_ports: port.to_string(),
            remote_addresses: "*".into(),
            edge_traversal: false,
        }
    }

    /// `expected` exactly as `add` makes it.
    pub fn expected(expected: &FenceRule) -> FirewallRule {
        match expected.group {
            RuleGroup::Workers => FirewallRule::blocking(&expected.program),
            RuleGroup::Phones => FirewallRule::phone_access(&expected.program, port_of(expected)),
            RuleGroup::Remote => FirewallRule::remote_link(&expected.program, port_of(expected)),
        }
    }
}

/// The port a phones' or the remote link's rule allows.
fn port_of(rule: &FenceRule) -> u16 {
    rule.port.unwrap_or(match rule.group {
        RuleGroup::Remote => REMOTE_PORT,
        _ => crate::listen::DEFAULT_LAN_PORT,
    })
}

/// Reads the PC's firewall rules by name.
pub trait FirewallRules: Send + Sync {
    /// The rule named `name`, if there is one.
    fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String>;

    /// The profiles of the networks this PC is on now; `None` when they
    /// can't be read.
    fn active_profiles(&self) -> Option<Profiles> {
        None
    }
}

/// Whether Windows has this PC on a Public network and on no Private or
/// domain one: the rule for phones is for the Private profile only, so
/// phones can't connect even with every rule in place
/// (`worker-protocol.md`, "The firewall rules").
pub fn public_only(active: Option<Profiles>) -> bool {
    active.is_some_and(|p| p.public && !p.private && !p.domain)
}

/// Rules held in memory (tests).
#[derive(Clone, Debug, Default)]
pub struct FixedRules(pub Vec<(String, FirewallRule)>);

impl FixedRules {
    /// Every rule of `list`, in place.
    pub fn all(list: &[FenceRule]) -> FixedRules {
        FixedRules(
            list.iter()
                .map(|r| (r.name.clone(), FirewallRule::expected(r)))
                .collect(),
        )
    }
}

impl FirewallRules for FixedRules {
    fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String> {
        Ok(self
            .0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| r.clone()))
    }
}

/// A path as Windows compares it: case aside, either separator, without
/// the `\\?\` prefix.
fn comparable(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    path.replace('/', "\\").to_lowercase()
}

/// Whether `a` and `b` name the same program.
pub fn same_program(a: &str, b: &Path) -> bool {
    comparable(a) == comparable(&b.display().to_string())
}

/// Why `found` is not `expected` as `add` makes it, or `None` when it is.
pub fn rule_problem(expected: &FenceRule, found: Option<&FirewallRule>) -> Option<String> {
    let Some(rule) = found else {
        return Some(format!("{}: missing", expected.name));
    };
    let mut wrong = Vec::new();
    if !rule
        .program
        .as_deref()
        .is_some_and(|p| same_program(p, &expected.program))
    {
        wrong.push("names another program".to_owned());
    }
    let checks: Vec<(bool, String)> = match expected.group {
        RuleGroup::Workers => vec![
            (rule.enabled, "is disabled".into()),
            (rule.outbound, "is not outbound".into()),
            (rule.block, "does not block".into()),
            (
                rule.profiles == Profiles::ALL,
                "is not on every profile".into(),
            ),
            (
                rule.protocol == Protocol::Any,
                "is not for every protocol".into(),
            ),
            (
                any_address(&rule.remote_addresses),
                "is not for every remote address".into(),
            ),
        ],
        RuleGroup::Phones => {
            let port = port_of(expected);
            vec![
                (rule.enabled, "is disabled".into()),
                (!rule.outbound, "is not inbound".into()),
                (!rule.block, "does not allow".into()),
                (
                    rule.profiles.private,
                    "is not on the private profile".into(),
                ),
                (!rule.profiles.public, "is on the public profile".into()),
                (!rule.profiles.domain, "is on the domain profile".into()),
                (rule.protocol == Protocol::Tcp, "is not for TCP only".into()),
                (
                    rule.local_ports.trim() == port.to_string(),
                    format!("is not for port {port} only"),
                ),
                (
                    rule.remote_addresses
                        .trim()
                        .eq_ignore_ascii_case("LocalSubnet"),
                    "is not for the local subnet only".into(),
                ),
                (!rule.edge_traversal, "allows edge traversal".into()),
            ]
        }
        RuleGroup::Remote => {
            let port = port_of(expected);
            vec![
                (rule.enabled, "is disabled".into()),
                (!rule.outbound, "is not inbound".into()),
                (!rule.block, "does not allow".into()),
                (
                    rule.profiles == Profiles::ALL,
                    "is not on every profile".into(),
                ),
                (
                    rule.protocol == Protocol::Other(UDP),
                    "is not for UDP only".into(),
                ),
                (
                    rule.local_ports.trim() == port.to_string(),
                    format!("is not for port {port} only"),
                ),
            ]
        }
    };
    wrong.extend(checks.into_iter().filter(|(ok, _)| !ok).map(|(_, w)| w));
    (!wrong.is_empty()).then(|| format!("{}: {}", expected.name, wrong.join(", ")))
}

/// Whether Windows Firewall's remote addresses mean every address.
fn any_address(remote: &str) -> bool {
    let remote = remote.trim();
    remote.is_empty() || remote == "*"
}

/// Check that each of `programs` has its rule of `list` in place. `Err`
/// lists every problem; a program the list does not hold is one.
pub fn check_programs(
    list: &[FenceRule],
    programs: &[PathBuf],
    rules: &dyn FirewallRules,
) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    for program in programs {
        let Some(expected) = list
            .iter()
            .find(|r| same_program(&r.program.display().to_string(), program))
        else {
            problems.push(format!("{}: no rule covers it", program.display()));
            continue;
        };
        match rules.rule(&expected.name) {
            Ok(found) => problems.extend(rule_problem(expected, found.as_ref())),
            Err(e) => problems.push(format!("{}: cannot be read: {e}", expected.name)),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// Check every rule of `list`.
pub fn check_list(list: &[FenceRule], rules: &dyn FirewallRules) -> Result<(), Vec<String>> {
    let programs: Vec<PathBuf> = list.iter().map(|r| r.program.clone()).collect();
    check_programs(list, &programs, rules)
}

/// Every `.exe` directly in `dir` (the engine pack's programs folder).
pub fn programs_in(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    let mut found = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot list {}: {e}", dir.display()))?
            .path();
        if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
        {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// How the host makes sure a worker has no network.
#[derive(Clone)]
pub enum NetworkFence {
    /// No firewall check: Linux and macOS (development and CI), and tests
    /// whose worker is not an installed program.
    Unchecked,
    /// Windows Firewall's rules of the install in `install_dir`.
    Firewall {
        /// The install folder.
        install_dir: PathBuf,
        /// Reads the rules.
        rules: Arc<dyn FirewallRules>,
    },
}

impl NetworkFence {
    /// The fence of the install in `install_dir`: the firewall on Windows,
    /// none elsewhere.
    pub fn for_install(install_dir: &Path) -> NetworkFence {
        #[cfg(windows)]
        {
            NetworkFence::Firewall {
                install_dir: install_dir.to_owned(),
                rules: Arc::new(super::firewall_windows::WindowsFirewall),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = install_dir;
            NetworkFence::Unchecked
        }
    }

    /// Check that `worker` and every program in `engine_programs_dir` (a
    /// photogrammetry run's) have their rules in place. Blocking: it reads
    /// the firewall. `Err` lists the problems, for the log.
    pub fn check(&self, worker: &Path, engine_programs_dir: Option<&Path>) -> Result<(), String> {
        let NetworkFence::Firewall { install_dir, rules } = self else {
            return Ok(());
        };
        let mut programs = vec![worker.to_owned()];
        if let Some(dir) = engine_programs_dir {
            programs.extend(programs_in(dir)?);
        }
        check_programs(&rule_list(install_dir), &programs, rules.as_ref())
            .map_err(|problems| problems.join("; "))
    }
}

// ------------------------------------------------------------ the status

/// A rule's state, for the tray (`desktop-app.md`, Home > This PC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleState {
    /// Present and exactly as `add` makes it.
    InPlace,
    /// No rule has its name.
    Missing,
    /// A rule has its name but differs (the problem says how).
    Wrong,
    /// It could not be read (not Windows, or the firewall did not answer).
    Unchecked,
}

/// One rule's state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleStatus {
    /// The rule's name.
    pub name: String,
    /// What it does.
    pub group: RuleGroup,
    /// In place, missing, wrong or not checkable.
    pub state: RuleState,
    /// Why it is not in place, if it is not (for the log and Diagnostics).
    pub problem: Option<String>,
}

/// Every rule's state: what `refab-api firewall status` prints, as one
/// line of JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallStatus {
    /// Each rule of the list, in its order.
    pub rules: Vec<RuleStatus>,
    /// Windows has this PC on a Public network only ([`public_only`]).
    #[serde(default)]
    pub public_network: bool,
}

/// The state of each rule of `list`, read through `rules`; with `Err` (no
/// firewall to read) every rule is [`RuleState::Unchecked`] with that
/// reason.
pub fn firewall_status(
    list: &[FenceRule],
    rules: Result<&dyn FirewallRules, String>,
) -> FirewallStatus {
    let state_of = |expected: &FenceRule| -> (RuleState, Option<String>) {
        let rules = match &rules {
            Ok(r) => *r,
            Err(why) => return (RuleState::Unchecked, Some(why.clone())),
        };
        match rules.rule(&expected.name) {
            Err(e) => (
                RuleState::Unchecked,
                Some(format!("{}: cannot be read: {e}", expected.name)),
            ),
            Ok(None) => (
                RuleState::Missing,
                Some(format!("{}: missing", expected.name)),
            ),
            Ok(Some(found)) => match rule_problem(expected, Some(&found)) {
                None => (RuleState::InPlace, None),
                Some(p) => (RuleState::Wrong, Some(p)),
            },
        }
    };
    let public_network = rules
        .as_ref()
        .is_ok_and(|r| public_only(r.active_profiles()));
    FirewallStatus {
        public_network,
        rules: list
            .iter()
            .map(|r| {
                let (state, problem) = state_of(r);
                RuleStatus {
                    name: r.name.clone(),
                    group: r.group,
                    state,
                    problem,
                }
            })
            .collect(),
    }
}

// ------------------------------------------------------------ adding and removing

/// The `netsh` arguments (after `netsh`) that remove a rule by name.
pub fn delete_args(rule: &FenceRule) -> String {
    format!("advfirewall firewall delete rule name=\"{}\"", rule.name)
}

/// The `netsh` arguments (after `netsh`) that add a rule.
pub fn add_args(rule: &FenceRule) -> String {
    match rule.group {
        RuleGroup::Workers => format!(
            "advfirewall firewall add rule name=\"{}\" dir=out action=block enable=yes profile=any protocol=any program=\"{}\" description=\"Refab's Photos to CAD workers never use the network.\"",
            rule.name,
            rule.program.display()
        ),
        // Private only, never Public or Domain; the local subnet only; no
        // edge traversal (ADR-0048, CLAUDE.md rule 4).
        RuleGroup::Phones => format!(
            "advfirewall firewall add rule name=\"{}\" dir=in action=allow enable=yes profile=private protocol=TCP localport={} remoteip=localsubnet edge=no program=\"{}\" description=\"Phones paired with Refab reach this PC on your private network only.\"",
            rule.name,
            port_of(rule),
            rule.program.display()
        ),
        // Every profile: the link works whatever Windows calls the network;
        // nothing answers on the port while the link is off (ADR-0058).
        RuleGroup::Remote => format!(
            "advfirewall firewall add rule name=\"{}\" dir=in action=allow enable=yes profile=any protocol=UDP localport={} program=\"{}\" description=\"Phones paired with Refab reach this PC away from home; nothing answers while Reach from anywhere is off.\"",
            rule.name,
            port_of(rule),
            rule.program.display()
        ),
    }
}

/// Whether a rule can be passed to `netsh` safely: no quote in its name or
/// program (Windows paths never hold one).
pub fn quotable(rule: &FenceRule) -> bool {
    !rule.name.contains('"') && !rule.program.display().to_string().contains('"')
}

/// Runs `netsh`.
pub trait Netsh {
    /// Run `netsh` with `args`; `Err` when it fails.
    fn run(&self, args: &str) -> Result<(), String>;
}

/// Remove every rule of `list` by name (a rule that is not there is not an
/// error).
pub fn remove_rules(list: &[FenceRule], netsh: &dyn Netsh) -> Result<(), String> {
    for rule in list {
        if !quotable(rule) {
            return Err(format!("{} cannot be passed to netsh", rule.name));
        }
        // netsh fails when no rule has the name: that is the goal.
        let _ = netsh.run(&delete_args(rule));
    }
    Ok(())
}

/// Replace every rule of `list`: remove each by name, then add it.
pub fn add_rules(list: &[FenceRule], netsh: &dyn Netsh) -> Result<(), String> {
    remove_rules(list, netsh)?;
    for rule in list {
        netsh
            .run(&add_args(rule))
            .map_err(|e| format!("{}: {e}", rule.name))?;
    }
    Ok(())
}

/// The install folder: the one holding this program.
fn this_install() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    exe.parent()
        .map(Path::to_owned)
        .ok_or_else(|| "this program has no folder".into())
}

/// `refab-api firewall <add | remove | check | present | status>` for the
/// install this program is in (never a folder it is given), over
/// [`install_rules`]. `Err` makes the program exit 1. `status` prints
/// [`FirewallStatus`] as one line of JSON on standard output and exits 0
/// on every platform (off Windows, every rule is not checkable).
pub fn command(args: &[&str]) -> Result<(), String> {
    let list = install_rules(&this_install()?);
    if args == ["status"] {
        let rules = system_rules();
        let rules = match &rules {
            Ok(r) => Ok(r as &dyn FirewallRules),
            Err(e) => Err(e.clone()),
        };
        println!("{}", status_line(&firewall_status(&list, rules))?);
        return Ok(());
    }
    run_command(args, &list, &system_rules()?, &*system_netsh()?)
}

/// [`FirewallStatus`] as the one line `status` prints.
pub fn status_line(status: &FirewallStatus) -> Result<String, String> {
    serde_json::to_string(status).map_err(|e| format!("the status: {e}"))
}

/// [`command`] over `list`, `rules` and `netsh`.
pub fn run_command(
    args: &[&str],
    list: &[FenceRule],
    rules: &dyn FirewallRules,
    netsh: &dyn Netsh,
) -> Result<(), String> {
    let required = required_rules(list);
    let report = |r: Result<(), Vec<String>>| {
        r.map_err(|problems| {
            format!(
                "{} of {} firewall rules are not in place: {}",
                problems.len(),
                required.len(),
                problems.join("; ")
            )
        })
    };
    match args {
        ["add"] => {
            add_rules(list, netsh)?;
            report(check_list(&required, rules))
        }
        ["remove"] => remove_rules(list, netsh),
        ["check"] => report(check_list(&required, rules)),
        ["present"] => {
            for rule in list {
                if rules.rule(&rule.name)?.is_some() {
                    return Ok(());
                }
            }
            Err("none of the firewall rules exist".into())
        }
        ["status"] => status_line(&firewall_status(list, Ok(rules))).map(drop),
        other => Err(format!(
            "unknown options {other:?}; use firewall add, remove, check, present or status"
        )),
    }
}

#[cfg(windows)]
fn system_rules() -> Result<super::firewall_windows::WindowsFirewall, String> {
    Ok(super::firewall_windows::WindowsFirewall)
}

#[cfg(windows)]
fn system_netsh() -> Result<Box<dyn Netsh>, String> {
    Ok(Box::new(super::firewall_windows::SystemNetsh::new()?))
}

#[cfg(not(windows))]
fn system_rules() -> Result<FixedRules, String> {
    Err("Windows Firewall exists only on Windows".into())
}

#[cfg(not(windows))]
fn system_netsh() -> Result<Box<dyn Netsh>, String> {
    Err("Windows Firewall exists only on Windows".into())
}

#[cfg(test)]
mod tests;
