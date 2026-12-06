//! The firewall rules (P1-22, G-03): the workers' list from an install
//! folder and the server's inbound rule, the check for each way a rule can
//! be wrong, the status, the `netsh` commands, and `refab-api firewall …`,
//! against rules held in memory.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;

fn install() -> PathBuf {
    PathBuf::from(r"C:\Users\Someone\AppData\Local\Refab")
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn rule_list_from_install_paths() {
    let list = rule_list(&install());
    assert_eq!(list.len(), 2 + 20);
    assert_eq!(
        list[0].name,
        r"Refab worker network block: workers\python\python.exe"
    );
    assert_eq!(list[0].program, install().join("workers/python/python.exe"));
    assert_eq!(
        list[1].name,
        r"Refab worker network block: workers\python\pythonw.exe"
    );
    let camera = list
        .iter()
        .find(|r| r.name.ends_with("aliceVision_cameraInit.exe"))
        .unwrap();
    assert_eq!(
        camera.name,
        r"Refab worker network block: engines\alicevision\bin\aliceVision_cameraInit.exe"
    );
    assert_eq!(
        camera.program,
        install().join("engines/alicevision/bin/aliceVision_cameraInit.exe")
    );
    // Every name is unique and starts with the prefix; another folder gives
    // the same names (an install moved is replaced by name).
    let mut names: Vec<&str> = list.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), list.len());
    assert!(list.iter().all(|r| r.name.starts_with(RULE_PREFIX)));
    let other = rule_list(Path::new(r"D:\Elsewhere"));
    assert!(other.iter().zip(&list).all(|(a, b)| a.name == b.name));
    assert!(other.iter().zip(&list).all(|(a, b)| a.program != b.program));
}

/// `ENGINE_PROGRAMS` is `tools/engine-pack/pack.toml`'s `programs`.
#[test]
fn engine_programs_are_pack_toml_programs() {
    let text = std::fs::read_to_string(repo().join("tools/engine-pack/pack.toml")).unwrap();
    let start = text
        .find("\nprograms = [")
        .expect("pack.toml lists programs");
    let rest = &text[start + 1..];
    let body = &rest[..rest.find("\n]").expect("the list ends")];
    let listed: Vec<&str> = body
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| l.starts_with('"'))
        .map(|l| l.trim_end_matches(',').trim_matches('"'))
        .collect();
    assert_eq!(listed, ENGINE_PROGRAMS);
}

