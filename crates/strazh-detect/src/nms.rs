//! NMS, consolidation and object filters.
//!
//! Ported from Frigate's `reduce_detections` (`frigate/util/object.py`) and
//! `FilterConfig` (`frigate/config/camera/objects.py`). Boxes are in frame
//! pixels; `region` is kept so edge-clipped detections can be down-weighted.

use std::collections::{BTreeMap, HashMap};

use strazh_core::Rect;

/// One detection with its frame box and the region it came from.
#[derive(Debug, Clone)]
pub struct ScoredDetection {
    pub label: String,
    pub score: f32,
    /// Frame pixels.
    pub rect: Rect,
    /// Region used for this detection (frame pixels).
    pub region: Rect,
}

impl ScoredDetection {
    pub fn new(label: impl Into<String>, score: f32, rect: Rect, region: Rect) -> Self {
        Self {
            label: label.into(),
            score,
            rect,
            region,
        }
    }

    /// Frigate marks a box clipped when it touches the region border and the
    /// region is not itself at the frame edge. Clipped detections get a 0.6
    /// score cap before NMS.
    pub fn clipped(&self, frame_width: u32, frame_height: u32) -> bool {
        let region_right = self.region.x + self.region.w;
        let region_bottom = self.region.y + self.region.h;
        let box_right = self.rect.x + self.rect.w;
        let box_bottom = self.rect.y + self.rect.h;

        (self.region.x > 5 && self.rect.x.saturating_sub(self.region.x) <= 5)
            || (self.region.y > 5 && self.rect.y.saturating_sub(self.region.y) <= 5)
            || (frame_width.saturating_sub(region_right) > 5
                && region_right.saturating_sub(box_right) <= 5)
            || (frame_height.saturating_sub(region_bottom) > 5
                && region_bottom.saturating_sub(box_bottom) <= 5)
    }
}

/// NMS and consolidation thresholds.
#[derive(Debug, Clone)]
pub struct NmsConfig {
    pub default_nms: f32,
    pub label_nms: HashMap<String, f32>,
    pub default_consolidation: f32,
    pub label_consolidation: HashMap<String, f32>,
}

impl Default for NmsConfig {
    fn default() -> Self {
        Self {
            default_nms: 0.4,
            label_nms: HashMap::from([("car".to_string(), 0.6)]),
            default_consolidation: 0.9,
            label_consolidation: HashMap::from([
                ("car".to_string(), 0.8),
                ("face".to_string(), 0.5),
            ]),
        }
    }
}

impl NmsConfig {
    pub fn nms_threshold(&self, label: &str) -> f32 {
        self.label_nms
            .get(label)
            .copied()
            .unwrap_or(self.default_nms)
    }

    pub fn consolidation_threshold(&self, label: &str) -> f32 {
        self.label_consolidation
            .get(label)
            .copied()
            .unwrap_or(self.default_consolidation)
    }
}

fn intersection_area(a: &Rect, b: &Rect) -> u64 {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.w).min(b.x + b.w);
    let y2 = (a.y + a.h).min(b.y + b.h);

    if x2 <= x1 || y2 <= y1 {
        0
    } else {
        (x2 - x1) as u64 * (y2 - y1) as u64
    }
}

/// IoU in `0.0..=1.0`.
pub fn intersection_over_union(a: &Rect, b: &Rect) -> f32 {
    let intersection = intersection_area(a, b);
    if intersection == 0 {
        return 0.0;
    }

    let union = a.area() + b.area() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f32 / union as f32
    }
}

/// Apply edge-score capping, NMS and consolidation per label.
pub fn reduce_detections(
    frame_width: u32,
    frame_height: u32,
    detections: Vec<ScoredDetection>,
    config: &NmsConfig,
) -> Vec<ScoredDetection> {
    let mut groups: BTreeMap<String, Vec<ScoredDetection>> = BTreeMap::new();

    for detection in detections {
        groups
            .entry(detection.label.clone())
            .or_default()
            .push(detection);
    }

    let mut output = Vec::new();

    for (label, mut group) in groups {
        let nms_threshold = config.nms_threshold(&label);
        let consolidation_threshold = config.consolidation_threshold(&label);

        for detection in &mut group {
            if detection.clipped(frame_width, frame_height) {
                detection.score = 0.6;
            }
        }

        group.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut kept: Vec<ScoredDetection> = Vec::new();
        for detection in group {
            if kept
                .iter()
                .any(|other| intersection_over_union(&other.rect, &detection.rect) > nms_threshold)
            {
                continue;
            }
            kept.push(detection);
        }

        // Consolidation: drop a smaller box that is mostly inside a larger
        // one of the same label. Frigate skips pairs whose area ratio is < 5%.
        kept.sort_by_key(|detection| detection.rect.area());
        let mut consolidated = Vec::new();

        for (index, detection) in kept.iter().enumerate() {
            let mut drop = false;

            for larger in kept.iter().skip(index + 1) {
                let detection_area = detection.rect.area();
                let larger_area = larger.rect.area();

                if detection_area == 0 || (detection_area as f32 / larger_area as f32) < 0.05 {
                    continue;
                }

                let overlap =
                    intersection_area(&detection.rect, &larger.rect) as f32 / detection_area as f32;

                if overlap > consolidation_threshold {
                    drop = true;
                    break;
                }
            }

            if !drop {
                consolidated.push(detection.clone());
            }
        }

        output.extend(consolidated);
    }

    output
}

/// Per-label object filter.
#[derive(Debug, Clone)]
pub struct ObjectFilter {
    pub min_area: f32,
    pub max_area: f32,
    pub min_ratio: f32,
    pub max_ratio: f32,
    pub min_score: f32,
}

