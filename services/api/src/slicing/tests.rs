//! Slicing (P1-10; job-lifecycle spec, "Slicing"): the pure parts (model
//! size and fit, the banner, the plan and its command line, the slicer's
//! figures) and the job hand-off through the real services, the database,
//! the policy, the Device Hub and a fake bridge, with an in-process
//! [`Runner`] standing in for the slicer process. The process itself (the
//! command line a real program receives, the time limit, crashes and
//! errors) is tested against the fake slicer binary in
//! `services/api/tests/slicing.rs`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use refab_config::Quality;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::locate::{self, SlicerKind};
use super::model::{self, Format, Size, Turn};
use super::plan::{self, Plan, RunPaths};
use super::run::{RunOutcome, RunSpec, Runner};
use super::*;
use crate::files::{FileKind, NewFile};
use crate::jobs::tests::{T, code, ender3, ender3_with};
use crate::jobs::{self, JobState, QueueJob};

// --- Models -------------------------------------------------------------------

/// A binary STL of one triangle per corner pair of a box `x × y × z` mm.
pub(crate) fn binary_stl(x: f32, y: f32, z: f32) -> Vec<u8> {
    let tris = [
        [[0.0, 0.0, 0.0], [x, 0.0, 0.0], [x, y, 0.0]],
        [[0.0, 0.0, z], [x, y, z], [0.0, y, z]],
    ];
    let mut b = vec![0u8; 80];
    b.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for t in tris {
        b.extend_from_slice(&[0u8; 12]);
        for v in t {
            for c in v {
                b.extend_from_slice(&f32::to_le_bytes(c));
            }
        }
        b.extend_from_slice(&[0u8; 2]);
    }
    b
}

fn ascii_stl(x: f64, y: f64, z: f64) -> Vec<u8> {
    format!(
        "solid cube\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {x} 0 0\nvertex {x} {y} {z}\nendloop\nendfacet\nendsolid cube\n"
    )
    .into_bytes()
}

fn three_mf(x: f64, y: f64, z: f64) -> Vec<u8> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts: zip::write::SimpleFileOptions = Default::default();
        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(b"<Types/>").unwrap();
        zip.start_file("3D/3dmodel.model", opts).unwrap();
        write!(
            zip,
            "<model><resources><object id=\"1\"><mesh><vertices>\
             <vertex x=\"-1\" y=\"2\" z=\"0\"/><vertex x=\"{}\" y=\"{}\" z=\"{z}\" />\
             </vertices></mesh></object></resources></model>",
            x - 1.0,
            y + 2.0
        )
        .unwrap();
        zip.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn model_size_of_stl_and_3mf() {
    let s = model::measure(Format::Stl, &binary_stl(20.0, 30.0, 40.0))
        .unwrap()
        .unwrap();
    assert_eq!((s.x, s.y, s.z), (20.0, 30.0, 40.0));
    let s = model::measure(Format::Stl, &ascii_stl(10.0, 5.0, 2.5))
        .unwrap()
        .unwrap();
    assert_eq!((s.x, s.y, s.z), (10.0, 5.0, 2.5));
    let s = model::measure(Format::ThreeMf, &three_mf(50.0, 60.0, 70.0))
        .unwrap()
        .unwrap();
    assert_eq!((s.x, s.y, s.z), (50.0, 60.0, 70.0));
    assert_eq!(
        model::measure(Format::Step, b"ISO-10303-21;").unwrap(),
        None
    );
    assert!(model::measure(Format::Stl, b"not a model").is_err());
    assert!(model::measure(Format::Stl, b"solid x\nendsolid x\n").is_err());
    assert!(model::measure(Format::ThreeMf, b"PK\x03\x04broken").is_err());
    assert_eq!(
        model::Format::detect("mesh", "a.3mf", b""),
        Some(Format::ThreeMf)
    );
    assert_eq!(
        model::Format::detect("mesh", "a.stl", b"solid"),
        Some(Format::Stl)
    );
    assert_eq!(
        model::Format::detect("cad", "a.step", b""),
        Some(Format::Step)
    );
    assert_eq!(model::Format::detect("gcode", "a.gcode", b""), None);
}

#[test]
fn model_fits_turned_by_90_degrees_or_not_at_all() {
    let v = [220.0, 220.0, 250.0];
    let size = |x, y, z| Size { x, y, z };
    assert_eq!(model::fit(size(100.0, 100.0, 100.0), v), Some(vec![]));
    assert_eq!(model::fit(size(220.0, 220.0, 250.0), v), Some(vec![]));
    // Too tall standing; fits lying down (turned about X).
    assert_eq!(model::fit(size(100.0, 10.0, 240.0), v), Some(vec![]));
    assert_eq!(model::fit(size(100.0, 240.0, 10.0), v), Some(vec![Turn::X]));
    assert_eq!(model::fit(size(240.0, 100.0, 10.0), v), Some(vec![Turn::Y]));
    // A long thin part that only fits upright.
    assert_eq!(model::fit(size(10.0, 245.0, 100.0), v), Some(vec![Turn::X]));
    assert_eq!(model::fit(size(300.0, 10.0, 10.0), v), None);
    assert_eq!(model::fit(size(230.0, 230.0, 230.0), v), None);
}

// --- Finding the slicer ---------------------------------------------------------

#[test]
fn slicer_identified_by_its_banner() {
    assert_eq!(
        locate::identify("PrusaSlicer-2.7.1+win64-202312121425 based on Slic3r (with GUI support)"),
        Some((SlicerKind::PrusaSlicer, "2.7.1+win64-202312121425".into()))
    );
    assert_eq!(
        locate::identify("OrcaSlicer-02.01.01:\nUsage: orca-slicer"),
        Some((SlicerKind::OrcaSlicer, "02.01.01".into()))
    );
    assert_eq!(
        locate::identify("OrcaSlicer\nUsage"),
        Some((SlicerKind::OrcaSlicer, "unknown".into()))
    );
    assert_eq!(locate::identify("Cura 5.7"), None);
    assert_eq!(locate::identify(""), None);
}

#[test]
fn slicer_looked_for_in_order() {
    let path = std::env::join_paths([
        PathBuf::from(if cfg!(windows) {
            r"C:\tools"
        } else {
            "/opt/tools"
        }),
        PathBuf::from("relative"),
    ])
    .unwrap()
    .into_string()
    .unwrap();
    let env = move |k: &str| match k {
        "ProgramFiles" => Some(r"C:\Program Files".to_owned()),
        "LOCALAPPDATA" => Some(r"C:\Users\me\AppData\Local".to_owned()),
        "PATH" => Some(path.clone()),
        _ => None,
    };
    let c = locate::candidates(&env);
    let names: Vec<String> = c
        .iter()
        .map(|(p, _)| p.to_string_lossy().into_owned())
        .collect();
    let hows: Vec<locate::How> = c.iter().map(|(_, h)| *h).collect();
    let folders = if cfg!(windows) { 4 } else { 0 };
    assert!(
        hows[..folders]
            .iter()
            .all(|h| *h == locate::How::InstallFolder)
    );
    assert!(hows[folders..].iter().all(|h| *h == locate::How::Path));
    if cfg!(windows) {
        assert_eq!(
            names,
            [
                r"C:\Program Files\OrcaSlicer\orca-slicer.exe",
                r"C:\Users\me\AppData\Local\Programs\OrcaSlicer\orca-slicer.exe",
                r"C:\Program Files\Prusa3D\PrusaSlicer\prusa-slicer-console.exe",
                r"C:\Users\me\AppData\Local\Programs\Prusa3D\PrusaSlicer\prusa-slicer-console.exe",
                r"C:\tools\orca-slicer.exe",
                r"C:\tools\prusa-slicer-console.exe",
                r"C:\tools\prusa-slicer.exe",
            ]
        );
    } else {
        // A relative PATH entry is never used.
        assert_eq!(
            names,
            [
                "/opt/tools/orca-slicer",
                "/opt/tools/OrcaSlicer",
                "/opt/tools/prusa-slicer",
                "/opt/tools/PrusaSlicer",
            ]
        );
    }
}