/// The installer's hooks run only the commands `command` knows, and keep
/// the rules on an update.
#[test]
fn installer_hooks_use_the_firewall_commands() {
    let hooks =
        std::fs::read_to_string(repo().join("apps/bridge/src-tauri/windows/hooks.nsh")).unwrap();
    for needed in [
        "!macro NSIS_HOOK_POSTINSTALL",
        "!macro NSIS_HOOK_PREUNINSTALL",
        r#""$INSTDIR\refab-api.exe" firewall check"#,
        r#"ExecShellWait "runas" "$INSTDIR\refab-api.exe" "firewall add""#,
        r#""$INSTDIR\refab-api.exe" firewall present"#,
        r#"ExecShellWait "runas" "$INSTDIR\refab-api.exe" "firewall remove""#,
        "$UpdateMode <> 1",
        // A declined prompt (G-03): the one message names both effects and
        // the tray's Fix.
        "phones cannot connect to this PC, and designs and scans stay off",
        "press Fix in Refab",
    ] {
        assert!(hooks.contains(needed), "hooks.nsh lacks {needed}");
    }
    // The rule list is Rust's: the hooks never name a profile, port or rule.
    for never in ["profile=", "localport", "netsh", "Refab phone access"] {
        assert!(!hooks.contains(never), "hooks.nsh holds {never}");
    }
    let config =
        std::fs::read_to_string(repo().join("apps/bridge/src-tauri/tauri.conf.json")).unwrap();
    assert!(config.contains(r#""installerHooks": "windows/hooks.nsh""#));
}

fn in_place(list: &[FenceRule]) -> FixedRules {
    FixedRules::all(list)
}

#[test]
fn check_passes_with_every_rule_in_place() {
    let list = rule_list(&install());
    assert_eq!(check_list(&list, &in_place(&list)), Ok(()));
    // Case and separators aside, and the long-path prefix.
    let mut rules = in_place(&list);
    rules.0[0].1.program =
        Some(r"\\?\c:\users\someone\appdata\local\refab\WORKERS/python/PYTHON.EXE".into());
    assert_eq!(check_list(&list, &rules), Ok(()));
}

type Change = Box<dyn Fn(&mut FirewallRule)>;

#[test]
fn check_finds_each_wrong_rule() {
    let list = rule_list(&install());
    let python = &list[0];
    let cases: Vec<(&str, Change)> = vec![
        ("is disabled", Box::new(|r| r.enabled = false)),
        ("is not outbound", Box::new(|r| r.outbound = false)),
        ("does not block", Box::new(|r| r.block = false)),
        (
            "is not on every profile",
            Box::new(|r| r.profiles.public = false),
        ),
        (
            "is not on every profile",
            Box::new(|r| r.profiles = Profiles::PRIVATE),
        ),
        (
            "is not for every protocol",
            Box::new(|r| r.protocol = Protocol::Tcp),
        ),
        (
            "is not for every remote address",
            Box::new(|r| r.remote_addresses = "LocalSubnet".into()),
        ),
        (
            "names another program",
            Box::new(|r| r.program = Some(r"D:\Elsewhere\workers\python\python.exe".into())),
        ),
        ("names another program", Box::new(|r| r.program = None)),
    ];
    for (why, change) in cases {
        let mut rules = in_place(&list);
        change(&mut rules.0[0].1);
        let problems = check_list(&list, &rules).unwrap_err();
        assert_eq!(problems, vec![format!("{}: {why}", python.name)], "{why}");
    }
    // Two things wrong at once: both named.
    let mut rules = in_place(&list);
    rules.0[0].1.enabled = false;
    rules.0[0].1.block = false;
    assert_eq!(
        check_list(&list, &rules).unwrap_err(),
        vec![format!("{}: is disabled, does not block", python.name)]
    );
    // Missing altogether.
    let mut rules = in_place(&list);
    rules.0.remove(0);
    assert_eq!(
        check_list(&list, &rules).unwrap_err(),
        vec![format!("{}: missing", python.name)]
    );
    // None at all: every rule is named.
    assert_eq!(
        check_list(&list, &FixedRules::default()).unwrap_err().len(),
        list.len()
    );
}

struct Unreadable;

impl FirewallRules for Unreadable {
    fn rule(&self, _name: &str) -> Result<Option<FirewallRule>, String> {
        Err("access denied".into())
    }
}

#[test]
fn check_refuses_when_rules_cannot_be_read() {
    let list = rule_list(&install());
    let problems = check_list(&list[..1], &Unreadable).unwrap_err();
    assert_eq!(
        problems,
        vec![format!("{}: cannot be read: access denied", list[0].name)]
    );
}

#[test]
fn check_programs_refuses_a_program_no_rule_covers() {
    let list = rule_list(&install());
    let stray = install().join(r"engines\alicevision\bin\aliceVision_somethingNew.exe");
    let problems =
        check_programs(&list, std::slice::from_ref(&stray), &in_place(&list)).unwrap_err();
    assert_eq!(
        problems,
        vec![format!("{}: no rule covers it", stray.display())]
    );
}

fn temp_install(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "refab-fence-{tag}-{}-{}",
        std::process::id(),
        crate::ids::new_id("tst")
    ));
    std::fs::create_dir_all(dir.join("engines/alicevision/bin")).unwrap();
    dir
}

