//! Region selection for the object detector.
//!
//! Ported from Frigate so the regions (and therefore detector CPU and
//! accuracy) match the Python implementation. Coordinates are in the detect
//! frame; boxes are `Rect` in pixels.

use strazh_core::Rect;

/// Frigate's region grid is 8x8 cells.
pub const GRID_SIZE: usize = 8;

/// Minimum region size for a model.
///
/// Models smaller than 320 use their largest dimension (rounded up to a
/// multiple of 4); larger models use 320 so small motion areas can be
/// upscaled without feeding a huge region to the detector.
pub fn get_min_region_size(model_width: u32, model_height: u32) -> u32 {
    let largest = model_width.max(model_height);

    if largest < 320 {
        if largest % 4 == 0 {
            largest
        } else {
            largest.div_ceil(4) * 4
        }
    } else {
        320
    }
}

/// Square region around `bbox`, at least `min_region`, clamped to the frame.
///
/// Mirrors `calculate_region` from Frigate's `util/image.py`:
/// size is the longest edge times `multiplier`, rounded down to a multiple of
/// 4; the region is centered on the box and shifted inside the frame.
pub fn calculate_region(
    frame_width: u32,
    frame_height: u32,
    bbox: Rect,
    min_region: u32,
    multiplier: f32,
) -> Rect {
    let longest = bbox.w.max(bbox.h) as f32;
    let mut size = ((longest * multiplier) as u32) / 4 * 4;

    if size < min_region {
        size = min_region;
    }

    let center_x = bbox.x as f32 + bbox.w as f32 / 2.0;
    let center_y = bbox.y as f32 + bbox.h as f32 / 2.0;

    let mut x = (center_x - size as f32 / 2.0) as i64;
    let mut y = (center_y - size as f32 / 2.0) as i64;

    let max_x = frame_width as i64 - size as i64;
    let max_y = frame_height as i64 - size as i64;

    if x < 0 {
        x = 0;
    } else if x > max_x {
        x = max_x.max(0);
    }

    if y < 0 {
        y = 0;
    } else if y > max_y {
        y = max_y.max(0);
    }

    Rect::new(x as u32, y as u32, size, size)
}

/// Largest region that still keeps the box at >= 10% of its area.
fn get_cluster_boundary(bbox: Rect, min_region: u32) -> (i64, i64, i64, i64) {
    let box_width = bbox.w as f32;
    let box_height = bbox.h as f32;
    let max_region_area = (box_width * box_height).abs() / 0.1;
    let max_region_size = (min_region as f32).max(max_region_area.sqrt());

    let center_x = box_width / 2.0 + bbox.x as f32;
    let center_y = box_height / 2.0 + bbox.y as f32;

    let max_x_dist = max_region_size - box_width / 2.0 * 1.1;
    let max_y_dist = max_region_size - box_height / 2.0 * 1.1;

    let x = (center_x - max_x_dist) as i64;
    let y = (center_y - max_y_dist) as i64;
    let x2 = (center_x + max_x_dist) as i64;
    let y2 = (center_y + max_y_dist) as i64;

    (x, y, x2 - x, y2 - y)
}

fn box_inside_signed(boundary: (i64, i64, i64, i64), bbox: Rect) -> bool {
    let (bx, by, bw, bh) = boundary;
    let bx2 = bx + bw;
    let by2 = by + bh;

    bbox.x as i64 >= bx
        && bbox.y as i64 >= by
        && (bbox.x + bbox.w) as i64 <= bx2
        && (bbox.y + bbox.h) as i64 <= by2
}

/// Group boxes that can share one detector region.
pub fn get_cluster_candidates(
    frame_width: u32,
    frame_height: u32,
    min_region: u32,
    boxes: &[Rect],
) -> Vec<Vec<usize>> {
    let mut candidates: Vec<Vec<usize>> = Vec::new();
    let mut used = vec![false; boxes.len()];

    for current in 0..boxes.len() {
        if used[current] {
            continue;
        }

        let mut cluster = vec![current];
        used[current] = true;
        let boundary = get_cluster_boundary(boxes[current], min_region);

        for compare in 0..boxes.len() {
            if used[compare] {
                continue;
            }

            if !box_inside_signed(boundary, boxes[compare]) {
                continue;
            }

            let mut potential = cluster.clone();
            potential.push(compare);
            let region =
                get_cluster_region(frame_width, frame_height, min_region, &potential, boxes);

            let mut should_cluster = true;
            if region.w > min_region {
                for &index in &potential {
                    let box_area = boxes[index].area() as f32;
                    if box_area / (region.area() as f32) < 0.05 {
                        should_cluster = false;
                        break;
                    }
                }
            }

            if should_cluster {
                cluster.push(compare);
                used[compare] = true;
            }
        }

        candidates.push(cluster);
    }

    // Frigate returns unique clusters sorted by index.
    let mut unique: Vec<Vec<usize>> = Vec::new();
    for mut cluster in candidates {
        cluster.sort_unstable();
        if !unique.contains(&cluster) {
            unique.push(cluster);
        }
    }

    unique
}

