//! Synthetic G-code for the tests (never for a real printer): a slicer-like
//! PLA header the policy can read (material, nozzle, temperatures, time,
//! absolute moves for the extents), a 20 mm "cube" of `moves` moves, and an
//! end. Every move of the body carries a coordinate no other line has, so a
//! test can count how often the fake printer ran it.

/// The marker on the body's first move.
pub const FIRST_MOVE: &str = "X100.001";
/// The marker on the body's last move.
pub const LAST_MOVE: &str = "X100.999";

/// A PLA cube: 210/60 °C, 0.4 mm nozzle, a 60 s estimate, 20×20×20 mm at the
/// bed's middle, with `moves` moves (at least 2).
pub fn cube(moves: usize) -> Vec<u8> {
    let moves = moves.max(2);
    let mut text = String::from(
        ";FLAVOR:Marlin\n;TIME:60\n;MATERIAL:PLA\n; nozzle_diameter = 0.4\n\
         M140 S60\nM104 S210\nM190 S60\nM109 S210\nG28\nG90\nM82\nG92 E0\nG1 Z0.2 F3000\n",
    );
    for i in 0..moves {
        let x = if i == 0 {
            FIRST_MOVE.trim_start_matches('X').to_owned()
        } else if i == moves - 1 {
            LAST_MOVE.trim_start_matches('X').to_owned()
        } else {
            format!("{:.3}", 100.0 + (i % 20) as f64)
        };
        let y = 100 + (i / 20) % 20;
        let z = 0.2 + ((i / 400) as f64) * 0.2;
        text.push_str(&format!(
            "G1 X{x} Y{y} Z{z:.1} E{:.2} F1500\n",
            i as f64 * 0.05
        ));
    }
    text.push_str("G1 X100 Y100 Z20 F3000\nM104 S0\nM140 S0\nM84\n");
    text.into_bytes()
}

/// How often the device ran a line holding `marker`.
pub fn ran(executed: &[String], marker: &str) -> usize {
    executed.iter().filter(|l| l.contains(marker)).count()
}
