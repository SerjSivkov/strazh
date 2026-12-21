//! IOU tracker with velocity prediction.

use strazh_core::Rect;
use strazh_detect::{intersection_over_union, ScoredDetection};

#[derive(Debug, Clone)]
pub struct TrackConfig {
    /// Minimum IoU to match a detection to a track.
    pub iou_threshold: f32,
    /// Fallback center-distance match as a fraction of the largest box edge.
    pub center_distance_ratio: f32,
    /// How many frames a track survives without a detection.
    pub max_disappeared: u32,
    /// `motionless_count` at which an object is considered stationary.
    pub stationary_threshold: u32,
    /// Number of positions kept per track.
    pub history: usize,
    /// Center movement (pixels) below which a frame counts as motionless.
    pub stationary_distance: f32,
}

impl Default for TrackConfig {
    fn default() -> Self {
        Self {
            iou_threshold: 0.2,
            center_distance_ratio: 0.5,
            max_disappeared: 10,
            stationary_threshold: 50,
            history: 10,
            stationary_distance: 2.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackedObject {
    pub id: u64,
    pub label: String,
    pub score: f32,
    /// Last matched detection box in frame pixels.
    pub rect: Rect,
    /// Predicted box for the next frame (used for matching).
    pub estimate: Rect,
    /// Region that produced the detection.
    pub region: Rect,
    /// Smoothed center velocity in pixels per update.
    pub velocity: (f32, f32),
    /// Consecutive frames with negligible movement.
    pub motionless_count: u32,
    /// Consecutive frames without a detection.
    pub disappeared: u32,
    pub frame_time: f64,
    pub start_time: f64,
    pub positions: Vec<(f64, Rect)>,
}

impl TrackedObject {
    pub fn is_stationary(&self, threshold: u32) -> bool {
        self.motionless_count >= threshold
    }

    pub fn center(&self) -> (f32, f32) {
        (
            self.rect.x as f32 + self.rect.w as f32 / 2.0,
            self.rect.y as f32 + self.rect.h as f32 / 2.0,
        )
    }

    fn update(&mut self, detection: &ScoredDetection, frame_time: f64, config: &TrackConfig) {
        let (old_x, old_y) = self.center();
        let (new_x, new_y) = center(&detection.rect);
        let dx = new_x - old_x;
        let dy = new_y - old_y;

        self.velocity = (
            0.5 * self.velocity.0 + 0.5 * dx,
            0.5 * self.velocity.1 + 0.5 * dy,
        );

        if dx.abs() <= config.stationary_distance && dy.abs() <= config.stationary_distance {
            self.motionless_count += 1;
        } else {
            self.motionless_count = 0;
        }

        self.score = 0.7 * self.score + 0.3 * detection.score;
        self.rect = detection.rect;
        self.estimate = translate(&detection.rect, self.velocity);
        self.region = detection.region;
        self.frame_time = frame_time;
        self.disappeared = 0;

        self.positions.push((frame_time, detection.rect));
        if self.positions.len() > config.history {
            self.positions.remove(0);
        }
    }
}

pub struct Tracker {
    config: TrackConfig,
    next_id: u64,
    tracks: Vec<TrackedObject>,
}

impl Tracker {
    pub fn new(config: TrackConfig) -> Self {
        Self {
            config,
            next_id: 1,
            tracks: Vec::new(),
        }
    }

    pub fn config(&self) -> &TrackConfig {
        &self.config
    }

    pub fn tracks(&self) -> &[TrackedObject] {
        &self.tracks
    }

    /// Match detections to tracks and return all active tracks (including
    /// tracks coasting through a missed detection).
    /// P1.9: return a borrowed slice instead of cloning every tracked object
    /// (including position history) on every frame.
    pub fn update(
        &mut self,
        frame_time: f64,
        detections: Vec<ScoredDetection>,
    ) -> &[TrackedObject] {
        let mut matched_tracks = vec![false; self.tracks.len()];
        let mut matched_detections = vec![false; detections.len()];

        // Candidate pairs, best IoU first.
        let mut candidates: Vec<(f32, usize, usize)> = Vec::new();
        for (track_index, track) in self.tracks.iter().enumerate() {
            for (detection_index, detection) in detections.iter().enumerate() {
                if track.label != detection.label {
                    continue;
                }
                let iou = intersection_over_union(&track.estimate, &detection.rect);
                if iou > self.config.iou_threshold {
                    // IoU matches rank above center-distance matches.
                    candidates.push((iou + 1.0, track_index, detection_index));
                } else {
                    let (track_x, track_y) = center(&track.estimate);
                    let (detection_x, detection_y) = center(&detection.rect);
                    let distance =
                        ((track_x - detection_x).powi(2) + (track_y - detection_y).powi(2)).sqrt();
                    let scale = track
                        .estimate
                        .w
                        .max(track.estimate.h)
                        .max(detection.rect.w)
                        .max(detection.rect.h) as f32;
                    let max_distance = scale * self.config.center_distance_ratio;

                    if max_distance > 0.0 && distance <= max_distance {
                        candidates.push((
                            1.0 - distance / max_distance,
                            track_index,
                            detection_index,
                        ));
                    }
                }
            }
        }

        candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        for (_, track_index, detection_index) in candidates {
            if matched_tracks[track_index] || matched_detections[detection_index] {
                continue;
            }
            matched_tracks[track_index] = true;
            matched_detections[detection_index] = true;
            self.tracks[track_index].update(&detections[detection_index], frame_time, &self.config);
        }

        for (index, track) in self.tracks.iter_mut().enumerate() {
            if !matched_tracks[index] {
                track.disappeared += 1;
                track.estimate = translate(&track.rect, track.velocity);
            }
        }

        for (index, detection) in detections.into_iter().enumerate() {
            if matched_detections[index] {
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            self.tracks.push(TrackedObject {
                id,
                label: detection.label,
                score: detection.score,
                rect: detection.rect,
                estimate: detection.rect,
                region: detection.region,
                velocity: (0.0, 0.0),
                motionless_count: 0,
                disappeared: 0,
                frame_time,
                start_time: frame_time,
                positions: vec![(frame_time, detection.rect)],
            });
        }

        self.tracks
            .retain(|track| track.disappeared <= self.config.max_disappeared);

        &self.tracks
    }
}

fn center(rect: &Rect) -> (f32, f32) {
    (
        rect.x as f32 + rect.w as f32 / 2.0,
        rect.y as f32 + rect.h as f32 / 2.0,
    )
}

fn translate(rect: &Rect, velocity: (f32, f32)) -> Rect {
    Rect::new(
        (rect.x as f32 + velocity.0).max(0.0) as u32,
        (rect.y as f32 + velocity.1).max(0.0) as u32,
        rect.w,
        rect.h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detection(label: &str, rect: Rect) -> ScoredDetection {
        ScoredDetection::new(label, 0.9, rect, Rect::new(0, 0, 1280, 720))
    }

    #[test]
    fn overlapping_detections_keep_one_id() {
        let mut tracker = Tracker::new(TrackConfig::default());
        let first = tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        assert_eq!(first.len(), 1);
        let id = first[0].id;

        let second = tracker.update(0.2, vec![detection("person", Rect::new(105, 100, 50, 100))]);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, id);
        assert_eq!(second[0].disappeared, 0);
    }

    #[test]
    fn far_detection_creates_new_id() {
        let mut tracker = Tracker::new(TrackConfig::default());
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let tracks = tracker.update(0.2, vec![detection("person", Rect::new(900, 600, 50, 100))]);
        assert_eq!(tracks.len(), 2);
        assert_ne!(tracks[0].id, tracks[1].id);
    }

    #[test]
    fn different_labels_do_not_match() {
        let mut tracker = Tracker::new(TrackConfig::default());
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let tracks = tracker.update(0.2, vec![detection("car", Rect::new(100, 100, 50, 100))]);
        assert_eq!(tracks.len(), 2);
    }

    #[test]
    fn track_coasts_then_disappears() {
        let mut tracker = Tracker::new(TrackConfig {
            max_disappeared: 2,
            ..TrackConfig::default()
        });
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);

        let after_one = tracker.update(0.2, vec![]);
        assert_eq!(after_one.len(), 1);
        assert_eq!(after_one[0].disappeared, 1);

        let after_two = tracker.update(0.4, vec![]);
        assert_eq!(after_two.len(), 1);
        assert_eq!(after_two[0].disappeared, 2);

        let after_three = tracker.update(0.6, vec![]);
        assert!(after_three.is_empty());
    }

    #[test]
    fn stationary_count_increments_without_movement() {
        let mut tracker = Tracker::new(TrackConfig::default());
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let tracks = tracker.update(0.2, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        assert_eq!(tracks[0].motionless_count, 1);
        assert!(tracks[0].is_stationary(1));
    }

    #[test]
    fn moving_object_resets_stationary_count() {
        let mut tracker = Tracker::new(TrackConfig::default());
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        tracker.update(0.2, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let tracks = tracker.update(0.4, vec![detection("person", Rect::new(120, 100, 50, 100))]);
        assert_eq!(tracks[0].motionless_count, 0);
    }

    #[test]
    fn velocity_predicts_next_box() {
        let mut tracker = Tracker::new(TrackConfig {
            iou_threshold: 0.1,
            ..TrackConfig::default()
        });
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        tracker.update(0.2, vec![detection("person", Rect::new(110, 100, 50, 100))]);

        // Move another 10 px; the predicted estimate should still overlap.
        let tracks = tracker.update(0.4, vec![detection("person", Rect::new(120, 100, 50, 100))]);
        assert_eq!(tracks.len(), 1);
        assert!(tracks[0].velocity.0 > 0.0);
    }

    #[test]
    fn center_fallback_matches_fast_object() {
        let mut tracker = Tracker::new(TrackConfig::default());
        let first = tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let id = first[0].id;

        // IoU is low (0.11) but the centers are 40 px apart; the fallback
        // should keep the same track.
        let tracks = tracker.update(0.2, vec![detection("person", Rect::new(140, 100, 50, 100))]);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, id);
    }

    #[test]
    fn center_fallback_does_not_match_far_object() {
        let mut tracker = Tracker::new(TrackConfig::default());
        tracker.update(0.0, vec![detection("person", Rect::new(100, 100, 50, 100))]);
        let tracks = tracker.update(0.2, vec![detection("person", Rect::new(300, 100, 50, 100))]);
        assert_eq!(tracks.len(), 2);
    }
}
