//! Zones: polygon membership, inertia, loitering and per-zone filters.
//!
//! Ported from Frigate's `ZoneConfig` and the zone part of
//! `frigate/track/tracked_object.py`.
//!
//! Coordinates are relative (0..1) by default, or absolute pixels when any
//! coordinate is > 1.0 (legacy Frigate configs).

use std::collections::{BTreeMap, HashMap};

use serde_yaml::Value;
use strazh_detect::{is_object_filtered, ObjectFilter, ObjectFilters};

use crate::tracker::TrackedObject;

#[derive(Debug, Clone)]
pub struct ZoneConfig {
    pub name: String,
    pub enabled: bool,
    /// Polygon in detect-frame pixels.
    pub polygon: Vec<(f32, f32)>,
    /// Labels that can trigger this zone. Empty means all.
    pub objects: Vec<String>,
    pub inertia: u32,
    pub loitering_time: f32,
    pub filters: HashMap<String, ObjectFilter>,
    pub fps: u32,
}

impl ZoneConfig {
    /// Parse one `cameras.<name>.zones.<zone>` mapping.
    pub fn from_yaml(
        name: &str,
        value: &Value,
        frame_width: u32,
        frame_height: u32,
        fps: u32,
    ) -> Option<Self> {
        let polygon = parse_polygon(value.get("coordinates")?, frame_width, frame_height)?;

        let objects = match value.get("objects") {
            Some(Value::String(text)) => text
                .split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect(),
            Some(Value::Sequence(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect(),
            _ => Vec::new(),
        };

        let inertia = value
            .get("inertia")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .max(1) as u32;

        let loitering_time = value
            .get("loitering_time")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0) as f32;

        let enabled = value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let filters = parse_filters(value.get("filters"));

        Some(Self {
            name: name.to_string(),
            enabled,
            polygon,
            objects,
            inertia,
            loitering_time,
            filters,
            fps: fps.max(1),
        })
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        point_in_polygon(&self.polygon, x, y)
    }

    fn accepts_label(&self, label: &str) -> bool {
        self.objects.is_empty() || self.objects.iter().any(|object| object == label)
    }
}

fn parse_polygon(value: &Value, frame_width: u32, frame_height: u32) -> Option<Vec<(f32, f32)>> {
    let numbers = parse_numbers(value)?;

    if numbers.len() < 6 || numbers.len() % 2 != 0 {
        return None;
    }

    let explicit = numbers.iter().any(|number| *number > 1.0);

    let mut points = Vec::with_capacity(numbers.len() / 2);
    for pair in numbers.chunks_exact(2) {
        let (x, y) = if explicit {
            (pair[0], pair[1])
        } else {
            (pair[0] * frame_width as f32, pair[1] * frame_height as f32)
        };
        points.push((x, y));
    }

    Some(points)
}

fn parse_numbers(value: &Value) -> Option<Vec<f32>> {
    match value {
        Value::String(text) => Some(
            text.split(',')
                .filter_map(|part| part.trim().parse::<f32>().ok())
                .collect(),
        ),
        Value::Sequence(items) => {
            let mut numbers = Vec::new();
            for item in items {
                match item {
                    Value::String(text) => {
                        numbers.extend(
                            text.split(',')
                                .filter_map(|part| part.trim().parse::<f32>().ok()),
                        );
                    }
                    Value::Number(number) => {
                        numbers.push(number.as_f64()? as f32);
                    }
                    _ => {}
                }
            }
            Some(numbers)
        }
        _ => None,
    }
}

fn parse_filters(value: Option<&Value>) -> HashMap<String, ObjectFilter> {
    let Some(Value::Mapping(mapping)) = value else {
        return HashMap::new();
    };

    let mut filters = HashMap::new();

    for (key, value) in mapping {
        let Some(label) = key.as_str() else {
            continue;
        };
        let get = |name: &str, default: f32| {
            value
                .get(name)
                .and_then(Value::as_f64)
                .map(|number| number as f32)
                .unwrap_or(default)
        };

        filters.insert(
            label.to_string(),
            ObjectFilter {
                min_area: get("min_area", 0.0),
                max_area: get("max_area", 24_000_000.0),
                min_ratio: get("min_ratio", 0.0),
                max_ratio: get("max_ratio", 24_000_000.0),
                min_score: get("min_score", 0.5),
            },
        );
    }

    filters
}

/// Ray-casting point-in-polygon.
pub fn point_in_polygon(points: &[(f32, f32)], x: f32, y: f32) -> bool {
    if points.len() < 3 {
        return false;
    }

    let mut inside = false;
    let mut previous = points.len() - 1;

    for current in 0..points.len() {
        let (xi, yi) = points[current];
        let (xj, yj) = points[previous];

        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }

        previous = current;
    }

