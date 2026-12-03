//! The guide library, embedded at build time (`setup-guides.md`, "What a
//! guide is"): every file of `docs/guides`, by topic folder and guide ID.
//! Nothing is read from disk at run time, so no path ever comes from a
//! request. A test checks that this list and the folder hold the same
//! files.

macro_rules! guides {
    ($($topic:literal / $id:literal),* $(,)?) => {
        &[$((
            $topic,
            $id,
            include_str!(concat!("../../../../docs/guides/", $topic, "/", $id, ".md")),
        )),*]
    };
}

/// `(topic folder, guide_id, file text)` for every guide.
pub(super) const FILES: &[(&str, &str, &str)] = guides![
    "first_setup" / "marlin-usb-first-setup",
    "first_setup" / "klipper-first-setup",
    "first_setup" / "prusa-first-setup",
    "first_setup" / "bambu-first-setup",
    "levelling" / "marlin-manual-levelling",
    "levelling" / "marlin-probe-mesh",
    "levelling" / "klipper-manual-levelling",
    "levelling" / "klipper-probe-mesh",
    "levelling" / "prusa-bambu-automatic-levelling",
    "nozzle_and_hotend" / "nozzle-swap",
    "nozzle_and_hotend" / "hotend-replace",
    "extruder_and_flow" / "marlin-esteps",
    "extruder_and_flow" / "klipper-rotation-distance",
    "extruder_and_flow" / "flow-calibration",
    "pid_tuning" / "pid-tuning",
    "first_layer" / "z-offset-first-layer",
    "first_layer" / "reading-first-layer-test",
    "bed_surfaces" / "bed-surfaces",
    "materials" / "material-temperatures",
    "materials" / "drying-filament",
    "faults" / "under-extrusion-and-clogs",
    "faults" / "layer-shifts",
    "faults" / "stringing",
    "faults" / "warping-and-adhesion",
    "faults" / "thermal-runaway-and-heating-errors",
    "faults" / "usb-printer-disconnects",
    "faults" / "filament-runout",
    "firmware" / "which-firmware",
    "firmware" / "firmware-updates",
    "maintenance" / "routine-maintenance",
];