// --- The plan -------------------------------------------------------------------

fn ender3_view() -> refab_config::ResolvedPrinter {
    printer_view(ender3())
}

fn printer_view(settings: Value) -> refab_config::ResolvedPrinter {
    let layer = refab_config::Layer::from_map(
        refab_config::Scope::Printer,
        None,
        settings.as_object().unwrap().clone(),
    )
    .unwrap();
    let view = refab_config::LayerStack::new(vec![
        refab_config::Layer::new(refab_config::Scope::Install),
        refab_config::Layer::new(refab_config::Scope::Bridge),
        layer,
    ])
    .unwrap()
    .resolve()
    .view_json(refab_config::View::Printer);
    serde_json::from_value(view).unwrap()
}

fn pla_standard_plan(kind: SlicerKind, turns: Vec<Turn>) -> Plan {
    let (settings, warnings) = plan::settings(
        &ender3_view(),
        plan::material("pla").unwrap(),
        plan::quality(Quality::Standard),
    )
    .unwrap();
    Plan {
        slicer: kind,
        slicer_version: "2.8.1".into(),
        program: PathBuf::from("/opt/slicer"),
        format: Format::Stl,
        turns,
        quality: "standard".into(),
        profile: plan::profile_name(&settings, "standard"),
        settings,
        warnings,
    }
}

#[test]
fn plan_from_effective_profile() {
    let p = pla_standard_plan(SlicerKind::PrusaSlicer, vec![]);
    let s = &p.settings;
    assert_eq!((s.bed_x_mm, s.bed_y_mm, s.height_mm), (220.0, 220.0, 250.0));
    assert_eq!(s.nozzle_mm, 0.4);
    assert_eq!((s.layer_mm, s.first_layer_mm), (0.2, 0.2));
    assert_eq!((s.nozzle_c, s.bed_c), (210, 60));
    assert_eq!(s.material, "PLA");
    assert!(p.warnings.is_empty());
    assert_eq!(
        p.profile,
        "Refab: 220×220×250 mm, 0.4 mm nozzle, PLA standard"
    );
    // Refab's start G-code heats, homes and stays inside the bed.
    assert!(
        s.start_gcode
            .starts_with("G90\nM82\nM140 S60\nM104 S210\nG28\n")
    );
    assert!(!s.start_gcode.contains("G91") && !s.end_gcode.contains("G91"));
    let facts = jobs::gcode::read(format!("{}\n{}\n", s.start_gcode, s.end_gcode).as_bytes());
    let ext = facts.extents_mm.expect("absolute moves only");
    assert!(
        ext[0] <= 220.0 && ext[1] <= 220.0 && ext[2] <= 250.0,
        "{ext:?}"
    );

    // A mesh-levelled printer with a saved mesh loads it; ABL probes.
    let mesh = printer_view(ender3_with("capabilities.leveling", json!("mesh")));
    let (s, _) = plan::settings(
        &mesh,
        plan::material("PLA").unwrap(),
        plan::quality(Quality::Standard),
    )
    .unwrap();
    assert!(s.start_gcode.contains("\nG29\n"), "{}", s.start_gcode);
    // The person's own start G-code is used as it is.
    let own = printer_view(ender3_with("machine.start_gcode", json!("G28\nM420 S1")));
    let (s, _) = plan::settings(
        &own,
        plan::material("PETG").unwrap(),
        plan::quality(Quality::Draft),
    )
    .unwrap();
    assert_eq!(s.start_gcode, "G28\nM420 S1");
    assert_eq!((s.nozzle_c, s.bed_c, s.layer_mm), (240, 80, 0.28));
    // A 0.2 mm nozzle lowers a 0.28 mm layer, and says so.
    let small = printer_view(ender3_with("machine.nozzle_diameter_mm", json!(0.2)));
    let (s, w) = plan::settings(
        &small,
        plan::material("PLA").unwrap(),
        plan::quality(Quality::Draft),
    )
    .unwrap();
    assert_eq!(s.layer_mm, 0.15);
    assert_eq!(w.len(), 1);
    // Without a build volume or nozzle there is no plan.
    let mut bare = ender3();
    bare.as_object_mut()
        .unwrap()
        .remove("machine.build_volume_mm");
    assert!(
        plan::settings(
            &printer_view(bare),
            plan::material("PLA").unwrap(),
            plan::quality(Quality::Standard)
        )
        .is_err()
    );
    // Presets.
    assert!(plan::material("unobtainium").is_none());
    assert_eq!(plan::parse_quality("Fine"), Some(Quality::Fine));
    assert_eq!(plan::parse_quality("ultra"), None);
}

#[test]
fn prusaslicer_command_line_and_config() {
    let dir = Path::new("/run/job");
    let p = pla_standard_plan(SlicerKind::PrusaSlicer, vec![Turn::X]);
    let args = p.args(&RunPaths { dir });
    let d = |s: &str| dir.join(s).to_string_lossy().into_owned();
    assert_eq!(
        args,
        [
            "--export-gcode".to_owned(),
            "--datadir".into(),
            d("datadir"),
            "--load".into(),
            d("refab.ini"),
            "--rotate-x".into(),
            "90".into(),
            "--center".into(),
            "110,110".into(),
            "--output".into(),
            dir.join("out")
                .join("model.gcode")
                .to_string_lossy()
                .into_owned(),
            d("model.stl"),
        ]
    );
    let files = p.files();
    assert_eq!(files.len(), 1);
    let (name, ini) = &files[0];
    assert_eq!(*name, "refab.ini");
    for line in [
        "bed_shape = 0x0,220x0,220x220,0x220\n",
        "max_print_height = 250\n",
        "nozzle_diameter = 0.4\n",
        "layer_height = 0.2\n",
        "temperature = 210\n",
        "bed_temperature = 60\n",
        "filament_type = PLA\n",
        "start_gcode = G90\\nM82\\nM140 S60\\n",
    ] {
        assert!(ini.contains(line), "{line:?} not in\n{ini}");
    }
    // One setting per line: G-code newlines are escaped.
    assert!(ini.lines().all(|l| l.starts_with('#') || l.contains(" = ")));
}

#[test]
fn orcaslicer_command_line_and_config() {
    let dir = Path::new("/run/job");
    let p = pla_standard_plan(SlicerKind::OrcaSlicer, vec![]);
    let args = p.args(&RunPaths { dir });
    let d = |s: &str| dir.join(s).to_string_lossy().into_owned();
    assert_eq!(
        args,
        [
            "--datadir".to_owned(),
            d("datadir"),
            "--load-settings".into(),
            format!("{};{}", d("machine.json"), d("process.json")),
            "--load-filaments".into(),
            d("filament.json"),
            "--arrange".into(),
            "1".into(),
            "--slice".into(),
            "0".into(),
            "--outputdir".into(),
            d("out"),
            d("model.stl"),
        ]
    );
    let files: std::collections::HashMap<&str, Value> = p
        .files()
        .into_iter()
        .map(|(n, t)| (n, serde_json::from_str(&t).unwrap()))
        .collect();
    assert_eq!(
        files["machine.json"]["printable_area"],
        json!(["0x0", "220x0", "220x220", "0x220"])
    );
    assert_eq!(files["machine.json"]["nozzle_diameter"], json!(["0.4"]));
    assert_eq!(files["process.json"]["layer_height"], json!("0.2"));
    assert_eq!(files["filament.json"]["nozzle_temperature"], json!(["210"]));
    assert_eq!(files["filament.json"]["hot_plate_temp"], json!(["60"]));
}