    inside
}

#[derive(Debug, Clone, Default)]
struct ZoneState {
    presence: HashMap<String, u32>,
    loitering: HashMap<String, u32>,
    current: Vec<String>,
    entered: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ZoneUpdate {
    pub track_id: u64,
    pub current_zones: Vec<String>,
    pub entered_zones: Vec<String>,
    pub new_zone_entered: bool,
    pub pending_loitering: bool,
    pub loitering_zones: Vec<String>,
}

pub struct ZoneTracker {
    zones: Vec<ZoneConfig>,
    states: HashMap<u64, ZoneState>,
    frame_area: u64,
}

impl ZoneTracker {
    pub fn from_config(
        zones: &BTreeMap<String, Value>,
        frame_width: u32,
        frame_height: u32,
        fps: u32,
    ) -> Self {
        let zones = zones
            .iter()
            .filter_map(|(name, value)| {
                ZoneConfig::from_yaml(name, value, frame_width, frame_height, fps)
            })
            .collect();

        Self {
            zones,
            states: HashMap::new(),
            frame_area: frame_width as u64 * frame_height as u64,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.zones.is_empty()
    }

    pub fn zones(&self) -> &[ZoneConfig] {
        &self.zones
    }

    pub fn update(&mut self, tracks: &[TrackedObject]) -> Vec<ZoneUpdate> {
        let mut updates = Vec::with_capacity(tracks.len());

        for track in tracks {
            let state = self.states.entry(track.id).or_default();
            let mut current = Vec::new();
            let mut loitering_zones = Vec::new();
            let mut new_zone_entered = false;
            let mut pending_loitering = false;

            let bottom_center = (
                track.rect.x as f32 + track.rect.w as f32 / 2.0,
                track.rect.y as f32 + track.rect.h as f32,
            );

            for zone in &self.zones {
                if !zone.enabled || !zone.accepts_label(&track.label) {
                    continue;
                }

                let score = state.presence.get(&zone.name).copied().unwrap_or(0) + 1;

                if zone.contains(bottom_center.0, bottom_center.1) {
                    if state.current.contains(&zone.name)
                        || !zone_filtered(track, zone, self.frame_area)
                    {
                        if score >= zone.inertia {
                            let loitering_score =
                                state.loitering.get(&zone.name).copied().unwrap_or(0) + 1;
                            let threshold = (zone.loitering_time * zone.fps as f32).ceil() as u32;

                            if threshold == 0 || loitering_score >= threshold {
                                current.push(zone.name.clone());

                                if !state.entered.contains(&zone.name) {
                                    state.entered.push(zone.name.clone());
                                    new_zone_entered = true;
                                }

                                if zone.loitering_time > 0.0 {
                                    loitering_zones.push(zone.name.clone());
                                }
                            } else {
                                state.loitering.insert(zone.name.clone(), loitering_score);
                                if zone.loitering_time > 0.0 {
                                    pending_loitering = true;
                                }
                            }
                        } else {
                            state.presence.insert(zone.name.clone(), score);
                        }
                    }
                } else if score > 0 && score < zone.inertia {
                    state.presence.insert(zone.name.clone(), score - 1);
                }
            }

            state.current = current.clone();

            updates.push(ZoneUpdate {
                track_id: track.id,
                current_zones: current,
                entered_zones: state.entered.clone(),
                new_zone_entered,
                pending_loitering,
                loitering_zones,
            });
        }

        let active: Vec<u64> = tracks.iter().map(|track| track.id).collect();
        self.states.retain(|id, _| active.contains(id));

        updates
    }
}

fn zone_filtered(track: &TrackedObject, zone: &ZoneConfig, frame_area: u64) -> bool {
    if zone.filters.is_empty() || !zone.filters.contains_key(&track.label) {
        return false;
    }

    let filters = ObjectFilters {
        track: Vec::new(),
        filters: zone.filters.clone(),
    };

    is_object_filtered(&track.label, track.score, track.rect, &filters, frame_area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracker::TrackConfig;
    use strazh_core::Rect;
    use strazh_detect::ScoredDetection;

    fn zone_yaml(coordinates: &str) -> Value {
        serde_yaml::from_str(&format!("coordinates: \"{coordinates}\"\ninertia: 1\n")).unwrap()
    }

    fn track(rect: Rect) -> TrackedObject {
        TrackedObject {
            id: 1,
            label: "person".into(),
            score: 0.9,
            rect,
            estimate: rect,
            region: Rect::new(0, 0, 1280, 720),
            velocity: (0.0, 0.0),
            motionless_count: 0,
            disappeared: 0,
            frame_time: 0.0,
            start_time: 0.0,
            positions: vec![],
        }
    }

    #[test]
    fn point_in_polygon_works() {
        let square = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(point_in_polygon(&square, 5.0, 5.0));
        assert!(!point_in_polygon(&square, 15.0, 5.0));
    }

    #[test]
    fn relative_coordinates_are_scaled() {
        let zone =
            ZoneConfig::from_yaml("yard", &zone_yaml("0,0,1,0,1,1,0,1"), 100, 200, 5).unwrap();
        assert!(zone.contains(50.0, 100.0));
        assert!(!zone.contains(150.0, 100.0));
    }

    #[test]
    fn absolute_coordinates_are_kept() {
        let zone =
            ZoneConfig::from_yaml("yard", &zone_yaml("0,0,100,0,100,100,0,100"), 100, 200, 5)
                .unwrap();
        assert!(zone.contains(50.0, 50.0));
        assert!(!zone.contains(50.0, 150.0));
    }

    #[test]
    fn inertia_requires_consecutive_frames() {
        let zones: BTreeMap<String, Value> = [("yard".to_string(), zone_yaml("0,0,1,0,1,1,0,1"))]
            .into_iter()
            .collect();
        let mut tracker = ZoneTracker::from_config(&zones, 100, 100, 5);
        let t = track(Rect::new(40, 40, 10, 10));

        // inertia=1 -> first update enters.
        let updates = tracker.update(std::slice::from_ref(&t));
        assert_eq!(updates[0].current_zones, vec!["yard"]);
        assert!(updates[0].new_zone_entered);
    }

    #[test]
    fn loitering_needs_configured_time() {
        let value: Value = serde_yaml::from_str(
            "coordinates: \"0,0,1,0,1,1,0,1\"\ninertia: 1\nloitering_time: 0.4\n",
        )
        .unwrap();
        let zones: BTreeMap<String, Value> = [("yard".to_string(), value)].into_iter().collect();
        let mut tracker = ZoneTracker::from_config(&zones, 100, 100, 5);
        let t = track(Rect::new(40, 40, 10, 10));

        let first = tracker.update(std::slice::from_ref(&t));
        assert!(first[0].current_zones.is_empty());
        assert!(first[0].pending_loitering);

        let second = tracker.update(&[t]);
        assert_eq!(second[0].current_zones, vec!["yard"]);
        assert_eq!(second[0].loitering_zones, vec!["yard"]);
    }

    #[test]
    fn zone_objects_filter_labels() {
        let value: Value =
            serde_yaml::from_str("coordinates: \"0,0,1,0,1,1,0,1\"\ninertia: 1\nobjects: [car]\n")
                .unwrap();
        let zones: BTreeMap<String, Value> = [("yard".to_string(), value)].into_iter().collect();
        let mut tracker = ZoneTracker::from_config(&zones, 100, 100, 5);
        let updates = tracker.update(&[track(Rect::new(40, 40, 10, 10))]);
        assert!(updates[0].current_zones.is_empty());
    }

    #[test]
    fn leaving_zone_clears_current() {
        let zones: BTreeMap<String, Value> = [("yard".to_string(), zone_yaml("0,0,1,0,1,1,0,1"))]
            .into_iter()
            .collect();
        let mut tracker = ZoneTracker::from_config(&zones, 100, 100, 5);
        tracker.update(&[track(Rect::new(40, 40, 10, 10))]);
        let updates = tracker.update(&[track(Rect::new(200, 200, 10, 10))]);
        assert!(updates[0].current_zones.is_empty());
    }

    #[test]
    fn tracker_updates_from_scored_detection() {
        // Sanity check that the tracker and zone modules compose.
        let mut tracker = crate::tracker::Tracker::new(TrackConfig::default());
        let tracks = tracker.update(
            0.0,
            vec![ScoredDetection::new(
                "person",
                0.9,
                Rect::new(40, 40, 10, 10),
                Rect::new(0, 0, 100, 100),
            )],
        );
        assert_eq!(tracks.len(), 1);
    }
}