/// Bounding region covering a cluster of boxes.
pub fn get_cluster_region(
    frame_width: u32,
    frame_height: u32,
    min_region: u32,
    cluster: &[usize],
    boxes: &[Rect],
) -> Rect {
    get_cluster_region_with_grid(frame_width, frame_height, min_region, cluster, boxes, None)
}

/// Frigate-compatible region for a motion cluster, optionally adjusted by a
/// learned 8x8 region grid.
///
/// Fix from Frigate 0.19 (3ecd17e66): when the learned size is used, the
/// region is built with `multiplier = 1` (the learned size is already a
/// width) and from an unclamped box, so edge regions shift into the frame
/// instead of shrinking.
pub fn get_cluster_region_with_grid(
    frame_width: u32,
    frame_height: u32,
    min_region: u32,
    cluster: &[usize],
    boxes: &[Rect],
    grid: Option<&RegionGrid>,
) -> Rect {
    let mut min_x = frame_width;
    let mut min_y = frame_height;
    let mut max_x = 0;
    let mut max_y = 0;

    for &index in cluster {
        let bbox = boxes[index];
        min_x = min_x.min(bbox.x);
        min_y = min_y.min(bbox.y);
        max_x = max_x.max(bbox.x + bbox.w);
        max_y = max_y.max(bbox.y + bbox.h);
    }

    let bbox = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
    let region = calculate_region(frame_width, frame_height, bbox, min_region, 1.35);

    let Some(grid) = grid else {
        return region;
    };

    let centroid_x = region.x as f32 + region.w as f32 / 2.0;
    let centroid_y = region.y as f32 + region.h as f32 / 2.0;
    let grid_x = ((centroid_x / frame_width as f32) * GRID_SIZE as f32) as usize;
    let grid_y = ((centroid_y / frame_height as f32) * GRID_SIZE as f32) as usize;

    if grid_x >= GRID_SIZE || grid_y >= GRID_SIZE {
        return region;
    }

    let cell = &grid.cells[grid_x][grid_y];
    if cell.sizes.is_empty() {
        return region;
    }

    let calculated_size = region.w as f32 / frame_width as f32;
    let lower = cell.mean - cell.std_dev;
    let upper = cell.mean + cell.std_dev;

    if (lower..=upper).contains(&calculated_size) || calculated_size > upper {
        return region;
    }

    let size = cell.mean * frame_width as f32;
    calculate_region(
        frame_width,
        frame_height,
        Rect::new(
            (centroid_x - size / 2.0) as i64 as u32,
            (centroid_y - size / 2.0) as i64 as u32,
            size as u32,
            size as u32,
        ),
        min_region,
        1.0,
    )
}

/// One cell of the learned region grid.
#[derive(Debug, Clone, Default)]
pub struct RegionCell {
    /// Relative region widths recorded for objects in this cell.
    pub sizes: Vec<f32>,
    pub x: usize,
    pub y: usize,
    pub mean: f32,
    pub std_dev: f32,
}

/// 8x8 grid of learned region sizes, indexed `[x][y]` like Frigate.
#[derive(Debug, Clone)]
pub struct RegionGrid {
    pub cells: Vec<Vec<RegionCell>>,
}

impl Default for RegionGrid {
    fn default() -> Self {
        let cells = (0..GRID_SIZE)
            .map(|x| {
                (0..GRID_SIZE)
                    .map(|y| RegionCell {
                        x,
                        y,
                        ..RegionCell::default()
                    })
                    .collect()
            })
            .collect();

        Self { cells }
    }
}

impl RegionGrid {
    /// Build a grid from recorded relative sizes per cell.
    ///
    /// `sizes` is row-major: `sizes[x * GRID_SIZE + y]` is the list for cell
    /// `(x, y)`.
    pub fn from_sizes(sizes: &[Vec<f32>]) -> Self {
        assert_eq!(sizes.len(), GRID_SIZE * GRID_SIZE, "grid size mismatch");
        let mut grid = Self::default();

        for x in 0..GRID_SIZE {
            for y in 0..GRID_SIZE {
                let cell_sizes = sizes[x * GRID_SIZE + y].clone();
                let mean = if cell_sizes.is_empty() {
                    0.0
                } else {
                    cell_sizes.iter().sum::<f32>() / cell_sizes.len() as f32
                };
                let variance = if cell_sizes.is_empty() {
                    0.0
                } else {
                    cell_sizes
                        .iter()
                        .map(|value| (value - mean).powi(2))
                        .sum::<f32>()
                        / cell_sizes.len() as f32
                };

                grid.cells[x][y].mean = mean;
                grid.cells[x][y].std_dev = variance.sqrt();
                grid.cells[x][y].sizes = cell_sizes;
            }
        }

        grid
    }
}