#[test]
fn slicer_figures_read_from_comments() {
    let g = b"G1 X1\n; filament used [mm] = 1234.56, 10\n; filament used [g] = 3.71\n; layer_height = 0.2\n";
    let r = report::read(g);
    assert_eq!(r.filament_mm, Some(1244.56));
    assert_eq!(r.filament_g, Some(3.71));
    assert_eq!(r.layer_height_mm, Some(0.2));
    let r = report::read(b"; total filament used [g] = 12.5\n");
    assert_eq!(r.filament_g, Some(12.5));
    assert_eq!(report::read(b"G28\n"), report::Report::default());
}

// --- The job hand-off ------------------------------------------------------------

/// What the stand-in slicer does on one run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    Ok,
    Hot,
    Outside,
    Crash,
    Fail,
    Empty,
    /// Runs until the job is cancelled.
    Hang,
}

/// An in-process slicer: answers `--help` like PrusaSlicer and writes
/// G-code from the `refab.ini` it was given.
pub(crate) struct FakeRunner {
    modes: Mutex<VecDeque<Mode>>,
    runs: Mutex<Vec<RunSpec>>,
    started: tokio::sync::Notify,
    /// How many times the program was asked who it is (each search).
    identified: std::sync::atomic::AtomicUsize,
}

impl FakeRunner {
    pub(crate) fn new(modes: &[Mode]) -> Arc<FakeRunner> {
        Arc::new(FakeRunner {
            modes: Mutex::new(modes.iter().copied().collect()),
            runs: Mutex::default(),
            started: tokio::sync::Notify::new(),
            identified: Default::default(),
        })
    }

    fn identified(&self) -> usize {
        self.identified.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn runs(&self) -> Vec<RunSpec> {
        self.runs.lock().unwrap().clone()
    }
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).cloned()
}

#[async_trait]
impl Runner for FakeRunner {
    async fn identify(&self, _program: &Path, _scratch: &Path, _t: Duration) -> Option<String> {
        self.identified
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some("PrusaSlicer-2.8.1+test based on Slic3r".into())
    }

    async fn run(&self, spec: &RunSpec, cancel: watch::Receiver<bool>) -> RunOutcome {
        self.runs.lock().unwrap().push(spec.clone());
        self.started.notify_waiters();
        let mode = self.modes.lock().unwrap().pop_front().unwrap_or(Mode::Ok);
        match mode {
            Mode::Crash => return RunOutcome::Crashed("ended by signal 6".into()),
            Mode::Fail => {
                return RunOutcome::Exited {
                    code: 1,
                    tail: format!(
                        "Loading {} / Error: Objects could not fit on the bed",
                        spec.dir.display()
                    ),
                };
            }
            Mode::Empty => {
                return RunOutcome::Exited {
                    code: 0,
                    tail: String::new(),
                };
            }
            Mode::Hang => {
                run::until_cancelled(cancel).await;
                return RunOutcome::Cancelled;
            }
            _ => {}
        }
        let ini: std::collections::HashMap<String, String> =
            std::fs::read_to_string(arg_after(&spec.args, "--load").unwrap())
                .unwrap()
                .lines()
                .filter_map(|l| l.split_once(" = "))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
        let nozzle = if mode == Mode::Hot {
            "300"
        } else {
            &ini["temperature"]
        };
        let mut g = format!(
            "; generated by a stand-in\nM140 S{}\nM104 S{nozzle}\nG28\nM190 S{}\nM109 S{nozzle}\nG90\nG1 Z0.2\nG1 X100 Y100 E1\nG1 X120 Y110 E2\n",
            ini["bed_temperature"], ini["bed_temperature"]
        );
        if mode == Mode::Outside {
            g.push_str("G1 X400 Y100\n");
        }
        g.push_str(&format!(
            "; filament used [mm] = 1234.56\n; filament used [g] = 3.71\n; estimated printing time (normal mode) = 12m 3s\n; filament_type = {}\n; layer_height = {}\n; nozzle_diameter = {}\n",
            ini["filament_type"], ini["layer_height"], ini["nozzle_diameter"]
        ));
        std::fs::write(arg_after(&spec.args, "--output").unwrap(), g).unwrap();
        RunOutcome::Exited {
            code: 0,
            tail: String::new(),
        }
    }
}

/// Slicing on `t`'s install through `runner`, with short retry waits.
pub(crate) fn use_runner(t: &T, runner: Arc<FakeRunner>) {
    register(
        &t.app.install.install_id.to_string(),
        SlicerConfig {
            // Any existing file: the stand-in answers for it.
            path: Some(std::env::current_exe().unwrap()),
            search: false,
            timeout: Duration::from_secs(30),
            retry_delays: vec![Duration::from_millis(20), Duration::from_millis(20)],
            runner,
            work_dir: Some(t._dir.0.join("slicing")),
        },
    );
}

/// No slicer: nothing chosen and no search.
fn no_slicer(t: &T) {
    register(
        &t.app.install.install_id.to_string(),
        SlicerConfig {
            path: None,
            search: false,
            ..SlicerConfig::default()
        },
    );
}

pub(crate) async fn upload(t: &T, kind: FileKind, name: &str, bytes: Vec<u8>) -> String {
    crate::files::store(
        &t.app,
        &t.tray(),
        &NewFile {
            kind,
            name: name.into(),
            content_type: None,
        },
        Bytes::from(bytes),
    )
    .await
    .unwrap()
    .file_id
}

fn by_file(printer: &PrinterId, file: &str) -> SliceRequest {
    SliceRequest {
        printer_id: Some(printer.clone()),
        printer: None,
        design_id: None,
        version: None,
        piece: None,
        file_id: Some(file.to_owned()),
        name: None,
        material: None,
        quality: None,
    }
}

async fn jobs_count(t: &T) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM jobs")
        .fetch_one(t.app.db.pool())
        .await
        .unwrap();
    n
}

async fn slice_of(t: &T, job: &JobId) -> SliceResult {
    get_slice(&t.app, &t.tray(), job)
        .await
        .unwrap()
        .slice
        .unwrap()
}

