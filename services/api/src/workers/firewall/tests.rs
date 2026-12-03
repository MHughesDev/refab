//! The workers' firewall rules (P1-22): the list from an install folder, the
//! check for each way a rule can be wrong, the `netsh` commands, and
//! `refab-api firewall …`, against rules held in memory.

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
    ] {
        assert!(hooks.contains(needed), "hooks.nsh lacks {needed}");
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
            Box::new(|r| r.all_profiles = false),
        ),
        (
            "is not for every protocol",
            Box::new(|r| r.any_protocol = false),
        ),
        (
            "is not for every remote address",
            Box::new(|r| r.any_remote = false),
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
            rules.push((rule.name.clone(), FirewallRule::blocking(&rule.program)));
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
