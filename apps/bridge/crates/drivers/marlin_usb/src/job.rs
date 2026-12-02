//! The cache streamer's file side (architecture part `marlin-streamer`).
//!
//! A USB print streams the job's G-code file from the bridge's local cache
//! line by line; the file is never loaded whole (prints run to many
//! megabytes). Progress is the share of the file's bytes the printer has
//! acknowledged. `;LAYER:<n>` comments (written by common slicers) give the
//! current layer.
//!
//! Reads are small buffered reads of a local file and are done inline on the
//! connection task: they take microseconds, and keeping them off the blocking
//! pool keeps tests on paused tokio time deterministic.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use refab_driver::{Capabilities, Heater};

use crate::framing::{check_line, command_word, param, strip_comment};

/// One G-code line of the job.
#[derive(Clone, Debug, PartialEq)]
pub struct JobLine {
    pub gcode: String,
    /// Byte offset just past this line in the file.
    pub end_offset: u64,
    /// 1-based line number in the file (for messages).
    pub file_line: usize,
    /// The layer this line is on, if the file marks layers.
    pub layer: Option<u32>,
}

/// An open job file, read forward once.
#[derive(Debug)]
pub struct JobFile {
    reader: BufReader<File>,
    size: u64,
    offset: u64,
    file_line: usize,
    layer: Option<u32>,
    raw: Vec<u8>,
}

impl JobFile {
    pub fn open(path: &Path) -> io::Result<JobFile> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(JobFile {
            reader: BufReader::with_capacity(64 * 1024, file),
            size,
            offset: 0,
            file_line: 0,
            layer: None,
            raw: Vec::new(),
        })
    }

    /// File size in bytes when it was opened.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The next G-code line (comments and blank lines skipped), `None` at
    /// the end of the file. A line that cannot be framed is an error.
    pub fn next_line(&mut self) -> io::Result<Option<JobLine>> {
        loop {
            self.raw.clear();
            let n = self.reader.read_until(b'\n', &mut self.raw)?;
            if n == 0 {
                return Ok(None);
            }
            self.offset += n as u64;
            self.file_line += 1;
            let text = String::from_utf8_lossy(&self.raw);
            if let Some(layer) = layer_marker(&text) {
                self.layer = Some(layer);
            }
            let Some(code) = strip_comment(&text) else {
                continue;
            };
            check_line(code).map_err(|p| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("line {}: {p}", self.file_line),
                )
            })?;
            return Ok(Some(JobLine {
                gcode: code.to_owned(),
                end_offset: self.offset,
                file_line: self.file_line,
                layer: self.layer,
            }));
        }
    }
}

/// `;LAYER:<n>` → `n`.
fn layer_marker(line: &str) -> Option<u32> {
    line.trim().strip_prefix(";LAYER:")?.trim().parse().ok()
}

/// What `prepare_job` learns about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub size_bytes: u64,
    pub gcode_lines: usize,
}

/// Reads the whole file once before a job is accepted: every line must be
/// one the driver can frame, there must be at least one G-code line, and no
/// heater command may ask for more than the printer's own maximum (defence in
/// depth; the user's lower caps are the safety gate's G-code scan).
pub fn scan(path: &Path, caps: &Capabilities) -> Result<Scan, String> {
    let mut file = JobFile::open(path).map_err(|e| format!("cannot read the job file: {e}"))?;
    let mut lines = 0usize;
    let mut tool: u8 = 0;
    while let Some(line) = file
        .next_line()
        .map_err(|e| format!("job file is not streamable: {e}"))?
    {
        lines += 1;
        check_heater_line(&line.gcode, &mut tool, caps)
            .map_err(|e| format!("line {}: {e}", line.file_line))?;
    }
    if lines == 0 {
        return Err("job file has no G-code".into());
    }
    Ok(Scan {
        size_bytes: file.size(),
        gcode_lines: lines,
    })
}

/// Checks a heater command against the printer's maximum. `tool` tracks the
/// active hotend (`T<n>`), which an `M104`/`M109` without `T` applies to.
pub fn check_heater_line(gcode: &str, tool: &mut u8, caps: &Capabilities) -> Result<(), String> {
    let Some(word) = command_word(gcode) else {
        return Ok(());
    };
    let heater = match word.as_str() {
        "M104" | "M109" => {
            let n = match param(gcode, 'T') {
                Some(t) if (0.0..256.0).contains(&t) => t as u8,
                Some(t) => return Err(format!("{word} names hotend {t}")),
                None => *tool,
            };
            Heater::Nozzle(n)
        }
        "M140" | "M190" => Heater::Bed,
        "M141" | "M191" => Heater::Chamber,
        w if w.starts_with('T') => {
            if let Ok(n) = w[1..].parse::<u8>() {
                *tool = n;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    for letter in ['S', 'R'] {
        if let Some(c) = param(gcode, letter) {
            caps.check_temperature(heater, c)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MarlinConfig;
    use crate::caps::M115Report;
    use crate::fixtures;

    fn caps() -> Capabilities {
        M115Report::parse(fixtures::M115_ENDER3_MARLIN_1_1.lines())
            .unwrap()
            .capabilities(&MarlinConfig::default())
    }

    fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "refab-marlin-job-{}-{name}.gcode",
            std::process::id()
        ));
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn reads_gcode_lines_with_offsets_and_layers() {
        let text = "; header\nG90\n\n;LAYER:0\nG1 X1 ; move\n;LAYER:1\nG1 X2\n";
        let p = temp_file("read", text);
        let mut f = JobFile::open(&p).unwrap();
        assert_eq!(f.size(), text.len() as u64);
        let a = f.next_line().unwrap().unwrap();
        assert_eq!((a.gcode.as_str(), a.end_offset, a.layer), ("G90", 13, None));
        let b = f.next_line().unwrap().unwrap();
        assert_eq!((b.gcode.as_str(), b.layer), ("G1 X1", Some(0)));
        let c = f.next_line().unwrap().unwrap();
        assert_eq!((c.gcode.as_str(), c.layer), ("G1 X2", Some(1)));
        assert_eq!(c.end_offset, text.len() as u64);
        assert_eq!(f.next_line().unwrap(), None);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn scan_accepts_a_normal_file_and_rejects_bad_ones() {
        let caps = caps();
        let ok = temp_file("ok", "M140 S60\nM104 S200\nM109 S200\nG28\nG1 X1\n");
        assert_eq!(scan(&ok, &caps).unwrap().gcode_lines, 5);

        let hot = temp_file("hot", "M104 S300\n");
        assert!(scan(&hot, &caps).unwrap_err().contains("line 1"));
        let bed = temp_file("bed", "G28\nM190 R130\n");
        assert!(scan(&bed, &caps).unwrap_err().contains("line 2"));
        let tool = temp_file("tool", "T1\nM104 S200\n");
        assert!(scan(&tool, &caps).is_err(), "the printer has one hotend");
        let star = temp_file("star", "M117 a*b\n");
        assert!(scan(&star, &caps).unwrap_err().contains("not streamable"));
        let empty = temp_file("empty", "; nothing\n\n");
        assert!(scan(&empty, &caps).unwrap_err().contains("no G-code"));
        for p in [ok, hot, bed, tool, star, empty] {
            let _ = std::fs::remove_file(p);
        }
    }
}