/// An uploaded STL goes `draft → slicing → ready`; the job then prints the
/// G-code slicing made (its file and hash), with the facts read from it;
/// the slice says what was made, with which slicer and profile.
#[tokio::test]
async fn model_sliced_to_ready_job() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(40.0, 20.0, 10.0),
    )
    .await;
    let agent = t.assistant().await;
    let job = slice(&t.app, &agent, by_file(&printer, &model))
        .await
        .unwrap();
    assert!(
        matches!(job.state, JobState::Slicing | JobState::Ready),
        "{job:?}"
    );
    assert_eq!(job.name, "bracket.stl");
    t.wait(&job.job_id, JobState::Ready).await;

    let chain: Vec<String> = t
        .transitions(&job.job_id)
        .await
        .into_iter()
        .map(|r| format!("{}:{}", r.to_state, r.actor_kind))
        .collect();
    assert_eq!(chain, ["draft:agent", "slicing:agent", "ready:system"]);

    let view = t.view(&job.job_id).await;
    assert_ne!(view.file_id, model, "the job prints the G-code now");
    let row = jobs::load(&t.app, &job.job_id).await.unwrap();
    let (rec, bytes) = crate::files::content(&t.app, &t.tray(), &view.file_id)
        .await
        .unwrap();
    assert_eq!(rec.kind, "gcode");
    assert_eq!(rec.name, "bracket.gcode");
    assert_eq!(row.gcode_sha256.as_str(), rec.sha256);
    assert_eq!(row.facts, jobs::gcode::read(&bytes));
    assert_eq!((row.facts.nozzle_c, row.facts.bed_c), (210, 60));
    assert_eq!(row.facts.material.as_deref(), Some("PLA"));

    let s = slice_of(&t, &job.job_id).await;
    let v = serde_json::to_value(&s).unwrap();
    crate::tools::check_output(
        "get_slice",
        &json!({"job": serde_json::to_value(&view).unwrap(), "slice": v}),
    )
    .unwrap();
    assert_eq!(s.state, "done");
    assert_eq!(s.source.kind, "file");
    assert_eq!(s.source.file_id, model);
    assert_eq!(
        s.slicer,
        Some(SlicerRef {
            name: "prusaslicer".into(),
            version: "2.8.1+test".into()
        })
    );
    assert_eq!(s.material.as_deref(), Some("PLA"));
    assert_eq!(s.quality.as_deref(), Some("standard"));
    assert_eq!(s.print_time_s, Some(723));
    assert_eq!(s.filament_g, Some(3.71));
    assert_eq!(s.filament_mm, Some(1234.56));
    assert_eq!((s.nozzle_c, s.bed_c), (Some(210.0), Some(60.0)));
    assert_eq!(s.layer_height_mm, Some(0.2));
    assert_eq!(s.gcode_file_id.as_deref(), Some(view.file_id.as_str()));
    assert_eq!(s.error, None);

    // The run got a copy of the model and the profile in its own folder,
    // which is gone afterwards.
    let runs = runner.runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].args.contains(&"--export-gcode".to_owned()));
    assert!(!runs[0].dir.exists());
    // Logged.
    assert_eq!(t.activity("slice.started").await.len(), 1);
    assert_eq!(t.activity("slice.done").await.len(), 1);
}

/// W-11 (ADR-0060): the server looks for the slicer when it starts, so the
/// window and the phone show it at once; the search is kept for the next
/// look.
#[tokio::test]
async fn slicer_found_at_start() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[]);
    use_runner(&t, runner.clone());
    assert_eq!(runner.identified(), 0);
    super::find_at_start(&t.app);
    // However slow the machine: wait for the background search.
    for _ in 0..600 {
        if runner.identified() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(runner.identified(), 1, "searched once at start");
    let found = super::status(&t.app, false).await;
    assert_eq!(found.found.map(|f| f.name), Some("PrusaSlicer"));
    assert_eq!(runner.identified(), 1, "the start's search is kept");
}

/// W-11 (ADR-0060): each slice looks for the slicer again, so one
/// installed or removed since the last look is seen at once.
#[tokio::test]
async fn slicer_searched_again_before_each_slice() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(&t, FileKind::Mesh, "a.stl", binary_stl(20.0, 20.0, 10.0)).await;
    super::status(&t.app, true).await;
    let agent = t.assistant().await;
    for n in 1..=2 {
        let before = runner.identified();
        let job = slice(&t.app, &agent, by_file(&printer, &model))
            .await
            .unwrap();
        assert!(runner.identified() > before, "slice {n} searched again");
        t.wait(&job.job_id, JobState::Ready).await;
    }
}

/// Sliced G-code goes through the approval and the G-code scan like any
/// other: the approval card shows the G-code's own facts, a G-code over a
/// cap is refused by the policy, and the bridge gets `job.prepare` for the
/// G-code file with its hash, which its gate scans before the start.
#[tokio::test]
async fn sliced_gcode_goes_through_scan_and_approval() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[Mode::Ok, Mode::Hot]);
    use_runner(&t, runner);
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(40.0, 20.0, 10.0),
    )
    .await;
    let agent = t.assistant().await;

    let mut req = by_file(&printer, &model);
    req.material = Some("petg".into());
    let job = slice(&t.app, &agent, req).await.unwrap().job_id;
    t.wait(&job, JobState::Ready).await;
    // Not ready yet is not printable; ready asks a person.
    let view = jobs::request_print(&t.app, &agent, &job).await.unwrap();
    assert_eq!(view.state, JobState::AwaitingApproval);
    let rec = jobs::record(&t.app, view).await.unwrap();
    let card = crate::approvals::get(&t.app, &agent, &rec.approval_request_id.unwrap())
        .await
        .unwrap();
    assert_eq!(card.material, "PETG");
    assert_eq!((card.nozzle_c, card.bed_c), (240, 80));

    // A slice whose G-code heats past the 260 °C cap is refused.
    let hot = slice(&t.app, &agent, by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&hot, JobState::Ready).await;
    let e = jobs::request_print(&t.app, &agent, &hot).await.unwrap_err();
    assert_eq!(code(&e), "over_cap");
    assert_eq!(t.state(&hot).await, JobState::Ready);

    // A person's request queues it; the bridge is asked to fetch the
    // G-code by its hash.
    let job2 = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&job2, JobState::Ready).await;
    jobs::request_print(&t.app, &t.tray(), &job2).await.unwrap();
    let prepare = client.command_of("job.prepare").await;
    let row = jobs::load(&t.app, &job2).await.unwrap();
    let sent = serde_json::to_value(&prepare).unwrap().to_string();
    assert!(sent.contains(row.gcode_sha256.as_str()), "{sent}");
    assert!(sent.contains(&row.file_id));
    assert_ne!(row.file_id, model);
}

/// No slicer: `slicer_missing`, said plainly, and no job; ready G-code
/// still works.
#[tokio::test]
async fn no_slicer_clear_message_and_gcode_still_works() {
    let t = T::new().await;
    no_slicer(&t);
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(40.0, 20.0, 10.0),
    )
    .await;
    for who in [t.assistant().await, t.tray()] {
        let e = slice(&t.app, &who, by_file(&printer, &model))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "slicer_missing");
        assert!(
            e.to_string().contains("install OrcaSlicer or PrusaSlicer"),
            "{e}"
        );
    }
    // `POST /v1/jobs` (the job service's queue) with a model says the same.
    let e = jobs::queue(
        &t.app,
        &t.tray(),
        QueueJob {
            printer_id: printer.clone(),
            file_id: model,
            name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "slicer_missing");
    assert_eq!(jobs_count(&t).await, 0, "no job is made");
    // Ready G-code is untouched.
    let view = t.queue(&t.tray(), &printer, crate::jobs::tests::PLA).await;
    assert_eq!(view.state, JobState::Ready);
    let s = get_slice(&t.app, &t.tray(), &view.job_id).await.unwrap();
    assert_eq!(s.slice, None);
    assert_eq!(status(&t.app, true).await.found, None);
}

