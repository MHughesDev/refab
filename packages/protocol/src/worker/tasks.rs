//! Each task's `params` (in `run`) and `data` (in `result`), typed
//! (`worker-protocol.md`, "Tasks"). The messages carry them as JSON
//! objects; [`TaskParams::parse`] and [`TaskData::parse`] check one against
//! its task. Like the messages, they ignore fields they do not know.

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

use super::messages::{ErrorCode, JsonObject, Task};
use crate::design::{Axis, Direction, List, Name, Unit};
use crate::ids::PrinterId;

/// A size or extent along X, Y and Z, millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerSize")]
pub struct Size {
    /// Along X.
    pub x: f64,
    /// Along Y.
    pub y: f64,
    /// Along Z.
    pub z: f64,
}

/// A view a render is drawn from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerView")]
pub enum View {
    /// From +X −Y +Z.
    Iso,
    /// From −Y.
    Front,
    /// From +Z.
    Top,
    /// From +X.
    Right,
}

/// A render's size in pixels, square: 512 to 2048.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct RenderPx(u32);

impl RenderPx {
    /// The default, 1024.
    pub const DEFAULT: RenderPx = RenderPx(1024);

    /// From pixels; `None` outside 512..=2048.
    pub fn new(px: u32) -> Option<Self> {
        (512..=2048).contains(&px).then_some(Self(px))
    }

    /// The pixels.
    pub fn get(self) -> u32 {
        self.0
    }
}

impl Default for RenderPx {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl<'de> Deserialize<'de> for RenderPx {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let px = u32::deserialize(deserializer)?;
        Self::new(px).ok_or_else(|| de::Error::custom("render_px must be from 512 to 2048"))
    }
}

impl JsonSchema for RenderPx {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "WorkerRenderPx".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "integer", "minimum": 512, "maximum": 2048 })
    }
}

/// The scale card's version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerScaleCard")]
pub enum ScaleCard {
    /// Version 1.
    #[default]
    #[serde(rename = "v1")]
    V1,
}

// ------------------------------------------------------------ noop.echo

/// `noop.echo` params (tests only): each option proves one part of the
/// protocol. `data` echoes them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerEchoParams")]
pub struct EchoParams {
    /// Sleep this long before answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_s: Option<f64>,
    /// Send this many progress messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_steps: Option<u32>,
    /// End with `error` and this code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<ErrorCode>,
    /// Allocate this much memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocate_mb: Option<u64>,
    /// Write this many bytes under `out/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_bytes: Option<u64>,
    /// Ignore `cancel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_cancel: Option<bool>,
    /// Try to connect to `host:port` (the network block's test).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<String>,
}

// ------------------------------------------- photogrammetry.reconstruct

/// A reconstruction pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerPipeline")]
pub enum Pipeline {
    /// Depth maps and a dense mesh (`cuda`).
    Full,
    /// A mesh from the sparse reconstruction (`cpu`).
    Draft,
}

/// `photogrammetry.reconstruct` params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerReconstructParams")]
pub struct ReconstructParams {
    /// The pipeline.
    pub pipeline: Pipeline,
    /// Photos are scaled down to this many pixels on their longer side.
    pub max_image_px: u32,
    /// The scale card's version.
    pub scale_card: ScaleCard,
    /// The printed card's measured scale bar, mm (100 when true to size).
    pub scale_bar_mm: f64,
}

/// `photogrammetry.reconstruct` data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerReconstructData")]
pub struct ReconstructData {
    /// Photos given.
    pub photos_total: u32,
    /// Photos the reconstruction placed.
    pub photos_registered: u32,
    /// Photos in which the card was seen.
    pub photos_with_card: u32,
    /// The pipeline that ran.
    pub pipeline: Pipeline,
    /// Millimetres per unit of the engine's scene, after `scale`.
    pub mm_per_unit: f64,
    /// The mesh's vertices.
    pub vertices: u64,
    /// The mesh's faces.
    pub faces: u64,
    /// Seconds per stage.
    pub stage_seconds: BTreeMap<String, f64>,
}

/// One card marker the reconstruction placed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerMarker")]
pub struct Marker {
    /// The marker's ID on the card.
    pub marker_id: u32,
    /// Its position on the card, mm (already multiplied).
    pub card: [f64; 2],
    /// Its reconstructed centre, mm, in the card's frame.
    pub point: [f64; 3],
    /// How many photos it was seen in.
    pub views: u32,
}