#[test]
fn fence_checks_the_worker_and_every_engine_program() {
    let dir = temp_install("fence");
    let bin = dir.join("engines/alicevision/bin");
    for p in [
        "aliceVision_cameraInit.exe",
        "aliceVision_meshing.EXE",
        "notes.txt",
        "x.dll",
    ] {
        std::fs::write(bin.join(p), b"").unwrap();
    }
    let list = rule_list(&dir);
    let fence = NetworkFence::Firewall {
        install_dir: dir.clone(),
        rules: Arc::new(in_place(&list)),
    };
    let python = dir.join("workers/python/python.exe");
    assert_eq!(fence.check(&python, None), Ok(()));
    assert_eq!(fence.check(&python, Some(&bin)), Ok(()));

    // A worker program elsewhere, an unlisted engine program, a rule gone.
    let err = fence.check(&dir.join("python.exe"), None).unwrap_err();
    assert!(err.contains("no rule covers it"), "{err}");
    std::fs::write(bin.join("aliceVision_extra.exe"), b"").unwrap();
    let err = fence.check(&python, Some(&bin)).unwrap_err();
    assert!(
        err.contains("aliceVision_extra.exe: no rule covers it"),
        "{err}"
    );
    std::fs::remove_file(bin.join("aliceVision_extra.exe")).unwrap();
    let mut rules = in_place(&list);
    rules
        .0
        .retain(|(n, _)| !n.ends_with("aliceVision_meshing.exe"));
    let fence = NetworkFence::Firewall {
        install_dir: dir.clone(),
        rules: Arc::new(rules),
    };
    assert_eq!(fence.check(&python, None), Ok(()));
    let err = fence.check(&python, Some(&bin)).unwrap_err();
    assert!(err.ends_with("aliceVision_meshing.exe: missing"), "{err}");
    // A programs folder that cannot be listed.
    assert!(fence.check(&python, Some(&dir.join("nowhere"))).is_err());
    assert_eq!(NetworkFence::Unchecked.check(&dir, None), Ok(()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn netsh_commands_are_exact() {
    let list = rule_list(&install());
    assert_eq!(
        delete_args(&list[0]),
        r#"advfirewall firewall delete rule name="Refab worker network block: workers\python\python.exe""#
    );
    assert_eq!(
        add_args(&list[0]),
        format!(
            r#"advfirewall firewall add rule name="Refab worker network block: workers\python\python.exe" dir=out action=block enable=yes profile=any protocol=any program="{}" description="Refab's Photos to CAD workers never use the network.""#,
            install()
                .join("workers")
                .join("python")
                .join("python.exe")
                .display()
        )
    );
    assert!(list.iter().all(quotable));
    let bad = FenceRule {
        name: "x".into(),
        program: PathBuf::from("C:\\a\"b.exe"),
        group: RuleGroup::Workers,
        port: None,
    };
    assert!(!quotable(&bad));
    assert!(remove_rules(&[bad], &FakeNetsh::default()).is_err());
}

/// A `netsh` that records its commands and keeps rules in memory.
#[derive(Default)]
struct FakeNetsh {
    list: Vec<FenceRule>,
    calls: Mutex<Vec<String>>,
    rules: Mutex<Vec<(String, FirewallRule)>>,
    fail_add: bool,
}

impl FakeNetsh {
    fn named(&self, args: &str) -> Option<FenceRule> {
        self.list
            .iter()
            .find(|r| args.contains(&format!("name=\"{}\"", r.name)))
            .cloned()
    }

    fn count(&self) -> usize {
        self.rules.lock().unwrap().len()
    }
}

impl Netsh for FakeNetsh {
    fn run(&self, args: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(args.to_owned());
        let rule = self.named(args).ok_or("unknown rule")?;
        let mut rules = self.rules.lock().unwrap();
        if args.contains(" delete rule ") {
            let before = rules.len();
            rules.retain(|(n, _)| *n != rule.name);
            if rules.len() == before {
                return Err("No rules match the specified criteria.".into());
            }
            Ok(())
        } else if self.fail_add {
            Err("The requested operation requires elevation.".into())
        } else {
            rules.push((rule.name.clone(), FirewallRule::expected(&rule)));
            Ok(())
        }
    }
}

impl FirewallRules for FakeNetsh {
    fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String> {
        Ok(self
            .rules
            .lock()
            .unwrap()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| r.clone()))
    }
}

#[test]
fn firewall_command_add_check_remove() {
    let list = rule_list(&install());
    let netsh = FakeNetsh {
        list: list.clone(),
        ..FakeNetsh::default()
    };
    assert!(run_command(&["check"], &list, &netsh, &netsh).is_err());
    assert!(run_command(&["present"], &list, &netsh, &netsh).is_err());

    run_command(&["add"], &list, &netsh, &netsh).unwrap();
    // Each rule removed by name first, then added: idempotent.
    let calls = netsh.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2 * list.len());
    assert!(
        calls[..list.len()]
            .iter()
            .all(|c| c.contains(" delete rule "))
    );
    assert!(calls[list.len()..].iter().all(|c| c.contains(" add rule ")));
    run_command(&["add"], &list, &netsh, &netsh).unwrap();
    assert_eq!(netsh.count(), list.len());
    run_command(&["check"], &list, &netsh, &netsh).unwrap();
    run_command(&["present"], &list, &netsh, &netsh).unwrap();

    // Moved to another folder: the same names, replaced.
    let moved = rule_list(Path::new(r"D:\Refab"));
    let err = run_command(&["check"], &moved, &netsh, &netsh).unwrap_err();
    assert!(
        err.starts_with("22 of 22 firewall rules are not in place"),
        "{err}"
    );
    let netsh_moved = FakeNetsh {
        list: moved.clone(),
        rules: Mutex::new(netsh.rules.lock().unwrap().clone()),
        ..FakeNetsh::default()
    };
    run_command(&["add"], &moved, &netsh_moved, &netsh_moved).unwrap();
    assert_eq!(netsh_moved.count(), moved.len());

    run_command(&["remove"], &list, &netsh, &netsh).unwrap();
    assert_eq!(netsh.count(), 0);
    // Removing again is not an error.
    run_command(&["remove"], &list, &netsh, &netsh).unwrap();
    assert!(run_command(&["present"], &list, &netsh, &netsh).is_err());
    assert!(run_command(&["frobnicate"], &list, &netsh, &netsh).is_err());
    assert!(run_command(&[], &list, &netsh, &netsh).is_err());
}

#[test]
fn firewall_command_add_fails_without_an_administrator() {
    let list = rule_list(&install());
    let netsh = FakeNetsh {
        list: list.clone(),
        fail_add: true,
        ..FakeNetsh::default()
    };
    let err = run_command(&["add"], &list, &netsh, &netsh).unwrap_err();
    assert!(err.contains("requires elevation"), "{err}");
}

// ------------------------------------------------------------ the server's rule (G-03)

/// The server's inbound rule (ADR-0048): `refab-api.exe` in the install
/// folder, inbound TCP on the local-network listener's port, allowed on the
/// Private profile only, from the local subnet only, without edge
/// traversal; never Public or Domain (CLAUDE.md rule 4). Any other shape is
/// not in place.
#[test]
fn server_rule_is_private_profile_local_subnet_only() {
    let rule = server_rule(&install());
    assert_eq!(rule.name, "Refab phone access: refab-api.exe");
    assert_eq!(rule.program, install().join("refab-api.exe"));
    assert_eq!(rule.group, RuleGroup::Phones);
    assert_eq!(rule.port, Some(crate::listen::DEFAULT_LAN_PORT));
    assert_eq!(rule.port, Some(47101));
    assert!(quotable(&rule));

    // Exactly the netsh command: inbound allow, TCP, the port, Private,
    // the local subnet, no edge traversal, this program.
    let args = add_args(&rule);
    assert_eq!(
        args,
        format!(
            r#"advfirewall firewall add rule name="Refab phone access: refab-api.exe" dir=in action=allow enable=yes profile=private protocol=TCP localport=47101 remoteip=localsubnet edge=no program="{}" description="Phones paired with Refab reach this PC on your private network only.""#,
            install().join("refab-api.exe").display()
        )
    );
    for never in [
        "public",
        "domain",
        "profile=any",
        "remoteip=any",
        "edge=yes",
        "dir=out",
    ] {
        assert!(!args.contains(never), "{never} in {args}");
    }
    assert_eq!(
        delete_args(&rule),
        r#"advfirewall firewall delete rule name="Refab phone access: refab-api.exe""#
    );

    // As netsh makes it, it is in place; also with Windows' spelling.
    let made = FirewallRule::expected(&rule);
    assert_eq!(
        made,
        FirewallRule::phone_access(&install().join("refab-api.exe"), 47101)
    );
    assert_eq!(made.profiles, Profiles::PRIVATE);
    assert_eq!(rule_problem(&rule, Some(&made)), None);
    let mut spelled = made.clone();
    spelled.remote_addresses = "localsubnet".into();
    spelled.program = Some(r"\\?\c:\users\someone\appdata\local\refab\REFAB-API.EXE".into());
    assert_eq!(rule_problem(&rule, Some(&spelled)), None);

    // Each way it can be wrong is named.
    let cases: Vec<(&str, Change)> = vec![
        ("is disabled", Box::new(|r| r.enabled = false)),
        ("is not inbound", Box::new(|r| r.outbound = true)),
        ("does not allow", Box::new(|r| r.block = true)),
        (
            "is on the public profile",
            Box::new(|r| r.profiles.public = true),
        ),
        (
            "is on the domain profile",
            Box::new(|r| r.profiles.domain = true),
        ),
        (
            "is not on the private profile",
            Box::new(|r| r.profiles.private = false),
        ),
        (
            "is on the public profile, is on the domain profile",
            Box::new(|r| r.profiles = Profiles::ALL),
        ),
        (
            "is not for TCP only",
            Box::new(|r| r.protocol = Protocol::Any),
        ),
        (
            "is not for TCP only",
            Box::new(|r| r.protocol = Protocol::Other(17)),
        ),
        (
            "is not for port 47101 only",
            Box::new(|r| r.local_ports = "*".into()),
        ),
        (
            "is not for port 47101 only",
            Box::new(|r| r.local_ports = "47101,445".into()),
        ),
        (
            "is not for the local subnet only",
            Box::new(|r| r.remote_addresses = "*".into()),
        ),
        (
            "is not for the local subnet only",
            Box::new(|r| r.remote_addresses = "LocalSubnet,8.8.8.8".into()),
        ),
        (
            "allows edge traversal",
            Box::new(|r| r.edge_traversal = true),
        ),
        (
            "names another program",
            Box::new(|r| r.program = Some(r"D:\Elsewhere\refab-api.exe".into())),
        ),
        ("names another program", Box::new(|r| r.program = None)),
    ];
    for (why, change) in cases {
        let mut found = made.clone();
        change(&mut found);
        assert_eq!(
            rule_problem(&rule, Some(&found)),
            Some(format!("{}: {why}", rule.name)),
            "{why}"
        );
    }
    assert_eq!(
        rule_problem(&rule, None),
        Some(format!("{}: missing", rule.name))
    );

    // A workers' rule is never the server's shape, and the other way round.
    let worker = &rule_list(&install())[0];
    assert!(
        rule_problem(
            worker,
            Some(&FirewallRule::phone_access(&worker.program, 47101))
        )
        .is_some()
    );
    assert!(rule_problem(&rule, Some(&FirewallRule::blocking(&rule.program))).is_some());

    // The install's list is the workers' rules, the remote link's, then the
    // server's; the workers' list (the fence's) holds neither.
    let all = install_rules(&install());
    assert_eq!(all.len(), rule_list(&install()).len() + 2);
    assert_eq!(all.last(), Some(&rule));
    assert!(
        rule_list(&install())
            .iter()
            .all(|r| r.group == RuleGroup::Workers)
    );
    let mut names: Vec<&str> = all.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len());
}