/// The checks before a job is made, each refusing with nothing made.
#[tokio::test]
async fn refusals_make_no_job() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let agent = t.assistant().await;

    let big = upload(&t, FileKind::Mesh, "big.stl", binary_stl(300.0, 30.0, 30.0)).await;
    let e = slice(&t.app, &agent, by_file(&printer, &big))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "model_too_large");
    assert!(e.to_string().contains("300.0 × 30.0 × 30.0 mm"), "{e}");

    let gcode = upload(&t, FileKind::Gcode, "a.gcode", b"G28\n".to_vec()).await;
    let e = slice(&t.app, &agent, by_file(&printer, &gcode))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "model_not_sliceable");

    let junk = upload(&t, FileKind::Mesh, "junk.stl", b"not a model".to_vec()).await;
    let e = slice(&t.app, &agent, by_file(&printer, &junk))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "model_not_sliceable");

    let ok = upload(&t, FileKind::Mesh, "ok.stl", binary_stl(10.0, 10.0, 10.0)).await;
    let mut req = by_file(&printer, &ok);
    req.material = Some("unobtainium".into());
    let e = slice(&t.app, &agent, req).await.unwrap_err();
    assert_eq!(code(&e), "bad_request");
    let mut req = by_file(&printer, &ok);
    req.quality = Some("ultra".into());
    assert_eq!(
        code(&slice(&t.app, &agent, req).await.unwrap_err()),
        "bad_request"
    );
    // Two sources, or none.
    let mut req = by_file(&printer, &ok);
    req.design_id = Some(crate::ids::new_id("dsn"));
    req.version = Some(1);
    assert_eq!(
        code(&slice(&t.app, &agent, req).await.unwrap_err()),
        "bad_request"
    );
    let mut req = by_file(&printer, &ok);
    req.file_id = None;
    assert_eq!(
        code(&slice(&t.app, &agent, req).await.unwrap_err()),
        "bad_request"
    );

    // A printer whose profile lacks its build volume.
    let mut bare = ender3();
    bare.as_object_mut()
        .unwrap()
        .remove("machine.build_volume_mm");
    let device = t.pair().await.device_id;
    let p2 = t.add_printer(&device, bare).await;
    let e = slice(&t.app, &agent, by_file(&p2, &ok)).await.unwrap_err();
    assert_eq!(code(&e), "profile_incomplete");

    assert_eq!(jobs_count(&t).await, 0);
    assert!(runner.runs().is_empty(), "the slicer never ran");
}

/// A file that is an unapproved design version's model is refused; an
/// approved version is sliced by its design ID and version.
#[tokio::test]
async fn design_version_must_be_approved() {
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(&t, FileKind::Mesh, "part.stl", binary_stl(30.0, 30.0, 30.0)).await;
    let project = seed_project(&t, "Part").await;
    let design = crate::ids::new_id("dsn");
    // The design service's own rows (P1-09): a built version whose STL is
    // the model.
    seed_built_design(&t, &project, &design, &model).await;
    let agent = t.assistant().await;
    let e = slice(&t.app, &agent, by_file(&printer, &model))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "design_not_approved");
    let by_design = |piece| SliceRequest {
        printer_id: Some(printer.clone()),
        printer: None,
        design_id: Some(design.clone()),
        version: Some(1),
        piece,
        file_id: None,
        name: None,
        material: None,
        quality: None,
    };
    let e = slice(&t.app, &agent, by_design(None)).await.unwrap_err();
    assert_eq!(code(&e), "design_not_approved");
    assert_eq!(jobs_count(&t).await, 0);

    approve_v1(&t, &design).await;
    let job = slice(&t.app, &agent, by_design(None)).await.unwrap().job_id;
    t.wait(&job, JobState::Ready).await;
    let s = slice_of(&t, &job).await;
    assert_eq!(s.source.kind, "design_version");
    assert_eq!(s.source.design_id.as_deref(), Some(design.as_str()));
    assert_eq!(s.source.version, Some(1));
    assert_eq!(s.source.file_id, model);
    assert_eq!(s.source.piece, None);
    // A version with no split has no pieces.
    let e = slice(&t.app, &agent, by_design(Some(1))).await.unwrap_err();
    assert_eq!(code(&e), "no_such_piece");
}

/// A split version, approved: each piece slices its own STL as its own
/// job, recorded with the piece; a piece the version does not have is
/// `no_such_piece`; without a piece the plate is sliced; a piece whose
/// file is not the one the person approved is `design_not_approved`. Each
/// piece's job is then printed like any other: `request_print` asks for
/// its own approval (the e2e test).
#[tokio::test]
async fn split_version_slices_each_piece_as_its_own_job() {
    use crate::designs::store::{Approval, VersionFiles};
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let piece1 = binary_stl(100.0, 40.0, 15.0);
    let piece2 = binary_stl(120.0, 40.0, 15.0);
    let plate_bytes = binary_stl(200.0, 200.0, 15.0);
    let hashes = [
        ("piece_1", crate::files::sha256_hex(&piece1)),
        ("piece_2", "0".repeat(64)), // not what is stored: changed since
        ("plate", crate::files::sha256_hex(&plate_bytes)),
    ];
    let p1 = upload(&t, FileKind::Mesh, "piece_1.stl", piece1).await;
    let p2 = upload(&t, FileKind::Mesh, "piece_2.stl", piece2).await;
    let whole = upload(
        &t,
        FileKind::Mesh,
        "part.stl",
        binary_stl(300.0, 40.0, 15.0),
    )
    .await;
    let plate = upload(&t, FileKind::Mesh, "plate.stl", plate_bytes).await;
    let project = crate::ids::new_id("prj");
    let design = crate::ids::new_id("dsn");
    sqlx::query(
        "INSERT INTO projects (project_id, name, status, manifest_sha256, designs, files, notes,
                               bytes_total, created_at, updated_at)
         VALUES (?, 'Long bracket', 'active', ?, 1, 4, 0, 0, 0, 0)",
    )
    .bind(&project)
    .bind("0".repeat(64))
    .execute(t.app.db.pool())
    .await
    .unwrap();
    let piece = |index: u32, file: &str| {
        json!({"index": index, "kind": "part", "file_id": file,
               "bounding_box_mm": {"x": 100, "y": 40, "z": 15}, "fits_target": true})
    };
    seed_design(
        &t,
        &project,
        &design,
        VersionFiles {
            stl: Some(whole.clone()),
            plate: Some(plate.clone()),
            ..Default::default()
        },
        vec![piece(1, &p1), piece(2, &p2)],
        Some(Approval {
            by: "tray".into(),
            at: 1,
            hashes: hashes
                .iter()
                .map(|(k, v)| ((*k).to_owned(), json!(v)))
                .collect(),
        }),
    )
    .await;
    let agent = t.assistant().await;
    let by_design = |piece| SliceRequest {
        printer_id: Some(printer.clone()),
        printer: None,
        design_id: Some(design.clone()),
        version: Some(1),
        piece,
        file_id: None,
        name: None,
        material: None,
        quality: None,
    };

    let job = slice(&t.app, &agent, by_design(Some(1)))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Ready).await;
    let s = slice_of(&t, &job).await;
    assert_eq!(s.source.kind, "design_version");
    assert_eq!(s.source.piece, Some(1));
    assert_eq!(s.source.file_id, p1, "the piece's own STL");

    for missing in [3, 16] {
        let e = slice(&t.app, &agent, by_design(Some(missing)))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "no_such_piece", "piece {missing}");
    }
    let e = slice(&t.app, &agent, by_design(Some(2))).await.unwrap_err();
    assert_eq!(code(&e), "design_not_approved", "a piece that changed");

    let plate_job = slice(&t.app, &agent, by_design(None)).await.unwrap().job_id;
    t.wait(&plate_job, JobState::Ready).await;
    let s = slice_of(&t, &plate_job).await;
    assert_eq!(s.source.piece, None);
    assert_eq!(s.source.file_id, plate, "the plate, not the whole part");
    assert_eq!(jobs_count(&t).await, 2);
}

