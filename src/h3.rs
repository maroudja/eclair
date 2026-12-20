use h3o::{CellIndex, LatLng, Resolution};
use std::collections::HashMap;

const H3_RESOLUTION: Resolution = Resolution::Seven;
const MIN_SPEED_FACTOR: f64 = 0.05;

/// Convert lat/lon to H3 cell index at resolution 7.
pub fn lat_lon_to_h3(lat: f64, lon: f64) -> Result<CellIndex, String> {
    let ll = LatLng::new(lat, lon).map_err(|e| format!("invalid coordinates: {e}"))?;
    Ok(ll.to_cell(H3_RESOLUTION))
}

/// Get the grid path (line of cells) between two H3 cells.
pub fn grid_path(origin: CellIndex, dest: CellIndex) -> Result<Vec<CellIndex>, String> {
    let iter = origin
        .grid_path_cells(dest)
        .map_err(|e| format!("grid path error: {e}"))?;

    iter.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("grid path cell error: {e}"))
}

/// Mean Earth radius, in kilometres.
const EARTH_RADIUS_KM: f64 = 6371.0;
/// Step between two samples of a sampled path: under half the edge of a
/// resolution 7 cell (about 1.2 km), so that no crossed cell is skipped.
const SAMPLE_STEP_KM: f64 = 0.5;

