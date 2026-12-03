//! The workers' firewall rules (`worker-protocol.md`, "No network" and "The
//! firewall rules"; ADR-0032; P1-22): one outbound block rule per program
//! the workers run, named after the program's path in the install folder.
//!
//! - [`rule_list`]: the rules for an install folder: the workers' Python and
//!   every program `tools/engine-pack/pack.toml` lists, whether or not the
//!   engine pack is installed yet.
//! - [`NetworkFence`]: the host's check before a run, over
//!   [`FirewallRules`] (Windows Firewall on Windows, rules in memory in
//!   tests), so the logic is tested on every platform.
//! - [`command`]: `refab-api firewall add | remove | check | present`, which
//!   the installer's hooks run (`apps/bridge/src-tauri/windows/hooks.nsh`).
//!   `add` and `remove` need an administrator; `check` and `present` do not.

use std::path::{Path, PathBuf};
use std::sync::Arc;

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

/// One rule of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceRule {
    /// The rule's name (`Refab worker network block: workers\python\python.exe`).
    pub name: String,
    /// The program it blocks (absolute).
    pub program: PathBuf,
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

/// A rule as Windows Firewall holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallRule {
    /// The program it applies to, if any.
    pub program: Option<String>,
    /// It is enabled.
    pub enabled: bool,
    /// It is for outbound traffic.
    pub outbound: bool,
    /// It blocks.
    pub block: bool,
    /// On the domain, private and public profiles.
    pub all_profiles: bool,
    /// For every protocol.
    pub any_protocol: bool,
    /// For every remote address.
    pub any_remote: bool,
}

impl FirewallRule {
    /// A rule exactly as `add` makes it, for `program`.
    pub fn blocking(program: &Path) -> FirewallRule {
        FirewallRule {
            program: Some(program.display().to_string()),
            enabled: true,
            outbound: true,
            block: true,
            all_profiles: true,
            any_protocol: true,
            any_remote: true,
        }
    }
}

/// Reads the PC's firewall rules by name.
pub trait FirewallRules: Send + Sync {
    /// The rule named `name`, if there is one.
    fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String>;
}

/// Rules held in memory (tests).
#[derive(Clone, Debug, Default)]
pub struct FixedRules(pub Vec<(String, FirewallRule)>);

impl FixedRules {
    /// Every rule of `list`, in place.
    pub fn all(list: &[FenceRule]) -> FixedRules {
        FixedRules(
            list.iter()
                .map(|r| (r.name.clone(), FirewallRule::blocking(&r.program)))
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

/// Why `found` does not block `expected.program`, or `None` when it does.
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
        wrong.push("names another program");
    }
    for (ok, what) in [
        (rule.enabled, "is disabled"),
        (rule.outbound, "is not outbound"),
        (rule.block, "does not block"),
        (rule.all_profiles, "is not on every profile"),
        (rule.any_protocol, "is not for every protocol"),
        (rule.any_remote, "is not for every remote address"),
    ] {
        if !ok {
            wrong.push(what);
        }
    }
    (!wrong.is_empty()).then(|| format!("{}: {}", expected.name, wrong.join(", ")))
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

// ------------------------------------------------------------ adding and removing

/// The `netsh` arguments (after `netsh`) that remove a rule by name.
pub fn delete_args(rule: &FenceRule) -> String {
    format!("advfirewall firewall delete rule name=\"{}\"", rule.name)
}

/// The `netsh` arguments (after `netsh`) that add a rule.
pub fn add_args(rule: &FenceRule) -> String {
    format!(
        "advfirewall firewall add rule name=\"{}\" dir=out action=block enable=yes profile=any protocol=any program=\"{}\" description=\"Refab's Photos to CAD workers never use the network.\"",
        rule.name,
        rule.program.display()
    )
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

/// `refab-api firewall <add | remove | check | present>` for the install
/// this program is in (never a folder it is given). `Err` makes the
/// program exit 1.
pub fn command(args: &[&str]) -> Result<(), String> {
    let list = rule_list(&this_install()?);
    run_command(args, &list, &system_rules()?, &*system_netsh()?)
}

/// [`command`] over `list`, `rules` and `netsh`.
pub fn run_command(
    args: &[&str],
    list: &[FenceRule],
    rules: &dyn FirewallRules,
    netsh: &dyn Netsh,
) -> Result<(), String> {
    let report = |r: Result<(), Vec<String>>| {
        r.map_err(|problems| {
            format!(
                "{} of {} firewall rules are not in place: {}",
                problems.len(),
                list.len(),
                problems.join("; ")
            )
        })
    };
    match args {
        ["add"] => {
            add_rules(list, netsh)?;
            report(check_list(list, rules))
        }
        ["remove"] => remove_rules(list, netsh),
        ["check"] => report(check_list(list, rules)),
        ["present"] => {
            for rule in list {
                if rules.rule(&rule.name)?.is_some() {
                    return Ok(());
                }
            }
            Err("none of the firewall rules exist".into())
        }
        other => Err(format!(
            "unknown options {other:?}; use firewall add, remove, check or present"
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