/// `refab-api firewall status`: each rule of the list in place, missing,
/// wrong (with why) or not checkable, as one line of JSON the tray reads.
#[test]
fn firewall_status_reports_each_rule() {
    let list = install_rules(&install());
    let server = list.last().unwrap().clone();

    // Every rule in place.
    let status = firewall_status(&list, Ok(&in_place(&list)));
    assert_eq!(status.rules.len(), list.len());
    for (r, expected) in status.rules.iter().zip(&list) {
        assert_eq!(r.name, expected.name);
        assert_eq!(r.group, expected.group);
        assert_eq!(r.state, RuleState::InPlace, "{}", r.name);
        assert_eq!(r.problem, None);
    }

    // The server's rule missing, one worker rule wrong: each named.
    let mut rules = in_place(&list);
    rules.0.retain(|(n, _)| *n != server.name);
    rules.0[1].1.enabled = false;
    let status = firewall_status(&list, Ok(&rules));
    let last = status.rules.last().unwrap();
    assert_eq!(last.group, RuleGroup::Phones);
    assert_eq!(last.state, RuleState::Missing);
    assert_eq!(
        last.problem.as_deref(),
        Some(&*format!("{}: missing", server.name))
    );
    assert_eq!(status.rules[1].state, RuleState::Wrong);
    assert_eq!(
        status.rules[1].problem.as_deref(),
        Some(&*format!("{}: is disabled", list[1].name))
    );
    let in_place_count = status
        .rules
        .iter()
        .filter(|r| r.state == RuleState::InPlace)
        .count();
    assert_eq!(in_place_count, list.len() - 2);

    // The server's rule on Public too: wrong, never in place.
    let mut rules = in_place(&list);
    rules.0.last_mut().unwrap().1.profiles.public = true;
    let status = firewall_status(&list, Ok(&rules));
    assert_eq!(status.rules.last().unwrap().state, RuleState::Wrong);

    // Rules that cannot be read, and no firewall at all: not checkable.
    let status = firewall_status(&list, Ok(&Unreadable));
    assert!(status.rules.iter().all(|r| r.state == RuleState::Unchecked));
    assert!(
        status.rules[0]
            .problem
            .as_deref()
            .unwrap()
            .ends_with("cannot be read: access denied")
    );
    let status = firewall_status(&list, Err("Windows Firewall exists only on Windows".into()));
    assert!(status.rules.iter().all(|r| r.state == RuleState::Unchecked
        && r.problem.as_deref() == Some("Windows Firewall exists only on Windows")));

    // The line `status` prints: JSON with snake_case states and groups,
    // which reads back the same.
    let mut rules = in_place(&list);
    rules.0.retain(|(n, _)| *n != server.name);
    let status = firewall_status(&list, Ok(&rules));
    let line = status_line(&status).unwrap();
    assert!(!line.contains('\n'));
    let json: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(json["rules"][0]["state"], "in_place");
    assert_eq!(json["rules"][0]["group"], "workers");
    assert_eq!(json["rules"][list.len() - 1]["state"], "missing");
    assert_eq!(json["rules"][list.len() - 1]["group"], "phones");
    assert_eq!(
        json["rules"][list.len() - 1]["name"],
        "Refab phone access: refab-api.exe"
    );
    let back: FirewallStatus = serde_json::from_str(&line).unwrap();
    assert_eq!(back, status);

    // Through the command, too (it needs no administrator).
    let netsh = FakeNetsh {
        list: list.clone(),
        ..FakeNetsh::default()
    };
    run_command(&["status"], &list, &netsh, &netsh).unwrap();
}