/// A split version whose plate is larger than the printer, though each
/// piece fits: slicing the plate is refused with its own code, which the
/// Assistant reads (through the tool layer) and which names the pieces,
/// and no job is made; each piece then slices as its own job, still
/// checked against the approval. The plate reached by `file_id` stays
/// `model_too_large`.
#[tokio::test]
async fn plate_too_big_is_refused_with_slice_pieces_instead() {
    use crate::designs::store::{Approval, VersionFiles};
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let piece1 = binary_stl(200.0, 40.0, 15.0);
    let piece2 = binary_stl(180.0, 40.0, 15.0);
    // Laid out side by side: 390 mm, more than the Ender 3's 220 mm bed.
    let plate_bytes = binary_stl(390.0, 40.0, 15.0);
    let hashes = [
        ("piece_1", crate::files::sha256_hex(&piece1)),
        ("piece_2", crate::files::sha256_hex(&piece2)),
        ("plate", crate::files::sha256_hex(&plate_bytes)),
    ];
    let p1 = upload(&t, FileKind::Mesh, "piece_1.stl", piece1).await;
    let p2 = upload(&t, FileKind::Mesh, "piece_2.stl", piece2).await;
    let plate = upload(&t, FileKind::Mesh, "plate.stl", plate_bytes).await;
    let project = crate::ids::new_id("prj");
    let design = crate::ids::new_id("dsn");
    sqlx::query(
        "INSERT INTO projects (project_id, name, status, manifest_sha256, designs, files, notes,
                               bytes_total, created_at, updated_at)
         VALUES (?, 'Long shelf', 'active', ?, 1, 3, 0, 0, 0, 0)",
    )
    .bind(&project)
    .bind("0".repeat(64))
    .execute(t.app.db.pool())
    .await
    .unwrap();
    let piece = |index: u32, file: &str, x: u32| {
        json!({"index": index, "kind": "part", "file_id": file,
               "bounding_box_mm": {"x": x, "y": 40, "z": 15}, "fits_target": true})
    };
    seed_design(
        &t,
        &project,
        &design,
        VersionFiles {
            plate: Some(plate.clone()),
            ..Default::default()
        },
        vec![piece(1, &p1, 200), piece(2, &p2, 180)],
        Some(Approval {
            by: "tray".into(),
            at: 1,
            hashes: hashes
                .iter()
                .map(|(k, v)| ((*k).to_owned(), json!(v)))
                .collect(),
        }),
    )
    .await;
    let agent = t.assistant().await;
    let by_design = |piece| SliceRequest {
        printer_id: Some(printer.clone()),
        printer: None,
        design_id: Some(design.clone()),
        version: Some(1),
        piece,
        file_id: None,
        name: None,
        material: None,
        quality: None,
    };

    // The plate: refused, with a code of its own, and no job made.
    let e = slice(&t.app, &agent, by_design(None)).await.unwrap_err();
    assert_eq!(code(&e), "plate_too_large");
    let message = e.to_string();
    assert!(message.contains("390.0 × 40.0 × 15.0 mm"), "{message}");
    assert!(message.contains("slice each piece"), "{message}");
    assert!(message.contains("piece 1 to 2"), "{message}");
    assert_eq!(jobs_count(&t).await, 0, "no job is made");
    // The tool layer hands the Assistant that code and message.
    let tool = crate::tools::service_error(e);
    assert_eq!(tool.code, "plate_too_large");
    assert!(
        tool.message.contains("slice each piece"),
        "{}",
        tool.message
    );

    // The same file by file_id is a plain model too large.
    let e = slice(&t.app, &agent, by_file(&printer, &plate))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "model_too_large");

    // Each piece slices as its own job.
    for (n, file) in [(1, &p1), (2, &p2)] {
        let job = slice(&t.app, &agent, by_design(Some(n)))
            .await
            .unwrap()
            .job_id;
        t.wait(&job, JobState::Ready).await;
        let s = slice_of(&t, &job).await;
        assert_eq!(s.source.piece, Some(i64::from(n)));
        assert_eq!(&s.source.file_id, file, "piece {n}'s own STL");
    }
    assert_eq!(jobs_count(&t).await, 2, "one job per piece");
}

/// The slicer's own error fails the job at once, with its words (and none
/// of the run folder's path), and the app is told.
#[tokio::test]
async fn slicer_error_fails_job_with_reason() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[Mode::Fail]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Failed).await;
    let view = t.view(&job).await;
    let reason = view.reason.unwrap();
    assert!(
        reason.contains("Objects could not fit on the bed"),
        "{reason}"
    );
    assert!(!reason.contains("slicing"), "no run folder path: {reason}");
    let s = slice_of(&t, &job).await;
    assert_eq!(s.state, "failed");
    assert_eq!(s.error.as_ref().unwrap().code, "slicer_failed");
    assert_eq!(runner.runs().len(), 1, "an error is not retried");
    t.wait_event("job.failed", &job).await;
    let chain: Vec<String> = t
        .transitions(&job)
        .await
        .into_iter()
        .map(|r| format!("{}:{}", r.to_state, r.event))
        .collect();
    assert_eq!(
        chain,
        [
            "draft:create",
            "slicing:start_slicing",
            "failed:slice_failed"
        ]
    );
}

/// A crash is retried (at most three attempts); no output too.
#[tokio::test]
async fn crashes_retried_then_failed() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[Mode::Crash, Mode::Empty, Mode::Ok]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Ready).await;
    assert_eq!(runner.runs().len(), 3);

    let runner = FakeRunner::new(&[Mode::Crash, Mode::Crash, Mode::Crash, Mode::Ok]);
    use_runner(&t, runner.clone());
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Failed).await;
    assert_eq!(runner.runs().len(), 3);
    assert_eq!(slice_of(&t, &job).await.error.unwrap().code, "crashed");
}

/// G-code that leaves the build volume fails the job.
#[tokio::test]
async fn gcode_outside_build_volume_fails() {
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[Mode::Outside]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Failed).await;
    assert_eq!(
        slice_of(&t, &job).await.error.unwrap().code,
        "model_too_large"
    );
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM files WHERE kind = 'gcode'")
        .fetch_one(t.app.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0, "its G-code is not kept");
}

/// Cancelling a job while it is sliced stops the slicer; nothing more
/// happens to the job.
#[tokio::test]
async fn cancel_while_slicing_stops_slicer() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[Mode::Hang]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    let started = runner.started.notified();
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    tokio::time::timeout(Duration::from_secs(5), started)
        .await
        .unwrap();
    jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
    for _ in 0..300 {
        if slice_of(&t, &job).await.state == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = slice_of(&t, &job).await;
    assert_eq!(s.error.unwrap().code, "cancelled");
    assert_eq!(t.state(&job).await, JobState::Cancelled);
}

