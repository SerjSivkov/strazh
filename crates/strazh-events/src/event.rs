//! Event state machine for tracked objects.

use std::collections::HashMap;

use strazh_core::Rect;
use strazh_track::{TrackedObject, ZoneUpdate};

#[derive(Debug, Clone)]
pub struct EventConfig {
    /// Minimum track score to create an event.
    pub min_score: f32,
    /// Seconds without a detection before an event ends.
    pub post_capture: f64,
    /// Reuse a just-finished event for the same label within this window.
    pub merge_window: f64,
    /// How many finished events to keep in memory.
    pub max_finished: usize,
}

impl Default for EventConfig {
    fn default() -> Self {
        Self {
            min_score: 0.5,
            post_capture: 5.0,
            merge_window: 3.0,
            max_finished: 1000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EventData {
    /// `[x1, y1, x2, y2]` normalized to the frame.
    pub box_norm: [f32; 4],
    /// `[x1, y1, x2, y2]` normalized to the frame.
    pub region_norm: [f32; 4],
    pub score: f32,
    pub top_score: f32,
    /// Pixel box for snapshots (not serialized to the API).
    pub rect: Rect,
    /// Pixel region for snapshots.
    pub region: Rect,
    /// License plate recognized by LPR (M11.6).
    pub recognized_license_plate: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub id: String,
    pub camera: String,
    pub label: String,
    pub sub_label: Option<String>,
    pub start_time: f64,
    pub end_time: Option<f64>,
    pub false_positive: Option<bool>,
    pub zones: Vec<String>,
    pub entered_zones: Vec<String>,
    pub has_clip: bool,
    pub has_snapshot: bool,
    /// Path to the JPEG snapshot, when saved.
    pub snapshot_path: Option<String>,
    pub data: EventData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventChangeKind {
    Started,
    Updated,
    Ended,
}

#[derive(Debug, Clone)]
pub struct EventChange {
    pub kind: EventChangeKind,
    pub event: Event,
}

struct ActiveEvent {
    event: Event,
    last_seen: f64,
}

pub struct EventManager {
    config: EventConfig,
    camera: String,
    frame_width: u32,
    frame_height: u32,
    active: HashMap<u64, ActiveEvent>,
    finished: Vec<Event>,
}

impl EventManager {
    pub fn new(
        config: EventConfig,
        camera: impl Into<String>,
        frame_width: u32,
        frame_height: u32,
    ) -> Self {
        Self {
            config,
            camera: camera.into(),
            frame_width,
            frame_height,
            active: HashMap::new(),
            finished: Vec::new(),
        }
    }

    pub fn config(&self) -> &EventConfig {
        &self.config
    }

    pub fn active(&self) -> impl Iterator<Item = &Event> {
        self.active.values().map(|active| &active.event)
    }

    pub fn finished(&self) -> &[Event] {
        &self.finished
    }

    pub fn event(&self, id: &str) -> Option<&Event> {
        self.active
            .values()
            .map(|active| &active.event)
            .find(|event| event.id == id)
            .or_else(|| self.finished.iter().find(|event| event.id == id))
    }

    /// Attach a recognized name (face sub-label) to an event.
    pub fn set_sub_label(&mut self, id: &str, sub_label: Option<String>) -> bool {
        for active in self.active.values_mut() {
            if active.event.id == id {
                active.event.sub_label = sub_label;
                return true;
            }
        }

        for event in &mut self.finished {
            if event.id == id {
                event.sub_label = sub_label;
                return true;
            }
        }

        false
    }

    /// Advance the state machine. Returns only changes for this frame.
    pub fn update(
        &mut self,
        frame_time: f64,
        tracks: &[TrackedObject],
        zone_updates: &[ZoneUpdate],
    ) -> Vec<EventChange> {
        let zone_map: HashMap<u64, &ZoneUpdate> = zone_updates
            .iter()
            .map(|update| (update.track_id, update))
            .collect();

        let mut changes = Vec::new();

        for track in tracks {
            let zones = zones_for(&zone_map, track.id);

            if let Some(active) = self.active.get_mut(&track.id) {
                if track.disappeared == 0 {
                    active.last_seen = frame_time;
                    active.event.end_time = Some(frame_time);
                    active.event.data = event_data(track, self.frame_width, self.frame_height);
                    active.event.zones = zones.clone();
                    active.event.entered_zones = zones;
                    changes.push(EventChange {
                        kind: EventChangeKind::Updated,
                        event: active.event.clone(),
                    });
                }
            } else if track.disappeared == 0 && track.score >= self.config.min_score {
                if let Some(index) = self.find_mergeable(&track.label, frame_time) {
                    // A new track of the same label appeared right after the
                    // previous event ended: continue that event instead of
                    // creating a fragmented one.
                    let mut event = self.finished.remove(index);
                    event.end_time = Some(frame_time);
                    event.data = event_data(track, self.frame_width, self.frame_height);
                    event.zones = zones.clone();
                    event.entered_zones = zones;

                    self.active.insert(
                        track.id,
                        ActiveEvent {
                            event: event.clone(),
                            last_seen: frame_time,
                        },
                    );
                    changes.push(EventChange {
                        kind: EventChangeKind::Updated,
                        event,
                    });
                } else {
                    let event = Event {
                        id: format!("{:.6}-{}-{}", track.start_time, self.camera, track.id),
                        camera: self.camera.clone(),
                        label: track.label.clone(),
                        sub_label: None,
                        start_time: track.start_time,
                        end_time: Some(frame_time),
                        false_positive: None,
                        zones: zones.clone(),
                        entered_zones: zones,
                        has_clip: false,
                        has_snapshot: false,
                        snapshot_path: None,
                        data: event_data(track, self.frame_width, self.frame_height),
                    };

                    self.active.insert(
                        track.id,
                        ActiveEvent {
                            event: event.clone(),
                            last_seen: frame_time,
                        },
                    );
                    changes.push(EventChange {
                        kind: EventChangeKind::Started,
                        event,
                    });
                }
            }
        }

        // End events whose track disappeared long enough, including tracks
        // the tracker already removed.
        let to_end: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, active)| frame_time - active.last_seen >= self.config.post_capture)
            .map(|(track_id, _)| *track_id)
            .collect();

        for track_id in to_end {
            if let Some(active) = self.active.remove(&track_id) {
                let mut event = active.event;
                event.end_time = Some(frame_time);
                self.push_finished(event.clone());
                changes.push(EventChange {
                    kind: EventChangeKind::Ended,
                    event,
                });
            }
        }

        changes
    }

    pub fn mark_false_positive(&mut self, event_id: &str, value: bool) -> bool {
        for active in self.active.values_mut() {
            if active.event.id == event_id {
                active.event.false_positive = Some(value);
                return true;
            }
        }

        for event in &mut self.finished {
            if event.id == event_id {
                event.false_positive = Some(value);
                return true;
            }
        }

        false
    }

    /// Attach a saved snapshot to an event.
    pub fn mark_snapshot(&mut self, event_id: &str, path: impl Into<String>) -> bool {
        let path = path.into();

        for active in self.active.values_mut() {
            if active.event.id == event_id {
                active.event.has_snapshot = true;
                active.event.snapshot_path = Some(path);
                return true;
            }
        }

        for event in &mut self.finished {
            if event.id == event_id {
                event.has_snapshot = true;
                event.snapshot_path = Some(path);
                return true;
            }
        }

        false
    }

    fn push_finished(&mut self, event: Event) {
        self.finished.push(event);
        if self.finished.len() > self.config.max_finished {
            self.finished.remove(0);
        }
    }

    fn find_mergeable(&self, label: &str, frame_time: f64) -> Option<usize> {
        if self.config.merge_window <= 0.0 {
            return None;
        }

        self.finished.iter().rposition(|event| {
            event.label == label
                && event.camera == self.camera
                && event.end_time.is_some_and(|end| {
                    frame_time >= end && frame_time - end <= self.config.merge_window
                })
        })
    }
}

fn zones_for(zone_map: &HashMap<u64, &ZoneUpdate>, track_id: u64) -> Vec<String> {
    let Some(update) = zone_map.get(&track_id) else {
        return Vec::new();
    };

    let mut zones = update.entered_zones.clone();
    for zone in &update.current_zones {
        if !zones.contains(zone) {
            zones.push(zone.clone());
        }
    }

    zones
}

fn event_data(track: &TrackedObject, frame_width: u32, frame_height: u32) -> EventData {
    EventData {
        box_norm: normalize(track.rect, frame_width, frame_height),
        region_norm: normalize(track.region, frame_width, frame_height),
        score: track.score,
        top_score: track.score,
        rect: track.rect,
        region: track.region,
        recognized_license_plate: None,
    }
}

fn normalize(rect: Rect, frame_width: u32, frame_height: u32) -> [f32; 4] {
    let width = frame_width.max(1) as f32;
    let height = frame_height.max(1) as f32;

    [
        (rect.x as f32 / width).clamp(0.0, 1.0),
        (rect.y as f32 / height).clamp(0.0, 1.0),
        ((rect.x + rect.w) as f32 / width).clamp(0.0, 1.0),
        ((rect.y + rect.h) as f32 / height).clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use strazh_track::TrackedObject;

    fn track(id: u64, rect: Rect) -> TrackedObject {
        TrackedObject {
            id,
            label: "person".into(),
            score: 0.9,
            rect,
            estimate: rect,
            region: Rect::new(0, 0, 1280, 720),
            velocity: (0.0, 0.0),
            motionless_count: 0,
            disappeared: 0,
            frame_time: 0.0,
            start_time: 10.0,
            positions: vec![],
        }
    }

    fn zone_update(track_id: u64, zones: &[&str]) -> ZoneUpdate {
        ZoneUpdate {
            track_id,
            current_zones: zones.iter().map(|zone| zone.to_string()).collect(),
            entered_zones: zones.iter().map(|zone| zone.to_string()).collect(),
            new_zone_entered: false,
            pending_loitering: false,
            loitering_zones: Vec::new(),
        }
    }

    fn manager() -> EventManager {
        EventManager::new(
            EventConfig {
                post_capture: 1.0,
                ..EventConfig::default()
            },
            "cam",
            1280,
            720,
        )
    }

    #[test]
    fn starts_event_for_track() {
        let mut manager = manager();
        let changes = manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, EventChangeKind::Started);
        assert_eq!(changes[0].event.camera, "cam");
        assert_eq!(changes[0].event.label, "person");
        assert!(changes[0].event.id.starts_with("10.000000-cam-1"));
    }

    #[test]
    fn sets_sub_label_on_active_event() {
        let mut manager = manager();
        let changes = manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let id = changes[0].event.id.clone();

        assert!(manager.set_sub_label(&id, Some("alice".into())));

        let active = manager.active().next().unwrap();
        assert_eq!(active.sub_label.as_deref(), Some("alice"));
        assert!(!manager.set_sub_label("missing", Some("bob".into())));
    }

    #[test]
    fn low_score_is_ignored() {
        let mut manager = manager();
        let mut t = track(1, Rect::new(100, 100, 50, 100));
        t.score = 0.2;
        let changes = manager.update(10.0, &[t], &[]);
        assert!(changes.is_empty());
        assert_eq!(manager.active().count(), 0);
    }

    #[test]
    fn updates_active_event() {
        let mut manager = manager();
        manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let changes = manager.update(10.2, &[track(1, Rect::new(110, 100, 50, 100))], &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, EventChangeKind::Updated);
        assert_eq!(changes[0].event.end_time, Some(10.2));
    }

    #[test]
    fn ends_after_post_capture() {
        let mut manager = manager();
        manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);

        let mut disappeared = track(1, Rect::new(100, 100, 50, 100));
        disappeared.disappeared = 1;
        manager.update(10.2, &[disappeared.clone()], &[]);

        let changes = manager.update(11.2, &[disappeared], &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, EventChangeKind::Ended);
        assert_eq!(manager.finished().len(), 1);
        assert_eq!(manager.active().count(), 0);
    }

    #[test]
    fn ends_when_track_removed() {
        let mut manager = manager();
        manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let changes = manager.update(11.5, &[], &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, EventChangeKind::Ended);
    }

    #[test]
    fn copies_zones_into_event() {
        let mut manager = manager();
        let changes = manager.update(
            10.0,
            &[track(1, Rect::new(100, 100, 50, 100))],
            &[zone_update(1, &["entrance"])],
        );
        assert_eq!(changes[0].event.zones, vec!["entrance"]);
        assert_eq!(changes[0].event.entered_zones, vec!["entrance"]);
    }

    #[test]
    fn two_tracks_two_events() {
        let mut manager = manager();
        let changes = manager.update(
            10.0,
            &[
                track(1, Rect::new(100, 100, 50, 100)),
                track(2, Rect::new(500, 100, 50, 100)),
            ],
            &[],
        );
        assert_eq!(changes.len(), 2);
        assert_eq!(manager.active().count(), 2);
    }

    #[test]
    fn marks_false_positive() {
        let mut manager = manager();
        let changes = manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let id = changes[0].event.id.clone();
        assert!(manager.mark_false_positive(&id, true));
        assert_eq!(manager.active().next().unwrap().false_positive, Some(true));
    }

    #[test]
    fn merges_event_within_window() {
        let mut manager = manager();
        let started = manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let id = started[0].event.id.clone();

        manager.update(11.2, &[], &[]);
        assert_eq!(manager.finished().len(), 1);

        let changes = manager.update(12.0, &[track(2, Rect::new(120, 100, 50, 100))], &[]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, EventChangeKind::Updated);
        assert_eq!(changes[0].event.id, id);
        assert_eq!(manager.finished().len(), 0);
        assert_eq!(manager.active().count(), 1);
    }

    #[test]
    fn does_not_merge_outside_window() {
        let mut manager = manager();
        let started = manager.update(10.0, &[track(1, Rect::new(100, 100, 50, 100))], &[]);
        let id = started[0].event.id.clone();

        manager.update(11.2, &[], &[]);
        assert_eq!(manager.finished().len(), 1);

        let changes = manager.update(15.0, &[track(2, Rect::new(100, 100, 50, 100))], &[]);
        assert_eq!(changes[0].kind, EventChangeKind::Started);
        assert_ne!(changes[0].event.id, id);
        assert_eq!(manager.finished().len(), 1);
    }
}
