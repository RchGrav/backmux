//! Engine-owned rolling snowballs, snow-grain scooping, 2/3-tier snowman stacking,
//! face/scarf/waving-arms rendering, fast-impact toppling, and thermal thaw slumping.
use crate::physics::{MaterialBucket, MaterialLedger};
use crate::plan_exec::SubpixelSample;
use crate::storage::ParticlePool;
use crate::weather_sim::MATERIAL_SNOW;
use fluitty_scene_api::PointerPhase;

const MIN_BALL_MASS: f32 = 6.0;
const MAX_BALL_MASS: f32 = 360.0;

#[derive(Clone, Copy, Debug)]
pub struct SnowBall {
    pub id: u32,
    pub x_col: f32,
    pub y_row: f32,
    pub vx: f32,
    pub vy: f32,
    pub mass: f32,
    pub angle: f32,
    pub stacked_on: Option<u32>,
    pub head_dwell_s: f32,
    pub has_scarf: bool,
    pub grounded: bool,
    pub held: bool,
    pub dormant: bool,
}

impl SnowBall {
    pub fn radius_px(&self) -> f32 {
        (1.4 + self.mass.max(1.0).sqrt() * 0.36).clamp(1.5, 9.0)
    }

    pub fn radius_cols(&self) -> f32 {
        self.radius_px() * 0.5
    }

    pub fn radius_rows(&self) -> f32 {
        self.radius_px() * 0.25
    }
}

#[derive(Clone, Debug, Default)]
pub struct SnowBallSystem {
    balls: Vec<SnowBall>,
    next_id: u32,
    held_id: Option<u32>,
    last_pointer: Option<(f32, f32)>,
    drag_vel: (f32, f32),
    thaw_frac: f32,
}

impl SnowBallSystem {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn balls(&self) -> &[SnowBall] {
        &self.balls
    }

    pub fn snowball_count(&self) -> usize {
        self.balls.len()
    }

    /// Number of assembled 2- or 3-tier snowmen currently standing.
    pub fn snowman_count(&self) -> usize {
        self.balls
            .iter()
            .filter(|b| b.stacked_on.is_some() && !self.has_child(b.id))
            .count()
    }

    pub fn has_active_work(&self) -> bool {
        self.held_id.is_some() || self.balls.iter().any(|b| !b.dormant)
    }

    fn has_child(&self, id: u32) -> bool {
        self.balls.iter().any(|b| b.stacked_on == Some(id))
    }

    fn stack_depth(&self, id: u32) -> usize {
        let mut depth = 1;
        let mut cur = id;
        for _ in 0..4 {
            let Some(parent) = self
                .balls
                .iter()
                .find(|b| b.id == cur)
                .and_then(|b| b.stacked_on)
            else {
                break;
            };
            depth += 1;
            cur = parent;
        }
        depth
    }