/// The `markers` output (JSON) of `photogrammetry.reconstruct`, read by
/// `mesh.clean_scale`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerMarkers")]
pub struct Markers {
    /// The scale card's version.
    pub card: ScaleCard,
    /// The printed card's scale bar, mm.
    pub scale_bar_mm: f64,
    /// Millimetres per scene unit.
    pub mm_per_unit: f64,
    /// Each marker placed.
    pub markers: Vec<Marker>,
}

// ------------------------------------------------------ mesh.clean_scale

/// `mesh.clean_scale` params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerCleanScaleParams")]
pub struct CleanScaleParams {
    /// The scale card's version.
    pub scale_card: ScaleCard,
    /// Faces of the `clean` mesh (default 500 000).
    pub target_faces: u64,
    /// Faces of the `cad_mesh` (default 20 000).
    pub cad_faces: u64,
    /// The views to render.
    pub renders: Vec<View>,
    /// The renders' size.
    pub render_px: RenderPx,
}

/// How sure the scale check is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerConfidence")]
pub enum Confidence {
    /// High.
    High,
    /// Medium.
    Medium,
    /// Low: people are told.
    Low,
}

/// The scale check of `mesh.clean_scale`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerScaleCheck")]
pub struct ScaleCheck {
    /// Millimetres per scene unit.
    pub mm_per_unit: f64,
    /// Markers used.
    pub markers_used: u32,
    /// The spread of the marker pair distances, percent.
    pub pair_spread_pct: f64,
    /// How far the markers lie from one plane, RMS, mm.
    pub plane_rms_mm: f64,
    /// How sure.
    pub confidence: Confidence,
}

/// What cleanup repaired.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerRepairs")]
pub struct Repairs {
    /// Holes filled.
    pub holes_filled: u32,
    /// Loose pieces removed.
    pub components_removed: u32,
}

/// `mesh.clean_scale` data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerCleanScaleData")]
pub struct CleanScaleData {
    /// The scale check.
    pub scale: ScaleCheck,
    /// The clean mesh's bounding box.
    pub bounding_box_mm: Size,
    /// Its volume.
    pub volume_mm3: f64,
    /// Its faces.
    pub faces: u64,
    /// Whether it is watertight.
    pub watertight: bool,
    /// What was repaired.
    pub repaired: Repairs,
}

// ------------------------------------------- mesh.prepare and cad.inspect

/// `mesh.prepare` and `cad.inspect` params: the renders to draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerRenderParams")]
pub struct RenderParams {
    /// The views to render.
    pub renders: Vec<View>,
    /// The renders' size.
    pub render_px: RenderPx,
}

/// `mesh.prepare` and `cad.inspect` data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerInspectData")]
pub struct InspectData {
    /// The model's bounding box.
    pub bounding_box_mm: Size,
    /// Its volume.
    pub volume_mm3: f64,
    /// Its faces (a mesh).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<u64>,
    /// Its solids (a STEP model).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solids: Option<u32>,
    /// Whether it is watertight.
    pub watertight: bool,
    /// Under 2 mm or over 1000 mm on every axis: likely inches or metres.
    pub units_suspect: bool,
}

// ------------------------------------------------------------ mesh.measure

/// One measurement `mesh.measure` takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[schemars(rename = "WorkerMeasurement")]
pub enum Measurement {
    /// The bounding box.
    BoundingBox,
    /// Volume and surface area.
    Volume,
    /// The cut through the model at `offset` along `axis`.
    Section {
        /// The axis the cut is across.
        axis: Axis,
        /// Where, mm.
        offset: f64,
    },
    /// The wall along a line.
    Thickness {
        /// Where the line starts, outside the model.
        point: [f64; 3],
        /// Its direction.
        direction: Direction,
    },
}

/// `mesh.measure` params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerMeasureParams")]
pub struct MeasureParams {
    /// 1 to 20 measurements.
    pub measurements: List<Measurement, 1, 20>,
}

/// A loop's shape in a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerLoopShape")]
pub enum LoopShape {
    /// Fits a circle within 2 % (a hole or a shaft).
    Circle,
    /// Any other outline.
    Outline,
}

/// One closed loop of a section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerSectionLoop")]
pub struct SectionLoop {
    /// A circle or another outline.
    pub shape: LoopShape,
    /// Its centre, mm.
    pub center: [f64; 3],
    /// A circle's diameter, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
    /// Its bounding box's size, mm.
    pub size: [f64; 3],
    /// Its perimeter, mm.
    pub perimeter_mm: f64,
}