/// `add`, `check` and `remove` over the install's whole list: the server's
/// rule is added, checked and removed with the workers' rules, in the one
/// administrator prompt.
#[test]
fn firewall_command_covers_the_server_rule() {
    let list = install_rules(&install());
    let server = list.last().unwrap().clone();
    let netsh = FakeNetsh {
        list: list.clone(),
        ..FakeNetsh::default()
    };
    run_command(&["add"], &list, &netsh, &netsh).unwrap();
    assert_eq!(netsh.count(), list.len());
    assert_eq!(
        netsh.rule(&server.name).unwrap(),
        Some(FirewallRule::expected(&server))
    );
    let calls = netsh.calls.lock().unwrap().clone();
    assert!(calls.contains(&add_args(&server)));
    run_command(&["check"], &list, &netsh, &netsh).unwrap();

    // Only the server's rule gone: check fails naming it, present passes.
    netsh
        .rules
        .lock()
        .unwrap()
        .retain(|(n, _)| *n != server.name);
    let err = run_command(&["check"], &list, &netsh, &netsh).unwrap_err();
    assert_eq!(
        err,
        format!(
            "1 of {} firewall rules are not in place: {}: missing",
            list.len() - 1,
            server.name
        )
    );
    run_command(&["present"], &list, &netsh, &netsh).unwrap();
    run_command(&["add"], &list, &netsh, &netsh).unwrap();
    run_command(&["check"], &list, &netsh, &netsh).unwrap();

    run_command(&["remove"], &list, &netsh, &netsh).unwrap();
    assert_eq!(netsh.count(), 0);
    let calls = netsh.calls.lock().unwrap().clone();
    assert!(calls.contains(&delete_args(&server)));
}