/// The 8 most popular grid cells as startup regions.
///
/// An empty grid returns no regions, which is the correct first-run behavior:
/// the first frames use motion regions only.
pub fn get_startup_regions(
    frame_width: u32,
    frame_height: u32,
    min_region: u32,
    grid: &RegionGrid,
) -> Vec<Rect> {
    let mut cells: Vec<&RegionCell> = grid.cells.iter().flatten().collect();
    cells.sort_by_key(|cell| std::cmp::Reverse(cell.sizes.len()));

    let mut regions = Vec::new();

    for cell in cells.into_iter().take(GRID_SIZE) {
        if cell.sizes.is_empty() {
            break;
        }

        let x = frame_width as f32 / GRID_SIZE as f32 * (0.5 + cell.x as f32);
        let y = frame_height as f32 / GRID_SIZE as f32 * (0.5 + cell.y as f32);
        let size = (cell.mean * frame_width as f32).max(1.0);

        let bbox = Rect::new(
            (x - size / 2.0).max(0.0) as u32,
            (y - size / 2.0).max(0.0) as u32,
            size as u32,
            size as u32,
        );

        regions.push(calculate_region(
            frame_width,
            frame_height,
            bbox,
            min_region,
            1.0,
        ));
    }

    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_region_size_matches_frigate() {
        assert_eq!(get_min_region_size(320, 320), 320);
        assert_eq!(get_min_region_size(640, 640), 320);
        assert_eq!(get_min_region_size(300, 300), 300);
        assert_eq!(get_min_region_size(301, 301), 304);
        assert_eq!(get_min_region_size(200, 150), 200);
    }

    #[test]
    fn calculate_region_uses_min_size_and_clamps_top_left() {
        let bbox = Rect::new(100, 100, 50, 50);
        let region = calculate_region(1280, 720, bbox, 320, 2.0);
        assert_eq!(region, Rect::new(0, 0, 320, 320));
    }

    #[test]
    fn calculate_region_clamps_bottom_right() {
        let bbox = Rect::new(1200, 600, 50, 50);
        let region = calculate_region(1280, 720, bbox, 320, 2.0);
        assert_eq!(region, Rect::new(960, 400, 320, 320));
    }

    #[test]
    fn calculate_region_centers_on_box() {
        let bbox = Rect::new(600, 300, 100, 100);
        let region = calculate_region(1280, 720, bbox, 320, 2.0);
        assert_eq!(region, Rect::new(490, 190, 320, 320));
    }

    #[test]
    fn cluster_merges_near_boxes() {
        let boxes = vec![Rect::new(100, 100, 40, 40), Rect::new(130, 120, 40, 40)];
        let clusters = get_cluster_candidates(1280, 720, 320, &boxes);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0], vec![0, 1]);
    }

    #[test]
    fn cluster_splits_far_boxes() {
        let boxes = vec![Rect::new(50, 50, 40, 40), Rect::new(1000, 600, 40, 40)];
        let clusters = get_cluster_candidates(1280, 720, 320, &boxes);
        assert_eq!(clusters.len(), 2);
    }

    #[test]
    fn cluster_region_covers_all_boxes() {
        let boxes = vec![Rect::new(100, 100, 40, 40), Rect::new(200, 150, 40, 40)];
        let region = get_cluster_region(1280, 720, 320, &[0, 1], &boxes);
        assert!(region.x <= 100);
        assert!(region.y <= 100);
        assert!(region.x + region.w >= 240);
        assert!(region.y + region.h >= 190);
        assert!(region.w >= 320 && region.h >= 320);
    }

    #[test]
    fn learned_region_is_not_doubled() {
        let boxes = [Rect::new(600, 300, 20, 20)];
        let mut grid = RegionGrid::default();
        // Cell (3,2) for centroid (610,310) in a 1280x720 frame.
        grid.cells[3][2].sizes = vec![0.5, 0.5, 0.5];
        grid.cells[3][2].mean = 0.5;
        grid.cells[3][2].std_dev = 0.0;

        let region = get_cluster_region_with_grid(1280, 720, 320, &[0], &boxes, Some(&grid));

        // Learned size = 0.5 * 1280 = 640; multiplier must stay 1.
        assert!(region.w <= 640 + 4, "region was doubled: {}", region.w);
    }

    #[test]
    fn empty_grid_has_no_startup_regions() {
        let grid = RegionGrid::default();
        assert!(get_startup_regions(1280, 720, 320, &grid).is_empty());
    }

    #[test]
    fn startup_regions_use_popular_cells() {
        let mut grid = RegionGrid::default();
        grid.cells[2][3].sizes = vec![0.2, 0.25, 0.22];
        grid.cells[2][3].mean = 0.22;
        grid.cells[5][1].sizes = vec![0.3];
        grid.cells[5][1].mean = 0.3;

        let regions = get_startup_regions(1280, 720, 320, &grid);
        assert_eq!(regions.len(), 2);
        assert!(regions.iter().all(|r| r.w >= 320 && r.h >= 320));
    }
}