/// The cells crossed between two points. The H3 line of cells first; where
/// H3 cannot draw it (two cells on either side of an icosahedron face whose
/// base cells are not neighbours: « cannot unfold », seen in Martinique),
/// the cells under points sampled along the great circle between them.
pub fn path_cells(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Result<Vec<CellIndex>, String> {
    let origin = lat_lon_to_h3(lat1, lon1)?;
    let dest = lat_lon_to_h3(lat2, lon2)?;
    match grid_path(origin, dest) {
        Ok(path) => Ok(path),
        Err(_) => sampled_path(lat1, lon1, lat2, lon2),
    }
}

/// The cells under points sampled every `SAMPLE_STEP_KM` along the great
/// circle from one point to the other, each cell once, in order.
pub fn sampled_path(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Result<Vec<CellIndex>, String> {
    let (p1, l1, p2, l2) = (lat1.to_radians(), lon1.to_radians(), lat2.to_radians(), lon2.to_radians());
    let h = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * ((l2 - l1) / 2.0).sin().powi(2);
    let angle = 2.0 * h.sqrt().min(1.0).asin();
    let steps = ((angle * EARTH_RADIUS_KM / SAMPLE_STEP_KM).ceil() as usize).max(1);
    let mut cells: Vec<CellIndex> = Vec::new();
    for i in 0..=steps {
        let f = i as f64 / steps as f64;
        let (lat, lon) = if angle < 1e-12 {
            (lat1, lon1)
        } else {
            // Spherical interpolation between the two points.
            let a = ((1.0 - f) * angle).sin() / angle.sin();
            let b = (f * angle).sin() / angle.sin();
            let x = a * p1.cos() * l1.cos() + b * p2.cos() * l2.cos();
            let y = a * p1.cos() * l1.sin() + b * p2.cos() * l2.sin();
            let z = a * p1.sin() + b * p2.sin();
            (z.atan2((x * x + y * y).sqrt()).to_degrees(), y.atan2(x).to_degrees())
        };
        let cell = lat_lon_to_h3(lat, lon)?;
        if cells.last() != Some(&cell) {
            cells.push(cell);
        }
    }
    Ok(cells)
}

/// Compute the harmonic mean of speed factors along an H3 path.
/// Missing hexes default to 1.0 (normal speed).
/// Each factor is clamped to [MIN_SPEED_FACTOR, 1.0].
pub fn compute_path_speed_factor(
    path: &[CellIndex],
    factors: &HashMap<CellIndex, f64>,
) -> f64 {
    if path.is_empty() {
        return 1.0;
    }

    let n = path.len() as f64;
    let sum_reciprocals: f64 = path
        .iter()
        .map(|cell| {
            let f = factors.get(cell).copied().unwrap_or(1.0);
            1.0 / f.clamp(MIN_SPEED_FACTOR, 1.0)
        })
        .sum();

    // Harmonic mean = n / Σ(1/factor_i)
    n / sum_reciprocals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lat_lon_to_h3() {
        let cell = lat_lon_to_h3(48.8566, 2.3522).unwrap();
        assert_eq!(cell.resolution(), Resolution::Seven);
    }

    #[test]
    fn test_grid_path_same_cell() {
        let cell = lat_lon_to_h3(48.8566, 2.3522).unwrap();
        let path = grid_path(cell, cell).unwrap();
        assert_eq!(path.len(), 1);
    }

    #[test]
    fn test_grid_path_nearby() {
        let a = lat_lon_to_h3(48.8566, 2.3522).unwrap(); // Paris
        let b = lat_lon_to_h3(48.8600, 2.3600).unwrap(); // nearby
        let path = grid_path(a, b).unwrap();
        assert!(path.len() >= 1);
    }

    // Fort-de-France and Le Lamentin, Martinique: H3 cannot unfold the line
    // between their cells (eclair-routing 0.1.7, RoseLLM, 2026-12-19).
    const FORT_DE_FRANCE: (f64, f64) = (14.647821, -61.062126);
    const LE_LAMENTIN: (f64, f64) = (14.636808, -60.991071);

    #[test]
    fn test_path_cells_where_h3_cannot_unfold() {
        let (a, b) = (FORT_DE_FRANCE, LE_LAMENTIN);
        let path = path_cells(a.0, a.1, b.0, b.1).unwrap();
        assert_eq!(path.first(), Some(&lat_lon_to_h3(a.0, a.1).unwrap()));
        assert_eq!(path.last(), Some(&lat_lon_to_h3(b.0, b.1).unwrap()));
        assert!(path.len() >= 4, "about 7.7 km: several cells, got {}", path.len());
    }

    #[test]
    fn test_sampled_path_follows_the_h3_line() {
        let (a, b) = ((48.8566, 2.3522), (48.9, 2.6)); // Paris to Chelles, about 19 km
        let line = grid_path(lat_lon_to_h3(a.0, a.1).unwrap(), lat_lon_to_h3(b.0, b.1).unwrap()).unwrap();
        let sampled = sampled_path(a.0, a.1, b.0, b.1).unwrap();
        assert_eq!(sampled.first(), line.first());
        assert_eq!(sampled.last(), line.last());
        let ratio = sampled.len() as f64 / line.len() as f64;
        assert!((0.8..=1.5).contains(&ratio), "{} sampled cells, {} on the line", sampled.len(), line.len());
    }

    #[test]
    fn test_harmonic_mean_all_ones() {
        let path = vec![lat_lon_to_h3(48.8566, 2.3522).unwrap()];
        let factors = HashMap::new();
        let result = compute_path_speed_factor(&path, &factors);
        assert!((result - 1.0).abs() < 1e-10);
    }

    #[test]
    fn test_harmonic_mean_half_speed() {
        let cell = lat_lon_to_h3(48.8566, 2.3522).unwrap();
        let path = vec![cell];
        let mut factors = HashMap::new();
        factors.insert(cell, 0.5);
        let result = compute_path_speed_factor(&path, &factors);
        assert!((result - 0.5).abs() < 1e-10);
    }

    #[test]
    fn test_harmonic_mean_mixed() {
        // Use distant points to ensure different H3 cells
        let a = lat_lon_to_h3(48.8566, 2.3522).unwrap(); // Paris
        let b = lat_lon_to_h3(45.7640, 4.8357).unwrap(); // Lyon
        assert_ne!(a, b);
        let path = vec![a, b];
        let mut factors = HashMap::new();
        factors.insert(a, 1.0);
        factors.insert(b, 0.5);
        let result = compute_path_speed_factor(&path, &factors);
        // Harmonic mean of [1.0, 0.5] = 2 / (1/1 + 1/0.5) = 2/3 ≈ 0.6667
        assert!((result - 2.0 / 3.0).abs() < 1e-10);
    }
}