// ------------------------------------------------------------ the remote link's rule (W-09)

/// The installer adds the remote link's rule with the others (ADR-0058):
/// `refab-api.exe` in the install folder, inbound UDP on 47102 only,
/// allowed on every profile (the tray's own switch makes the same rule).
#[test]
fn install_rules_include_the_remote_link_rule() {
    let all = install_rules(&install());
    let remote: Vec<&FenceRule> = all
        .iter()
        .filter(|r| r.group == RuleGroup::Remote)
        .collect();
    assert_eq!(remote.len(), 1);
    let rule = remote[0];
    assert_eq!(*rule, remote_rule(&install()));
    assert_eq!(rule.name, "Refab remote link: refab-api.exe");
    assert_eq!(rule.program, install().join("refab-api.exe"));
    assert_eq!(rule.port, Some(47102));
    assert_eq!(
        add_args(rule),
        format!(
            r#"advfirewall firewall add rule name="Refab remote link: refab-api.exe" dir=in action=allow enable=yes profile=any protocol=UDP localport=47102 program="{}" description="Phones paired with Refab reach this PC away from home; nothing answers while Reach from anywhere is off.""#,
            install().join("refab-api.exe").display()
        )
    );
    let made = FirewallRule::expected(rule);
    assert!(!made.outbound && !made.block && made.enabled && !made.edge_traversal);
    assert_eq!(made.profiles, Profiles::ALL);
    assert_eq!(made.protocol, Protocol::Other(UDP));
    assert_eq!(made.local_ports, "47102");
    assert_eq!(rule_problem(rule, Some(&made)), None);
    // TCP, another port or Private only is not the link's rule.
    let mut tcp = made.clone();
    tcp.protocol = Protocol::Tcp;
    assert!(rule_problem(rule, Some(&tcp)).unwrap().contains("UDP"));
    let mut port = made.clone();
    port.local_ports = "47101".into();
    assert!(rule_problem(rule, Some(&port)).is_some());
    let mut private = made;
    private.profiles = Profiles::PRIVATE;
    assert!(rule_problem(rule, Some(&private)).is_some());

    // `add` adds it with the others in the one prompt, `remove` removes it,
    // `status` reports it as the group `remote`.
    let netsh = FakeNetsh {
        list: all.clone(),
        ..FakeNetsh::default()
    };
    run_command(&["add"], &all, &netsh, &netsh).unwrap();
    assert_eq!(
        netsh.rule(&rule.name).unwrap(),
        Some(FirewallRule::expected(rule))
    );
    let status = firewall_status(&all, Ok(&netsh));
    let line = status_line(&status).unwrap();
    assert!(line.contains(r#""group":"remote""#), "{line}");
    run_command(&["remove"], &all, &netsh, &netsh).unwrap();
    assert_eq!(netsh.rule(&rule.name).unwrap(), None);
}

/// `check` (the installer's decision to ask for the prompt) needs only the
/// workers' and the phones' rules: a person who turned the link off, which
/// removes its rule, is not asked again at an update.
#[test]
fn check_needs_only_the_phones_and_workers_rules() {
    let all = install_rules(&install());
    let netsh = FakeNetsh {
        list: all.clone(),
        ..FakeNetsh::default()
    };
    run_command(&["add"], &all, &netsh, &netsh).unwrap();
    netsh
        .rules
        .lock()
        .unwrap()
        .retain(|(n, _)| n != REMOTE_RULE_NAME);
    run_command(&["check"], &all, &netsh, &netsh).unwrap();
    run_command(&["present"], &all, &netsh, &netsh).unwrap();
    let status = firewall_status(&all, Ok(&netsh));
    let remote = status
        .rules
        .iter()
        .find(|r| r.group == RuleGroup::Remote)
        .unwrap();
    assert_eq!(remote.state, RuleState::Missing);
    assert_eq!(required_rules(&all).len(), all.len() - 1);
    // A phones' rule missing still fails the check, counted over the
    // required rules.
    netsh
        .rules
        .lock()
        .unwrap()
        .retain(|(n, _)| n != SERVER_RULE_NAME);
    let err = run_command(&["check"], &all, &netsh, &netsh).unwrap_err();
    assert!(
        err.starts_with(&format!("1 of {} firewall rules", all.len() - 1)),
        "{err}"
    );
}

/// `refab-api firewall status`'s `public_network` (worker-protocol.md, "The
/// firewall rules"): a Public network only, with no Private or domain one,
/// keeps phones out whatever the rules.
#[test]
fn a_public_network_is_reported() {
    struct On(FixedRules, Option<Profiles>);
    impl FirewallRules for On {
        fn rule(&self, name: &str) -> Result<Option<FirewallRule>, String> {
            self.0.rule(name)
        }
        fn active_profiles(&self) -> Option<Profiles> {
            self.1
        }
    }
    let list = install_rules(&install());
    let on = |domain, private, public| {
        On(
            in_place(&list),
            Some(Profiles {
                domain,
                private,
                public,
            }),
        )
    };
    let status = firewall_status(&list, Ok(&on(false, false, true)));
    assert!(status.public_network);
    assert!(status.rules.iter().all(|r| r.state == RuleState::InPlace));
    let json: serde_json::Value = serde_json::from_str(&status_line(&status).unwrap()).unwrap();
    assert_eq!(json["public_network"], true);
    // A Private or domain network too: phones there can connect.
    assert!(!firewall_status(&list, Ok(&on(false, true, true))).public_network);
    assert!(!firewall_status(&list, Ok(&on(true, false, true))).public_network);
    assert!(!firewall_status(&list, Ok(&on(false, true, false))).public_network);
    // Not readable, or no firewall: false.
    assert!(!firewall_status(&list, Ok(&On(in_place(&list), None))).public_network);
    assert!(!firewall_status(&list, Err("no firewall".into())).public_network);
    // An older line without it reads as false.
    let old: FirewallStatus = serde_json::from_str(r#"{"rules":[]}"#).unwrap();
    assert!(!old.public_network);
}