/// One measurement's result, in the order asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[schemars(rename = "WorkerMeasurementResult")]
pub enum MeasurementResult {
    /// The bounding box.
    BoundingBox {
        /// Its lowest corner, mm.
        min: [f64; 3],
        /// Its highest corner, mm.
        max: [f64; 3],
        /// Its size, mm.
        size: [f64; 3],
    },
    /// Volume and area.
    Volume {
        /// Volume, mm³.
        volume_mm3: f64,
        /// Surface area, mm².
        area_mm2: f64,
    },
    /// A section.
    Section {
        /// The axis the cut is across.
        axis: Axis,
        /// Where, mm.
        offset: f64,
        /// The cut's area, mm².
        area_mm2: f64,
        /// Each closed loop, at most 50.
        loops: Vec<SectionLoop>,
    },
    /// A wall thickness.
    Thickness {
        /// Where the line starts.
        point: [f64; 3],
        /// Its direction.
        direction: Direction,
        /// The wall, mm; `null` if the line misses the model.
        thickness_mm: Option<f64>,
    },
}

/// `mesh.measure` data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerMeasureData")]
pub struct MeasureData {
    /// One result per measurement, in order.
    pub results: Vec<MeasurementResult>,
}

// ---------------------------------------------------------------- cad.build

/// An export format of `cad.build`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerExport")]
pub enum Export {
    /// STEP (not for a mesh-only document).
    #[serde(rename = "step")]
    Step,
    /// STL.
    #[serde(rename = "stl")]
    Stl,
    /// 3MF.
    #[serde(rename = "3mf")]
    ThreeMf,
    /// glTF binary, for the 3D preview.
    #[serde(rename = "glb")]
    Glb,
}

/// How the target printer was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerTargetChosen")]
pub enum TargetChosen {
    /// The printer the person chose.
    Intake,
    /// None was chosen: the largest build volume on the install.
    Largest,
}

/// The printer a design is for, from its effective profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerTarget")]
pub struct Target {
    /// The printer.
    pub printer_id: PrinterId,
    /// Its build volume, mm.
    pub build_volume_mm: Size,
    /// Its nozzle, mm; `null` if its profile does not say.
    pub nozzle_diameter_mm: Option<f64>,
    /// Its saved hole clearance, mm (0.2 by default).
    pub hole_clearance_mm: f64,
    /// How it was chosen.
    pub chosen: TargetChosen,
}

/// `cad.build` params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerBuildParams")]
pub struct BuildParams {
    /// The formats to export.
    pub exports: Vec<Export>,
    /// The views to render.
    pub renders: Vec<View>,
    /// The renders' size.
    pub render_px: RenderPx,
    /// The target printer; `null` when no build volume is known.
    pub target: Option<Target>,
}

/// A key dimension, shown with the preview and the renders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerKeyDimension")]
pub struct KeyDimension {
    /// A key parameter's name, or `size_x`, `size_y`, `size_z`.
    pub name: Name,
    /// Its value.
    pub value: f64,
    /// Its unit.
    pub unit: Unit,
}

/// What a piece of a split is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerPieceKind")]
pub enum PieceKind {
    /// A piece of the part.
    Part,
    /// The dowels, as one piece.
    Dowels,
}

/// One piece of a split, as turned to print.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerPiece")]
pub struct Piece {
    /// From 1, as in `piece_<n>`.
    pub index: u32,
    /// A piece of the part, or the dowels.
    pub kind: PieceKind,
    /// Its bounding box, as turned to print.
    pub bounding_box_mm: Size,
    /// Whether it fits the target; `null` without a target.
    pub fits_target: Option<bool>,
}

/// `cad.build` data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerBuildData")]
pub struct BuildData {
    /// The built part's bounding box.
    pub bounding_box_mm: Size,
    /// Its volume.
    pub volume_mm3: f64,
    /// Its solids.
    pub solids: u32,
    /// Built on the mesh path (no STEP).
    pub mesh_only: bool,
    /// Whether the whole part fits the target turned by multiples of 90°;
    /// `null` without a target.
    pub fits_target: Option<bool>,
    /// The key parameters in document order, then `size_x`, `size_y`,
    /// `size_z`.
    pub key_dimensions: Vec<KeyDimension>,
    /// The pieces of a split; empty without one.
    pub pieces: Vec<Piece>,
}

// --------------------------------------------------------------- dispatch

/// A run's `params`, typed by its task.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskParams {
    /// `noop.echo`.
    NoopEcho(EchoParams),
    /// `photogrammetry.reconstruct`.
    PhotogrammetryReconstruct(ReconstructParams),
    /// `mesh.clean_scale`.
    MeshCleanScale(CleanScaleParams),
    /// `mesh.prepare`.
    MeshPrepare(RenderParams),
    /// `mesh.measure`.
    MeshMeasure(MeasureParams),
    /// `cad.inspect`.
    CadInspect(RenderParams),
    /// `cad.build`.
    CadBuild(BuildParams),
}