    fn alloc_id(&mut self) -> u32 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        self.next_id
    }

    /// Spawn a settled 3-tier snowman at normalized horizontal position `col_frac` (`0.12..=0.88`).
    pub fn spawn_snowman(
        &mut self,
        col_frac: f32,
        cols: u16,
        _rows: u16,
        ledger: &mut MaterialLedger,
    ) -> u32 {
        let b_id = self.alloc_id();
        let m_id = self.alloc_id();
        let h_id = self.alloc_id();
        let (tiers, quanta) =
            crate::snowman_render::build_snowman_tiers(col_frac, cols, b_id, m_id, h_id);
        self.balls.extend_from_slice(&tiers);
        ledger.import(MaterialBucket::HeldInEntities, quanta);
        b_id
    }

    /// Launch a snowball from `(col, row)` with velocity `(vx, vy)` (cols/s, rows/s upward).
    #[allow(clippy::too_many_arguments)]
    pub fn throw_snowball(
        &mut self,
        col: f32,
        row: f32,
        vx: f32,
        vy: f32,
        mass: f32,
        rows: u16,
        ledger: &mut MaterialLedger,
    ) -> u32 {
        let id = self.alloc_id();
        let m = mass.clamp(MIN_BALL_MASS, MAX_BALL_MASS);
        let y_row = (f32::from(rows.saturating_sub(1)) - row).max(0.5);
        self.balls.push(SnowBall {
            id,
            x_col: col,
            y_row,
            vx: if vx.is_finite() { vx } else { 0.0 },
            vy: if vy.is_finite() { vy } else { 0.0 },
            mass: m,
            angle: 0.0,
            stacked_on: None,
            head_dwell_s: 0.0,
            has_scarf: false,
            grounded: false,
            held: false,
            dormant: false,
        });
        ledger.import(MaterialBucket::HeldInEntities, m.round() as u64);
        id
    }

    /// Secondary-button pointer grab, ground rolling (scooping parked snow), stacking, and throwing.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_pointer(
        &mut self,
        phase: PointerPhase,
        col: f32,
        row: f32,
        cols: u16,
        rows: u16,
        pool: &mut ParticlePool,
        ledger: &mut MaterialLedger,
    ) -> bool {
        if !col.is_finite() || !row.is_finite() {
            return false;
        }
        let max_c = f32::from(cols.saturating_sub(1));
        let max_r = f32::from(rows.saturating_sub(1));
        let cx = col.clamp(0.0, max_c);
        let y_row = (max_r - row).clamp(0.0, max_r);

        match phase {
            PointerPhase::Down => {
                self.last_pointer = Some((cx, y_row));
                self.drag_vel = (0.0, 0.0);
                // Grab closest existing snowball within generous radius.
                let hit = self
                    .balls
                    .iter()
                    .enumerate()
                    .find(|(_, b)| {
                        let dx = b.x_col - cx;
                        let dy = b.y_row - y_row;
                        dx * dx + dy * dy <= (b.radius_cols() + 1.5).powi(2)
                    })
                    .map(|(i, _)| i);
                if let Some(idx) = hit {
                    if let Some(b) = self.balls.get_mut(idx) {
                        b.held = true;
                        b.stacked_on = None;
                        b.dormant = false;
                        self.held_id = Some(b.id);
                    }
                    return true;
                }
                // Otherwise scoop parked snow grains near `(cx, y_row)` — y-aware so clicking
                // high in empty sky above the snowbank does NOT scoop floor snow (`BM-123`).
                let counts = pool.scoop_settled_grains_near_xy_detailed(
                    MATERIAL_SNOW,
                    cx,
                    y_row,
                    3.0,
                    2.5,
                    rows,
                    12,
                );
                let scooped = counts.total();
                if scooped > 0 {
                    counts.transfer_to(MaterialBucket::HeldInEntities, ledger);
                    let id = self.alloc_id();
                    let m = (scooped as f32).max(MIN_BALL_MASS);
                    let r_row = (1.4 + m.sqrt() * 0.36) * 0.25;
                    self.balls.push(SnowBall {
                        id,
                        x_col: cx,
                        y_row: y_row.max(r_row),
                        vx: 0.0,
                        vy: 0.0,
                        mass: m,
                        angle: 0.0,
                        stacked_on: None,
                        head_dwell_s: 0.0,
                        has_scarf: false,
                        grounded: y_row <= r_row + 1.0,
                        held: true,
                        dormant: false,
                    });
                    self.held_id = Some(id);
                    return true;
                }
                false
            }
            PointerPhase::Drag => {
                let (px, py) = self.last_pointer.unwrap_or((cx, y_row));
                let dx = cx - px;
                let dy = y_row - py;
                self.last_pointer = Some((cx, y_row));
                self.drag_vel = (
                    (dx / 0.016).clamp(-45.0, 45.0),
                    (dy / 0.016).clamp(-30.0, 30.0),
                );
                let Some(hid) = self.held_id else {
                    return false;
                };
                if let Some(b) = self.balls.iter_mut().find(|b| b.id == hid) {
                    b.x_col = cx;
                    b.y_row = y_row.max(b.radius_rows());
                    b.dormant = false;
                    // Rolling near ground scoops settled snow grains and grows mass/radius.
                    if b.y_row <= b.radius_rows() + 1.5 && dx.abs() > 0.05 && b.mass < MAX_BALL_MASS
                    {
                        b.angle += dx / b.radius_cols().max(0.5);
                        let scoop_cap = ((dx.abs() * 4.0).ceil() as usize).clamp(1, 24);
                        let counts = pool.scoop_settled_grains_near_xy_detailed(
                            MATERIAL_SNOW,
                            cx,
                            b.y_row,
                            b.radius_cols() + 1.5,
                            b.radius_rows() + 1.5,
                            rows,
                            scoop_cap,
                        );
                        let scooped = counts.total();
                        if scooped > 0 {
                            b.mass = (b.mass + scooped as f32).min(MAX_BALL_MASS);
                            counts.transfer_to(MaterialBucket::HeldInEntities, ledger);
                        }
                    }
                    return true;
                }
                false
            }
            PointerPhase::Up => {
                let Some(hid) = self.held_id.take() else {
                    return false;
                };
                let (vx, vy) = self.drag_vel;
                if let Some(b) = self.balls.iter_mut().find(|b| b.id == hid) {
                    b.held = false;
                    b.vx = vx;
                    b.vy = vy;
                    b.dormant = false;
                }
                self.try_stack_ball(hid);
                self.last_pointer = None;
                true
            }
            PointerPhase::Move => false,
        }
    }

    fn try_stack_ball(&mut self, child_id: u32) {
        let Some(child) = self.balls.iter().find(|b| b.id == child_id).copied() else {
            return;
        };
        if child.vx.hypot(child.vy) > 18.0 {
            return;
        }
        let target = self
            .balls
            .iter()
            .find(|p| {
                p.id != child_id
                    && !self.has_child(p.id)
                    && self.stack_depth(p.id) < 3
                    && (child.x_col - p.x_col).abs() <= p.radius_cols() + child.radius_cols() + 1.0
                    && child.y_row >= p.y_row
                    && child.radius_px() <= p.radius_px() * 1.15
            })
            .copied();
        if let Some(parent) = target {
            let depth = self.stack_depth(parent.id) + 1;
            if let Some(c) = self.balls.iter_mut().find(|b| b.id == child_id) {
                c.stacked_on = Some(parent.id);
                c.x_col = parent.x_col;
                c.y_row = parent.y_row + parent.radius_rows() + c.radius_rows() * 0.88;
                c.vx = 0.0;
                c.vy = 0.0;
                c.grounded = true;
                c.has_scarf = depth >= 2;
                c.dormant = false;
            }
        }
    }

    /// Step free snowballs (4×`4 ms` substeps per `16 ms` tick), collisions/topples,
    /// head dwell animation, and dormancy (`P01`).
    pub fn step(
        &mut self,
        dt_sec: f32,
        gravity_y: f32,
        cols: u16,
        _rows: u16,
        pool: &mut ParticlePool,
        ledger: &mut MaterialLedger,
    ) {
        if self.balls.is_empty() || !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        let max_x = f32::from(cols.saturating_sub(1));
        let mut to_shatter: Vec<u32> = Vec::new();
        let substeps = ((dt_sec * 250.0).round() as usize).clamp(1, 8);
        let h = dt_sec / (substeps as f32);

        for _ in 0..substeps {
            let snapshot = self.balls.clone();
            for b in &mut self.balls {
                if b.held || b.dormant {
                    continue;
                }
                if let Some(pid) = b.stacked_on {
                    if let Some(parent) = snapshot.iter().find(|p| p.id == pid) {
                        b.x_col = parent.x_col;
                        b.y_row = parent.y_row + parent.radius_rows() + b.radius_rows() * 0.88;
                        b.head_dwell_s += h;
                        if b.head_dwell_s >= 1.8 {
                            b.dormant = true;
                        }
                    } else {
                        b.stacked_on = None;
                    }
                    continue;
                }
                b.vy += gravity_y * h;
                b.x_col = (b.x_col + b.vx * h).clamp(0.0, max_x);
                b.y_row += b.vy * h;
                let floor = b.radius_rows();
                if b.y_row <= floor {
                    b.y_row = floor;
                    b.vy = 0.0;
                    b.vx *= (1.0 - 4.5 * h).clamp(0.0, 1.0);
                    b.angle += (b.vx * h) / b.radius_cols().max(0.5);
                    b.grounded = true;
                    if b.vx.abs() < 0.05 {
                        b.vx = 0.0;
                        b.dormant = true;
                    }
                } else {
                    b.grounded = false;
                }
                // Fast thrown/rolled snowball approaching a stacked ball topples the stack.
                if b.vx.hypot(b.vy) > 12.0 {
                    for other in &snapshot {
                        if other.id == b.id || other.stacked_on.is_none() {
                            continue;
                        }
                        let rx = other.x_col - b.x_col;
                        let ry = other.y_row - b.y_row;
                        let approaching = rx * b.vx + ry * b.vy > 0.0;
                        if approaching
                            && rx.hypot(ry) <= b.radius_cols() + other.radius_cols() + 0.6
                        {
                            to_shatter.push(other.id);
                            if let Some(pid) = other.stacked_on {
                                to_shatter.push(pid);
                            }
                        }
                    }
                }
            }
        }

        // Try stacking any slow unstacked balls that landed near a base ball.
        let free_ids: Vec<u32> = self
            .balls
            .iter()
            .filter(|b| !b.held && b.stacked_on.is_none() && !b.dormant)
            .map(|b| b.id)
            .collect();
        for id in free_ids {
            self.try_stack_ball(id);
        }

        // Shatter toppled balls back into airborne snow crumbs conserving ledger mass (`C05`).
        crate::snowman_render::shatter_toppled_balls(&mut self.balls, &to_shatter, pool, ledger);
    }

    /// Shrink snowballs/snowmen during positive `ambient_c` thaw (`HeldInEntities -> Loose`).
    pub fn thaw_step(&mut self, ambient_c: f32, dt_sec: f32, ledger: &mut MaterialLedger) -> u64 {
        if ambient_c <= 0.0 || self.balls.is_empty() {
            return 0;
        }
        let melt_delta = ambient_c * 8.0 * dt_sec;
        let mut melted_total = 0u64;
        for b in &mut self.balls {
            b.mass -= melt_delta;
            b.dormant = false;
            self.thaw_frac += melt_delta;
        }
        let whole = self.thaw_frac.floor() as u64;
        if whole > 0 {
            self.thaw_frac -= whole as f32;
            let moved = whole.min(ledger.held_in_entities);
            if moved > 0 {
                ledger.transfer(MaterialBucket::HeldInEntities, MaterialBucket::Loose, moved);
                melted_total += moved;
            }
        }
        self.balls.retain(|b| b.mass >= MIN_BALL_MASS * 0.5);
        melted_total
    }

    /// Rasterize snowballs and assembled snowmen within `PlayableBounds` (`ground_rows`).
    pub fn collect_samples(
        &self,
        cols: u16,
        ground_rows: u16,
        y_min_px: i32,
        out: &mut Vec<SubpixelSample>,
    ) {
        crate::snowman_render::collect_snowman_samples(
            &self.balls,
            cols,
            ground_rows,
            y_min_px,
            out,
        );
    }
}
