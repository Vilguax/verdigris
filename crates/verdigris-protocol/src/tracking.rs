use crate::clientbound::{
    entity_position_sync, move_entity_pos, move_entity_pos_rot, move_entity_rot, rotate_head,
};
use crate::primitives::{fits_i16, pack_degrees, quantize};

pub const POSITION_EPSILON_SQ: f64 = 7.6293945e-6;
pub const PLAYER_UPDATE_INTERVAL: i32 = 2;
pub const FORCE_SYNC_TICKS: i32 = 60;
pub const MAX_TELEPORT_DELAY: i32 = 400;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySnapshot {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackedState {
    entity_id: i32,
    base_q: [i64; 3],
    last_yrot: i8,
    last_xrot: i8,
    last_head: i8,
    was_on_ground: bool,
    insistent: bool,
    tick_count: i32,
    teleport_delay: i32,
}

impl TrackedState {
    pub fn new(entity_id: i32, s: &EntitySnapshot) -> Self {
        TrackedState {
            entity_id,
            base_q: [quantize(s.x), quantize(s.y), quantize(s.z)],
            last_yrot: pack_degrees(s.yaw) as i8,
            last_xrot: pack_degrees(s.pitch) as i8,
            last_head: pack_degrees(s.head_yaw) as i8,
            was_on_ground: s.on_ground,
            insistent: false,
            tick_count: 0,
            teleport_delay: 0,
        }
    }

    pub fn insistent(self) -> Self {
        TrackedState {
            insistent: true,
            ..self
        }
    }

    pub fn entity_id(&self) -> i32 {
        self.entity_id
    }

    pub fn base_position(&self) -> (f64, f64, f64) {
        (
            self.base_q[0] as f64 / 4096.0,
            self.base_q[1] as f64 / 4096.0,
            self.base_q[2] as f64 / 4096.0,
        )
    }

    pub fn base_yaw_byte(&self) -> u8 {
        self.last_yrot as u8
    }

    pub fn base_pitch_byte(&self) -> u8 {
        self.last_xrot as u8
    }

    pub fn demand_exact(&mut self) {
        self.teleport_delay = MAX_TELEPORT_DELAY;
    }

    pub fn base_head_byte(&self) -> u8 {
        self.last_head as u8
    }

    pub fn on_tick(&mut self, cur: &EntitySnapshot, out: &mut Vec<u8>) -> bool {
        let due = self.is_due(PLAYER_UPDATE_INTERVAL);
        self.advance(due, cur, out);
        due && !out.is_empty()
    }

    pub fn is_due(&self, interval: i32) -> bool {
        self.tick_count % interval == 0
    }

    pub fn advance(&mut self, due: bool, cur: &EntitySnapshot, out: &mut Vec<u8>) {
        if due {
            self.run_pass(cur, out);
        }
        self.tick_count += 1;
    }

    pub fn advance_seated(&mut self, due: bool, cur: &EntitySnapshot, out: &mut Vec<u8>) {
        if due {
            let (yaw, pitch) = (pack_degrees(cur.yaw) as i8, pack_degrees(cur.pitch) as i8);
            if (yaw, pitch) != (self.last_yrot, self.last_xrot) {
                move_entity_rot(self.entity_id, cur.on_ground, yaw as u8, pitch as u8, out);
                (self.last_yrot, self.last_xrot) = (yaw, pitch);
            }
            self.base_q = [quantize(cur.x), quantize(cur.y), quantize(cur.z)];
            self.demand_exact();
            self.turn_head(cur, out);
        }
        self.tick_count += 1;
    }

    fn turn_head(&mut self, cur: &EntitySnapshot, out: &mut Vec<u8>) {
        let headn = pack_degrees(cur.head_yaw) as i8;
        if (i32::from(headn) - i32::from(self.last_head)).abs() >= 1 {
            rotate_head(self.entity_id, headn as u8, out);
            self.last_head = headn;
        }
    }

    fn run_pass(&mut self, cur: &EntitySnapshot, out: &mut Vec<u8>) {
        let yrotn = pack_degrees(cur.yaw) as i8;
        let xrotn = pack_degrees(cur.pitch) as i8;
        let rot_changed = self.insistent
            || (i32::from(yrotn) - i32::from(self.last_yrot)).abs() >= 1
            || (i32::from(xrotn) - i32::from(self.last_xrot)).abs() >= 1;

        self.teleport_delay += 1;

        let qx = quantize(cur.x);
        let qy = quantize(cur.y);
        let qz = quantize(cur.z);

        let dx = cur.x - self.base_q[0] as f64 / 4096.0;
        let dy = cur.y - self.base_q[1] as f64 / 4096.0;
        let dz = cur.z - self.base_q[2] as f64 / 4096.0;
        let dist2 = dx * dx + dy * dy + dz * dz;
        let pos_changed = dist2 >= POSITION_EPSILON_SQ;
        let send_pos = self.insistent || pos_changed || self.tick_count % FORCE_SYNC_TICKS == 0;

        let dqx = qx - self.base_q[0];
        let dqy = qy - self.base_q[1];
        let dqz = qz - self.base_q[2];
        let delta_fits = fits_i16(dqx) && fits_i16(dqz) && fits_i16(dqy);

        let force_sync = self.teleport_delay > MAX_TELEPORT_DELAY
            || cur.on_ground != self.was_on_ground
            || (send_pos && !delta_fits);

        if force_sync {
            entity_position_sync(
                self.entity_id,
                cur.x,
                cur.y,
                cur.z,
                cur.yaw,
                cur.pitch,
                cur.on_ground,
                out,
            );
            self.reset_base(qx, qy, qz, yrotn, xrotn, cur.on_ground);
        } else if send_pos && rot_changed {
            move_entity_pos_rot(
                self.entity_id,
                dqx as i16,
                dqy as i16,
                dqz as i16,
                yrotn as u8,
                xrotn as u8,
                cur.on_ground,
                out,
            );
            self.base_q = [qx, qy, qz];
            self.last_yrot = yrotn;
            self.last_xrot = xrotn;
        } else if send_pos {
            move_entity_pos(
                self.entity_id,
                dqx as i16,
                dqy as i16,
                dqz as i16,
                cur.on_ground,
                out,
            );
            self.base_q = [qx, qy, qz];
        } else if rot_changed {
            move_entity_rot(self.entity_id, cur.on_ground, yrotn as u8, xrotn as u8, out);
            self.last_yrot = yrotn;
            self.last_xrot = xrotn;
        }

        self.turn_head(cur, out);
    }

    fn reset_base(&mut self, qx: i64, qy: i64, qz: i64, yrotn: i8, xrotn: i8, on_ground: bool) {
        self.teleport_delay = 0;
        self.was_on_ground = on_ground;
        self.base_q = [qx, qy, qz];
        self.last_yrot = yrotn;
        self.last_xrot = xrotn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clientbound::{
        ENTITY_POSITION_SYNC_ID, MOVE_ENTITY_POS_ID, MOVE_ENTITY_POS_ROT_ID, MOVE_ENTITY_ROT_ID,
        ROTATE_HEAD_ID,
    };

    fn base_snapshot() -> EntitySnapshot {
        EntitySnapshot {
            x: 0.0,
            y: 64.0,
            z: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            on_ground: true,
        }
    }

    fn step(state: &mut TrackedState, snap: &EntitySnapshot) -> Vec<u8> {
        let mut out = Vec::new();
        state.on_tick(snap, &mut out);
        out
    }

    #[test]
    fn an_insistent_entity_repeats_position_and_angles_at_each_pass() {
        let mut snap = base_snapshot();
        let mut state = TrackedState::new(7, &snap).insistent();
        let still = [
            MOVE_ENTITY_POS_ROT_ID as u8,
            0x07,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        for tick in 0..60 {
            let mut out = Vec::new();
            let due = state.is_due(20);
            state.advance(due, &snap, &mut out);
            let expected: &[u8] = if tick % 20 == 0 { &still } else { &[] };
            assert_eq!(out, expected, "tick {tick}");
        }
        snap.y += 9.0;
        let mut out = Vec::new();
        state.advance(true, &snap, &mut out);
        assert_eq!(out[0], ENTITY_POSITION_SYNC_ID as u8);
    }

    #[test]
    fn immobile_sends_zero_delta_pos_on_multiples_of_sixty() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(7, &snap);
        for tick in 0..=120 {
            let out = step(&mut state, &snap);
            if tick % 60 == 0 {
                assert_eq!(
                    out,
                    vec![MOVE_ENTITY_POS_ID as u8, 0x07, 0x01, 0, 0, 0, 0, 0, 0],
                    "tick {tick}"
                );
            } else {
                assert!(out.is_empty(), "tick {tick}");
            }
        }
    }

    #[test]
    fn one_block_x_on_ground_is_move_pos() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        let moved = EntitySnapshot { x: 1.0, ..snap };
        let out = step(&mut state, &moved);
        assert_eq!(
            out,
            vec![
                MOVE_ENTITY_POS_ID as u8,
                0x2A,
                0x01,
                0x10,
                0x00,
                0x00,
                0x00,
                0x00,
                0x00
            ]
        );
    }

    #[test]
    fn rotation_only_is_move_rot() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        assert!(!step(&mut state, &snap).is_empty());
        assert!(step(&mut state, &snap).is_empty());
        let rotated = EntitySnapshot {
            yaw: 90.0,
            head_yaw: 0.0,
            ..snap
        };
        let out = step(&mut state, &rotated);
        assert_eq!(out, vec![MOVE_ENTITY_ROT_ID as u8, 0x2A, 0x01, 0x40, 0x00]);
    }

    #[test]
    fn delta_over_i16_falls_back_to_sync() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        let moved = EntitySnapshot { x: 9.0, ..snap };
        let out = step(&mut state, &moved);
        assert_eq!(out[0], ENTITY_POSITION_SYNC_ID as u8);
    }

    #[test]
    fn on_ground_change_forces_sync() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        assert!(!step(&mut state, &snap).is_empty());
        assert!(step(&mut state, &snap).is_empty());
        let airborne = EntitySnapshot {
            on_ground: false,
            ..snap
        };
        let out = step(&mut state, &airborne);
        assert_eq!(out[0], ENTITY_POSITION_SYNC_ID as u8);
    }

    #[test]
    fn odd_tick_without_change_emits_nothing_but_counts() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        assert!(!step(&mut state, &snap).is_empty());
        assert!(step(&mut state, &snap).is_empty());
        assert_eq!(state.tick_count, 2);
    }

    #[test]
    fn four_hundred_and_one_passes_force_sync() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        let tiny = EntitySnapshot { x: 0.001, ..snap };
        for _ in 0..800 {
            step(&mut state, &tiny);
        }
        let out = step(&mut state, &tiny);
        assert_eq!(out[0], ENTITY_POSITION_SYNC_ID as u8);
        assert_eq!(state.teleport_delay, 0);
    }

    #[test]
    fn head_yaw_change_sends_rotate_head_after_movement() {
        let snap = base_snapshot();
        let mut state = TrackedState::new(42, &snap);
        let moved = EntitySnapshot {
            x: 1.0,
            head_yaw: 90.0,
            ..snap
        };
        let out = step(&mut state, &moved);
        assert_eq!(out[0], MOVE_ENTITY_POS_ID as u8);
        let head_pos = out.iter().position(|&b| b == ROTATE_HEAD_ID as u8);
        assert!(head_pos.is_some());
        let idx = head_pos.unwrap();
        assert_eq!(&out[idx..], &[ROTATE_HEAD_ID as u8, 0x2A, 0x40]);
    }
}