impl Default for ObjectFilter {
    fn default() -> Self {
        Self {
            min_area: 0.0,
            max_area: 24_000_000.0,
            min_ratio: 0.0,
            max_ratio: 24_000_000.0,
            min_score: 0.5,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ObjectFilters {
    /// Labels to track. Empty means all labels pass.
    pub track: Vec<String>,
    pub filters: HashMap<String, ObjectFilter>,
}

impl ObjectFilters {
    pub fn filter_for(&self, label: &str) -> ObjectFilter {
        self.filters.get(label).cloned().unwrap_or_default()
    }
}

/// `true` when the detection should be dropped.
pub fn is_object_filtered(
    label: &str,
    score: f32,
    rect: Rect,
    filters: &ObjectFilters,
    frame_area: u64,
) -> bool {
    if !filters.track.is_empty() && !filters.track.iter().any(|tracked| tracked == label) {
        return true;
    }

    let filter = filters.filter_for(label);
    let area = rect.area() as f32;
    let ratio = rect.w as f32 / rect.h.max(1) as f32;

    let min_area = if filter.min_area <= 1.0 {
        filter.min_area * frame_area as f32
    } else {
        filter.min_area
    };
    let max_area = if filter.max_area <= 1.0 {
        filter.max_area * frame_area as f32
    } else {
        filter.max_area
    };

    area < min_area
        || area > max_area
        || score < filter.min_score
        || ratio < filter.min_ratio
        || ratio > filter.max_ratio
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det(label: &str, score: f32, rect: Rect) -> ScoredDetection {
        ScoredDetection::new(label, score, rect, Rect::new(0, 0, 1280, 720))
    }

    #[test]
    fn nms_suppresses_overlapping_same_label() {
        let detections = vec![
            det("person", 0.9, Rect::new(100, 100, 100, 200)),
            det("person", 0.8, Rect::new(110, 110, 100, 200)),
        ];

        let reduced = reduce_detections(1280, 720, detections, &NmsConfig::default());
        assert_eq!(reduced.len(), 1);
        assert_eq!(reduced[0].score, 0.9);
    }

    #[test]
    fn nms_keeps_different_labels() {
        let detections = vec![
            det("person", 0.9, Rect::new(100, 100, 100, 200)),
            det("car", 0.8, Rect::new(110, 110, 100, 200)),
        ];

        let reduced = reduce_detections(1280, 720, detections, &NmsConfig::default());
        assert_eq!(reduced.len(), 2);
    }

    #[test]
    fn nms_uses_per_label_threshold() {
        // IoU is ~0.47. Default 0.4 suppresses, car 0.6 keeps.
        let boxes = (Rect::new(100, 100, 100, 100), Rect::new(140, 100, 100, 100));
        let iou = intersection_over_union(&boxes.0, &boxes.1);
        assert!(iou > 0.4 && iou < 0.6, "iou={iou}");

        let person = reduce_detections(
            1280,
            720,
            vec![det("person", 0.9, boxes.0), det("person", 0.8, boxes.1)],
            &NmsConfig::default(),
        );
        assert_eq!(person.len(), 1);

        let car = reduce_detections(
            1280,
            720,
            vec![det("car", 0.9, boxes.0), det("car", 0.8, boxes.1)],
            &NmsConfig::default(),
        );
        assert_eq!(car.len(), 2);
    }

    #[test]
    fn consolidation_drops_small_box_inside_large() {
        let detections = vec![
            det("person", 0.9, Rect::new(100, 100, 200, 200)),
            det("person", 0.7, Rect::new(120, 120, 50, 50)),
        ];

        let reduced = reduce_detections(1280, 720, detections, &NmsConfig::default());
        assert_eq!(reduced.len(), 1);
        assert_eq!(reduced[0].rect, Rect::new(100, 100, 200, 200));
    }

    #[test]
    fn filters_by_track_label() {
        let filters = ObjectFilters {
            track: vec!["person".into()],
            ..ObjectFilters::default()
        };
        let rect = Rect::new(0, 0, 100, 100);
        assert!(!is_object_filtered(
            "person",
            0.9,
            rect,
            &filters,
            1280 * 720
        ));
        assert!(is_object_filtered("car", 0.9, rect, &filters, 1280 * 720));
    }

    #[test]
    fn filters_by_area_score_and_ratio() {
        let mut filters = ObjectFilters::default();
        filters.filters.insert(
            "person".into(),
            ObjectFilter {
                min_area: 5000.0,
                max_area: 20000.0,
                min_ratio: 0.3,
                max_ratio: 3.0,
                min_score: 0.7,
            },
        );

        let small = Rect::new(0, 0, 10, 10);
        assert!(is_object_filtered(
            "person",
            0.9,
            small,
            &filters,
            1280 * 720
        ));

        let good = Rect::new(0, 0, 100, 100);
        assert!(!is_object_filtered(
            "person",
            0.9,
            good,
            &filters,
            1280 * 720
        ));
        assert!(is_object_filtered(
            "person",
            0.5,
            good,
            &filters,
            1280 * 720
        ));

        let wide = Rect::new(0, 0, 300, 50);
        assert!(is_object_filtered(
            "person",
            0.9,
            wide,
            &filters,
            1280 * 720
        ));
    }

    #[test]
    fn edge_clipped_detection_gets_score_cap() {
        let region = Rect::new(100, 100, 320, 320);
        let detection = ScoredDetection::new("person", 0.99, Rect::new(100, 100, 40, 40), region);
        assert!(detection.clipped(1280, 720));

        let reduced = reduce_detections(1280, 720, vec![detection], &NmsConfig::default());
        assert_eq!(reduced[0].score, 0.6);
    }
}
