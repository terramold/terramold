//! Command lines of common open slicers and CAM tools.
//!
//! The arguments follow each tool's documented command-line interface. Only
//! the tools a site has installed become preparers, and a site can add any
//! other tool, or change these, with one JSON file per tool
//! ([`with_site_tools`]). Settings are passed in each tool's own format:
//! a slicer profile for slicers, the tool's settings file for CAM tools.

use std::path::Path;

use crate::command::ToolSpec;

/// The media type of STL meshes.
pub const STL: &str = "model/stl";
/// The media type of 3MF projects.
pub const THREE_MF: &str = "model/3mf";
/// The media type of STEP models.
pub const STEP: &str = "model/step";
/// The media type of SVG drawings.
pub const SVG: &str = "image/svg+xml";
/// The media type of DXF drawings.
pub const DXF: &str = "image/vnd.dxf";

fn spec(value: serde_json::Value) -> ToolSpec {
    serde_json::from_value(value).expect("built-in tool specs are valid")
}

/// The built-in tool specs.
pub fn built_in() -> Vec<ToolSpec> {
    vec![
        // Vector cutting and scoring on lasers and plotters (MIT).
        spec(serde_json::json!({
            "type": "svg2gcode", "processes": ["laser"], "accepts": [SVG],
            "produces": crate::GCODE, "program": "svg2gcode",
            "args": ["{input}", "--settings", "{settingsFile}", "--out", "{output}"],
        })),
        // FDM slicers (AGPL-3.0), run as separate programs only.
        spec(serde_json::json!({
            "type": "orcaslicer", "processes": ["fdm"], "accepts": [STL, THREE_MF, STEP],
            "produces": crate::GCODE, "program": "orca-slicer", "settingNames": { "nozzleDiameter": "nozzle_diameter", "layerHeight": "layer_height", "wallLoops": "wall_loops" },
            "args": ["--load-settings", "{settingsFile}", "--slice", "0",
                     "--outputdir", "{outputDir}", "{input}"],
            "timeoutSeconds": 1800,
        })),
        spec(serde_json::json!({
            "type": "prusaslicer", "processes": ["fdm"], "accepts": [STL, THREE_MF, STEP],
            "produces": crate::GCODE, "program": "prusa-slicer", "settingsExtension": "ini", "settingNames": { "nozzleDiameter": "nozzle_diameter", "layerHeight": "layer_height", "wallLoops": "perimeters" },
            "args": ["--export-gcode", "--load", "{settingsFile}", "--output", "{output}",
                     "{input}"],
            "timeoutSeconds": 1800,
        })),
        spec(serde_json::json!({
            "type": "superslicer", "processes": ["fdm"], "accepts": [STL, THREE_MF, STEP],
            "produces": crate::GCODE, "program": "superslicer", "settingsExtension": "ini", "settingNames": { "nozzleDiameter": "nozzle_diameter", "layerHeight": "layer_height", "wallLoops": "perimeters" },
            "args": ["--export-gcode", "--load", "{settingsFile}", "--output", "{output}",
                     "{input}"],
            "timeoutSeconds": 1800,
        })),
        // Cura's slicing engine (AGPL-3.0); settings are a machine definition.
        spec(serde_json::json!({
            "type": "curaengine", "processes": ["fdm"], "accepts": [STL],
            "produces": crate::GCODE, "program": "CuraEngine", "versionArgs": ["help"], "settingNames": { "nozzleDiameter": "machine_nozzle_size", "layerHeight": "layer_height", "wallLoops": "wall_line_count" },
            "args": ["slice", "-j", "{settingsFile}", "-l", "{input}", "-o", "{output}"],
            "timeoutSeconds": 1800,
        })),
        // Kiri:Moto's engine (MIT) through its command-line runner, for CAM,
        // laser and FDM.
        spec(serde_json::json!({
            "type": "kirimoto", "processes": ["cnc", "laser", "fdm"],
            "accepts": [STL, SVG, DXF], "produces": crate::GCODE, "program": "kiri-run",
            "args": ["--source={input}", "--process={settingsFile}", "--output={output}"],
            "timeoutSeconds": 1800,
        })),
        // Checks and converts resin layer files for the target printer (AGPL-3.0).
        spec(serde_json::json!({
            "type": "uvtools", "processes": ["resin"],
            "accepts": ["application/octet-stream"], "produces": "application/octet-stream",
            "program": "UVtoolsCmd", "outputExtension": "ctb",
            "args": ["convert", "{input}", "{output}"],
            "timeoutSeconds": 1800,
        })),
        // Slices meshes for MSLA resin printers of many brands (GPL-3.0). The
        // printer profile and its file format are machine-bound settings.
        spec(serde_json::json!({
            "type": "openresin", "processes": ["resin"], "accepts": [STL, THREE_MF],
            "produces": "application/octet-stream", "program": "openresin",
            "outputExtension": "{setting:fileFormat}",
            "args": ["slice", "{input}", "-p", "{setting:printerProfile}", "--supports",
                     "-o", "{output}"],
            "timeoutSeconds": 1800,
        })),
    ]
}

/// A site tool file that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("tool file {file}: {message}")]
pub struct SiteToolError {
    /// The file.
    pub file: String,
    /// What is wrong with it.
    pub message: String,
}

/// The built-in specs, plus one spec per `*.json` file in `dir`. A site file
/// replaces the built-in spec of the same type.
pub fn with_site_tools(dir: &Path) -> Result<Vec<ToolSpec>, SiteToolError> {
    let mut specs = built_in();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| SiteToolError {
            file: dir.display().to_string(),
            message: e.to_string(),
        })?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for file in files {
        let error = |message: String| SiteToolError {
            file: file.display().to_string(),
            message,
        };
        let text = std::fs::read_to_string(&file).map_err(|e| error(e.to_string()))?;
        let spec: ToolSpec = serde_json::from_str(&text).map_err(|e| error(e.to_string()))?;
        specs.retain(|s| s.preparer_type != spec.preparer_type);
        specs.push(spec);
    }
    Ok(specs)
}