/// `queue` (and so `POST /v1/jobs` and `queue_job`) with a model slices it
/// with the printer's loaded material.
#[tokio::test]
async fn queue_with_model_slices_it() {
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3_with(
        "materials_loaded",
        json!([{"slot": 0, "material": "ABS", "color": null, "brand": null, "remaining_g": null}]),
    ))
    .await;
    let model = upload(&t, FileKind::Mesh, "box.3mf", three_mf(20.0, 20.0, 20.0)).await;
    let view = jobs::queue(
        &t.app,
        &t.tray(),
        QueueJob {
            printer_id: printer,
            file_id: model,
            name: Some("Box".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(view.name, "Box");
    t.wait(&view.job_id, JobState::Ready).await;
    let s = slice_of(&t, &view.job_id).await;
    assert_eq!(s.material.as_deref(), Some("ABS"));
    assert_eq!((s.nozzle_c, s.bed_c), (Some(250.0), Some(100.0)));
}

/// A job left `slicing` by a restart (no run in this process) is sliced
/// again when it is next read.
#[tokio::test]
async fn slicing_restarts_after_server_restart() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[Mode::Hang]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    let started = runner.started.notified();
    let job = slice(&t.app, &t.tray(), by_file(&printer, &model))
        .await
        .unwrap()
        .job_id;
    tokio::time::timeout(Duration::from_secs(5), started)
        .await
        .unwrap();
    // "Restart": a fresh registry entry (no runs) for the install, while
    // the old run is stopped without touching the job.
    let old = of(&t.app);
    let fresh = FakeRunner::new(&[]);
    use_runner(&t, fresh.clone());
    if let Some(tx) = old.running.lock().unwrap().get(job.as_str()) {
        // The old process ends as if killed by the restart.
        let _ = tx.send(true);
    }
    // The old task saw a cancel of a job still `slicing`: it closes its
    // slice; put it back as a restart leaves it.
    // Wait for it to have closed the slice (a fixed sleep raced on slow
    // Windows runners), then put the row back as a restart leaves it.
    for _ in 0..500 {
        let (state,): (String,) = sqlx::query_as("SELECT state FROM slices WHERE job_id = ?")
            .bind(job.as_str())
            .fetch_one(t.app.db.pool())
            .await
            .unwrap();
        if state != "slicing" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sqlx::query("UPDATE slices SET state = 'slicing', error_code = NULL WHERE job_id = ?")
        .bind(job.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();
    assert_eq!(t.state(&job).await, JobState::Slicing);
    // Reading it starts the run again.
    jobs::get(&t.app, &t.tray(), &job).await.unwrap();
    t.wait(&job, JobState::Ready).await;
    assert_eq!(fresh.runs().len(), 1);
}

/// Agents need `prepare` (the tool layer checks it, and so does the
/// policy), and the kill switch suspends it.
#[tokio::test]
async fn agent_slice_needs_prepare() {
    let t = T::new().await;
    let runner = FakeRunner::new(&[]);
    use_runner(&t, runner.clone());
    let (_b, printer, _client) = t.setup(ender3()).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(10.0, 10.0, 10.0),
    )
    .await;
    crate::kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    let agent = t.assistant().await;
    let e = slice(&t.app, &agent, by_file(&printer, &model))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");
    assert!(runner.runs().is_empty());
    assert_eq!(jobs_count(&t).await, 0);
}

#[test]
fn slice_result_fits_schema_when_failed_or_slicing() {
    let job_view = json!({
        "job_id": crate::ids::new_id("job"), "printer_id": crate::ids::printer(),
        "file_id": crate::ids::new_id("fil"), "name": "x", "state": "slicing",
        "pause_reason": null, "reason": null, "held": false, "queue_position": null,
        "approval": null, "queued_by": {"kind": "agent", "id": crate::ids::new_id("agt")},
        "created_at": "2026-12-02T15:00:00Z", "updated_at": "2026-12-02T15:00:00Z",
        "routing": "fixed", "routed": null, "waiting_for": null, "slice_profile_sha256": null,
    });
    let r = SliceResult {
        state: "failed".into(),
        source: SliceSource {
            kind: "file".into(),
            design_id: None,
            version: None,
            piece: None,
            file_id: crate::ids::new_id("fil"),
        },
        slicer: None,
        profile: None,
        material: None,
        quality: None,
        print_time_s: None,
        filament_g: None,
        filament_mm: None,
        nozzle_c: None,
        bed_c: None,
        layer_height_mm: None,
        gcode_file_id: None,
        warnings: vec![],
        error: Some(SliceError {
            code: "timed_out".into(),
            message: "too long".into(),
        }),
    };
    crate::tools::check_output(
        "get_slice",
        &json!({"job": job_view, "slice": serde_json::to_value(&r).unwrap()}),
    )
    .unwrap();
    crate::tools::check_output("get_slice", &json!({"job": job_view, "slice": null})).unwrap();
}

#[test]
fn time_limit_said_plainly() {
    assert_eq!(limit_text(TIMEOUT), "10 minutes");
    assert_eq!(limit_text(Duration::from_secs(60)), "1 minute");
    assert_eq!(limit_text(Duration::from_secs(2)), "2 seconds");
}

/// Every design output (STEP, STL, 3MF, each piece's STL, the plate),
/// sliced straight by `file_id`, needs its version's approval (P1-24;
/// photos-to-cad spec, "Approval of a design version"): refused before,
/// sliced after; a copy uploaded again is refused like the output; the
/// approval records every output's hash; a plain upload slices as before.
#[tokio::test]
async fn every_design_output_needs_the_approval_by_file_id() {
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let s = SplitDesign::seed(&t).await;
    let agent = t.assistant().await;

    let copy = upload(&t, FileKind::Mesh, "my-piece.stl", s.piece1_bytes.clone()).await;
    for (name, file) in s
        .outputs()
        .into_iter()
        .chain([("copy of piece_1", copy.clone())])
    {
        let e = slice(&t.app, &agent, by_file(&printer, &file))
            .await
            .unwrap_err();
        assert_eq!(
            code(&e),
            "design_not_approved",
            "{name} before the approval"
        );
        // The job service's own path (`POST /v1/jobs`, `queue_job`), by a
        // person, too.
        let e = jobs::queue(
            &t.app,
            &t.tray(),
            QueueJob {
                printer_id: printer.clone(),
                file_id: file.clone(),
                name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            code(&e),
            "design_not_approved",
            "{name}, queued by a person"
        );
    }
    assert_eq!(jobs_count(&t).await, 0);

    // A plain upload is not a design output: sliced as in M1.
    let plain = upload(
        &t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(20.0, 20.0, 5.0),
    )
    .await;
    let job = slice(&t.app, &agent, by_file(&printer, &plain))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Ready).await;

    let version = approve_v1(&t, &s.design).await;
    let recorded = &version.v.approved.as_ref().unwrap().hashes;
    let mut names: Vec<&str> = recorded.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["piece_1", "piece_2", "plate", "step", "stl", "threemf"],
        "the approval records every design output"
    );
    for (name, file) in s.outputs() {
        let sha = crate::files::get_file(&t.app, &t.tray(), &file)
            .await
            .unwrap()
            .sha256;
        assert_eq!(recorded[name], json!(sha), "{name}'s hash");
    }

    for (name, file) in s.outputs().into_iter().chain([("copy of piece_1", copy)]) {
        let job = slice(&t.app, &agent, by_file(&printer, &file))
            .await
            .unwrap_or_else(|e| panic!("{name} after the approval: {e:?}"))
            .job_id;
        t.wait(&job, JobState::Ready).await;
        let r = slice_of(&t, &job).await;
        assert_eq!(r.source.kind, "file", "{name}");
    }
}

/// A design output whose file changed after the approval is refused, by
/// `file_id` and by design and piece (P1-24): the approval is bound to the
/// bytes the person approved, the plate and each piece included.
#[tokio::test]
async fn output_changed_after_approval_is_refused() {
    let t = T::new().await;
    use_runner(&t, FakeRunner::new(&[]));
    let (_b, printer, _client) = t.setup(ender3()).await;
    let s = SplitDesign::seed(&t).await;
    approve_v1(&t, &s.design).await;
    let agent = t.assistant().await;
    let by_design = |piece| SliceRequest {
        printer_id: Some(printer.clone()),
        printer: None,
        design_id: Some(s.design.clone()),
        version: Some(1),
        piece,
        file_id: None,
        name: None,
        material: None,
        quality: None,
    };
    // Changed as a re-read project folder would change it: new bytes and
    // the record's hash with them.
    for (file, bytes) in [
        (&s.piece2, binary_stl(121.0, 40.0, 15.0)),
        (&s.plate, three_mf(201.0, 200.0, 15.0)),
    ] {
        std::fs::write(t.app.files.dir().join(file), &bytes).unwrap();
        sqlx::query("UPDATE files SET sha256 = ?, size_bytes = ? WHERE file_id = ?")
            .bind(crate::files::sha256_hex(&bytes))
            .bind(bytes.len() as i64)
            .bind(file)
            .execute(t.app.db.pool())
            .await
            .unwrap();
        let e = slice(&t.app, &agent, by_file(&printer, file))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "design_not_approved", "{file} by file_id");
    }
    let e = slice(&t.app, &agent, by_design(Some(2))).await.unwrap_err();
    assert_eq!(code(&e), "design_not_approved", "the changed piece");
    let e = slice(&t.app, &agent, by_design(None)).await.unwrap_err();
    assert_eq!(code(&e), "design_not_approved", "the changed plate");
    assert_eq!(jobs_count(&t).await, 0);
    // The unchanged piece still slices.
    let job = slice(&t.app, &agent, by_design(Some(1)))
        .await
        .unwrap()
        .job_id;
    t.wait(&job, JobState::Ready).await;
}