/// A result's `data`, typed by its task.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskData {
    /// `noop.echo`: its params, echoed.
    NoopEcho(EchoParams),
    /// `photogrammetry.reconstruct`.
    PhotogrammetryReconstruct(ReconstructData),
    /// `mesh.clean_scale`.
    MeshCleanScale(CleanScaleData),
    /// `mesh.prepare`.
    MeshPrepare(InspectData),
    /// `mesh.measure`.
    MeshMeasure(MeasureData),
    /// `cad.inspect`.
    CadInspect(InspectData),
    /// `cad.build`.
    CadBuild(BuildData),
}

fn typed<T: serde::de::DeserializeOwned>(object: &JsonObject) -> Result<T, serde_json::Error> {
    T::deserialize(serde_json::Value::Object(object.clone()))
}

impl TaskParams {
    /// Checks `params` against `task`'s type.
    pub fn parse(task: Task, params: &JsonObject) -> Result<Self, serde_json::Error> {
        Ok(match task {
            Task::NoopEcho => Self::NoopEcho(typed(params)?),
            Task::PhotogrammetryReconstruct => Self::PhotogrammetryReconstruct(typed(params)?),
            Task::MeshCleanScale => Self::MeshCleanScale(typed(params)?),
            Task::MeshPrepare => Self::MeshPrepare(typed(params)?),
            Task::MeshMeasure => Self::MeshMeasure(typed(params)?),
            Task::CadInspect => Self::CadInspect(typed(params)?),
            Task::CadBuild => Self::CadBuild(typed(params)?),
        })
    }

    /// The task these params are for.
    pub fn task(&self) -> Task {
        match self {
            Self::NoopEcho(_) => Task::NoopEcho,
            Self::PhotogrammetryReconstruct(_) => Task::PhotogrammetryReconstruct,
            Self::MeshCleanScale(_) => Task::MeshCleanScale,
            Self::MeshPrepare(_) => Task::MeshPrepare,
            Self::MeshMeasure(_) => Task::MeshMeasure,
            Self::CadInspect(_) => Task::CadInspect,
            Self::CadBuild(_) => Task::CadBuild,
        }
    }

    /// As the `params` object of a `run`.
    pub fn to_object(&self) -> JsonObject {
        let value = match self {
            Self::NoopEcho(p) => serde_json::to_value(p),
            Self::PhotogrammetryReconstruct(p) => serde_json::to_value(p),
            Self::MeshCleanScale(p) => serde_json::to_value(p),
            Self::MeshPrepare(p) | Self::CadInspect(p) => serde_json::to_value(p),
            Self::MeshMeasure(p) => serde_json::to_value(p),
            Self::CadBuild(p) => serde_json::to_value(p),
        };
        match value {
            Ok(serde_json::Value::Object(object)) => object,
            _ => unreachable!("params serialize to an object"),
        }
    }
}

impl TaskData {
    /// Checks a result's `data` against `task`'s type (`worker-protocol.md`,
    /// "Checking outputs": a mismatch is a `protocol_error`).
    pub fn parse(task: Task, data: &JsonObject) -> Result<Self, serde_json::Error> {
        Ok(match task {
            Task::NoopEcho => Self::NoopEcho(typed(data)?),
            Task::PhotogrammetryReconstruct => Self::PhotogrammetryReconstruct(typed(data)?),
            Task::MeshCleanScale => Self::MeshCleanScale(typed(data)?),
            Task::MeshPrepare => Self::MeshPrepare(typed(data)?),
            Task::MeshMeasure => Self::MeshMeasure(typed(data)?),
            Task::CadInspect => Self::CadInspect(typed(data)?),
            Task::CadBuild => Self::CadBuild(typed(data)?),
        })
    }

    /// As the `data` object of a `result`.
    pub fn to_object(&self) -> JsonObject {
        let value = match self {
            Self::NoopEcho(d) => serde_json::to_value(d),
            Self::PhotogrammetryReconstruct(d) => serde_json::to_value(d),
            Self::MeshCleanScale(d) => serde_json::to_value(d),
            Self::MeshPrepare(d) | Self::CadInspect(d) => serde_json::to_value(d),
            Self::MeshMeasure(d) => serde_json::to_value(d),
            Self::CadBuild(d) => serde_json::to_value(d),
        };
        match value {
            Ok(serde_json::Value::Object(object)) => object,
            _ => unreachable!("data serialize to an object"),
        }
    }
}