/// A split design in review, version 1 built with every kind of output.
struct SplitDesign {
    design: String,
    stl: String,
    threemf: String,
    step: String,
    piece1: String,
    piece2: String,
    plate: String,
    piece1_bytes: Vec<u8>,
}

impl SplitDesign {
    async fn seed(t: &T) -> Self {
        let piece1_bytes = binary_stl(100.0, 40.0, 15.0);
        let stl = upload(t, FileKind::Mesh, "part.stl", binary_stl(200.0, 40.0, 15.0)).await;
        let threemf = upload(t, FileKind::Mesh, "part.3mf", three_mf(200.0, 40.0, 15.0)).await;
        let step = upload(
            t,
            FileKind::Cad,
            "part.step",
            b"ISO-10303-21;\nEND-ISO-10303-21;\n".to_vec(),
        )
        .await;
        let piece1 = upload(t, FileKind::Mesh, "piece_1.stl", piece1_bytes.clone()).await;
        let piece2 = upload(
            t,
            FileKind::Mesh,
            "piece_2.stl",
            binary_stl(110.0, 40.0, 15.0),
        )
        .await;
        let plate = upload(t, FileKind::Mesh, "plate.3mf", three_mf(200.0, 200.0, 15.0)).await;
        let project = seed_project(t, "Long bracket").await;
        let design = crate::ids::new_id("dsn");
        let piece = |index: u32, file: &str| {
            json!({"index": index, "kind": "part", "file_id": file,
                   "bounding_box_mm": {"x": 100, "y": 40, "z": 15}, "fits_target": true})
        };
        seed_design(
            t,
            &project,
            &design,
            crate::designs::store::VersionFiles {
                step: Some(step.clone()),
                stl: Some(stl.clone()),
                threemf: Some(threemf.clone()),
                glb: None,
                plate: Some(plate.clone()),
            },
            vec![piece(1, &piece1), piece(2, &piece2)],
            None,
        )
        .await;
        SplitDesign {
            design,
            stl,
            threemf,
            step,
            piece1,
            piece2,
            plate,
            piece1_bytes,
        }
    }

    fn outputs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("stl", self.stl.clone()),
            ("threemf", self.threemf.clone()),
            ("step", self.step.clone()),
            ("piece_1", self.piece1.clone()),
            ("piece_2", self.piece2.clone()),
            ("plate", self.plate.clone()),
        ]
    }
}

/// A project for seeded designs, made through the project service so its
/// folder and manifest exist.
async fn seed_project(t: &T, name: &str) -> String {
    crate::projects::create(
        &t.app,
        &t.tray(),
        crate::projects::NewProject {
            name: name.into(),
            file_ids: Vec::new(),
            note: None,
        },
    )
    .await
    .unwrap()
    .manifest
    .project_id
}

/// A person at the PC approves version 1 of `design` through the design
/// service's own human-only path; the version as approved.
async fn approve_v1(t: &T, design: &str) -> crate::designs::store::VersionRow {
    use crate::principal::{Person, PersonVia};
    let (version_id,): (String,) = sqlx::query_as(
        "SELECT version_id FROM design_versions WHERE design_id = ? AND version = 1",
    )
    .bind(design)
    .fetch_one(t.app.db.pool())
    .await
    .unwrap();
    let person = Person::new(PersonVia::Tray, t.app.install.person_id.clone());
    crate::designs::approve(&t.app, &person, &version_id)
        .await
        .unwrap();
    let mut tx = t.app.db.read().await.unwrap();
    let v = crate::designs::store::version_by_id(&mut tx, &version_id)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    v
}

/// A design in review with version 1 built, its STL being `model`, in the
/// design service's tables (P1-09).
async fn seed_built_design(t: &T, project: &str, design: &str, model: &str) {
    let files = crate::designs::store::VersionFiles {
        stl: Some(model.to_owned()),
        ..Default::default()
    };
    seed_design(t, project, design, files, vec![], None).await;
}

/// A design with version 1 built (or approved, with `approved`), with
/// these files and pieces, in the design service's tables (P1-09).
async fn seed_design(
    t: &T,
    project: &str,
    design: &str,
    files: crate::designs::store::VersionFiles,
    pieces: Vec<serde_json::Value>,
    approved: Option<crate::designs::store::Approval>,
) {
    use crate::designs::machine::{Source, State, VersionState};
    use crate::designs::store::{self, Actor, DesignData, DesignRow, VersionData, VersionRow};
    let row = DesignRow {
        design_id: design.to_owned(),
        project_id: project.to_owned(),
        state: if approved.is_some() {
            State::Approved
        } else {
            State::Review
        },
        d: DesignData {
            name: "Part".into(),
            source: Source::Description,
            description: None,
            model_file_id: None,
            state_reason: None,
            prior_state: None,
            answers: Default::default(),
            scale_bar_mm: None,
            scan: None,
            scan_cad_mesh: None,
            scan_tier: None,
            scan_pipeline: None,
            fell_back: false,
            run: None,
            created_by: Actor::system(),
        },
        created_at: 1,
        updated_at: 1,
    };
    let version = VersionRow {
        version_id: crate::ids::new_id("dsv"),
        design_id: design.to_owned(),
        version: 1,
        state: if approved.is_some() {
            VersionState::Approved
        } else {
            VersionState::Built
        },
        v: VersionData {
            parent_version: None,
            change_kind: "document".into(),
            change_summary: "First".into(),
            document: serde_json::json!({}),
            document_sha256: "0".repeat(64),
            document_file_id: files.stl.clone().unwrap_or_default(),
            files,
            renders: vec![],
            key_dimensions: vec![],
            bounding_box_mm: None,
            volume_mm3: None,
            target: None,
            fits_target: None,
            pieces,
            warnings: vec![],
            errors: vec![],
            approved,
            run_id: None,
            created_by: Actor::system(),
        },
        created_at: 1,
    };
    let mut tx = t.app.db.write().await.unwrap();
    store::insert(&mut tx, &row).await.unwrap();
    store::insert_version(&mut tx, &version).await.unwrap();
    tx.commit().await.unwrap();
}
