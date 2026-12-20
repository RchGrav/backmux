//! The compositor owns a single pointer. Only whole-console gestures dispatch
//! input here. A pane broker has already delivered its own input to the PTY.
mod draw;

use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, CStr};

const FRAME_MS: i64 = 16;
const GRAB_MS: i64 = 100;
const CLICK_MS: i64 = 165;
const RETICLE_MS: i64 = 950;
const POINTER_MS: i64 = 3300;
const VIEW_MS: i64 = 5000;
const FADE_MS: i64 = 700;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Move,
    Click,
    Press,
    Drag,
    Release,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy)]
struct Target {
    point: Point,
    action: Action,
}

struct Glide {
    from: Point,
    to: Target,
    start: i64,
    duration: i64,
}

#[derive(Default)]
struct Pointer {
    position: Option<Point>,
    queue: VecDeque<Target>,
    glide: Option<Glide>,
    next: i64,
    control: bool,
    pressed: bool,
    pulse: i64,
    reticle: i64,
    hide: i64,
}

#[derive(Default)]
pub struct Feedback {
    pointer: Pointer,
    viewed: HashMap<Vec<u8>, i64>,
    view_next: Option<i64>,
    overlay: draw::Overlay,
}

#[repr(C)]
pub struct Step {
    x: i32,
    y: i32,
    button: i32,
    release: bool,
    done: bool,
    redraw: bool,
}

impl Step {
    fn at(point: Point) -> Self {
        Self {
            x: point.x,
            y: point.y,
            button: -1,
            release: false,
            done: false,
            redraw: false,
        }
    }
}

impl Glide {
    fn new(from: Point, to: Target, now: i64, speed: i32, pressed: bool) -> Self {
        let distance = ((to.point.x - from.x) as f64).hypot(2.0 * (to.point.y - from.y) as f64);
        // Two legs of the longest drag must fit the 3 s control deadline.
        let duration = if speed <= 0 || distance == 0.0 {
            0
        } else {
            let base = if pressed {
                300. + distance * 4.
            } else {
                235. + distance * 3.
            };
            (base * 100. / speed as f64).clamp(135., 1160.) as i64
        };
        Self {
            from,
            to,
            start: now,
            duration,
        }
    }

    fn sample(&self, now: i64, pressed: bool) -> Point {
        let t = (now - self.start) as f64 / self.duration as f64;
        let f = t * t * (3. - 2. * t);
        let bend = if pressed { 0. } else { 0.25 * f * (1. - f) };
        let lerp = |a, b, u: f64| (a as f64 + (b - a) as f64 * u).round() as i32;
        Point {
            x: lerp(self.from.x, self.to.point.x, f + bend),
            y: lerp(self.from.y, self.to.point.y, f - bend),
        }
    }
}

impl Pointer {
    fn enqueue(&mut self, target: Target, start: Point, control: bool) {
        if self.control && !control {
            return;
        }
        if control && !self.control {
            self.queue.clear();
            self.glide = None;
            self.pressed = false;
            self.next = 0;
        }
        self.control = control;
        self.position.get_or_insert(start);
        // Bound the display backlog without dropping any request to the PTY.
        if !control && self.queue.len() >= 8 {
            self.queue.clear();
        }
        if matches!(target.action, Action::Move | Action::Drag)
            && self
                .queue
                .back()
                .is_some_and(|last| last.action == target.action)
        {
            self.queue.pop_back();
        }
        self.queue.push_back(target);
    }

    fn pending(&self) -> bool {
        self.glide.is_some() || !self.queue.is_empty()
    }

    fn tick(&mut self, now: i64, speed: i32) -> Step {
        let current = self.position.unwrap_or_default();
        let mut step = Step::at(current);
        for timer in [&mut self.pulse, &mut self.reticle, &mut self.hide] {
            if *timer > 0 && *timer <= now {
                *timer = 0;
                step.redraw = true;
            }
        }
        if !self.pending() || now < self.next {
            return step;
        }
        let glide = self.glide.get_or_insert_with(|| {
            Glide::new(
                current,
                self.queue.pop_front().unwrap(),
                now,
                speed,
                self.pressed,
            )
        });
        let end = glide.start + glide.duration;
        let point = if now < end && speed > 0 {
            glide.sample(now, self.pressed)
        } else {
            glide.to.point
        };
        step.x = point.x;
        step.y = point.y;
        step.redraw = true;
        self.position = Some(point);
        self.hide = now + POINTER_MS;
        self.reticle = now + RETICLE_MS;
        if now < end && speed > 0 {
            if self.control && self.pressed && point != current {
                step.button = 32;
            }
            self.next = (now + FRAME_MS).min(end);
            return step;
        }
        self.next = now;
        let action = self.glide.take().unwrap().to.action;
        if self.control {
            step.button = match action {
                Action::Move => 35,
                Action::Up => 64,
                Action::Down => 65,
                Action::Release | Action::Drag => 32,
                _ => 0,
            };
            step.release = matches!(action, Action::Release | Action::Click);
            step.done = self.queue.is_empty();
            // A completed press frees the request slot for a screenshot,
            // while the gesture still owns the button until release.
            self.control = !step.done || matches!(action, Action::Press | Action::Drag);
        }
        match action {
            Action::Press | Action::Drag => {
                self.pressed = true;
                if action == Action::Press && speed > 0 {
                    self.next += GRAB_MS;
                }
            }
            Action::Click | Action::Down | Action::Up => {
                self.pulse = now + CLICK_MS;
                self.next = self.pulse;
            }
            Action::Release => self.pressed = false,
            Action::Move => {}
        }
        step
    }
}

#[no_mangle]
pub extern "C" fn bm_feedback_new() -> *mut Feedback {
    Box::into_raw(Box::default())
}

#[no_mangle]
pub unsafe extern "C" fn bm_feedback_free(state: *mut Feedback) {
    if !state.is_null() {
        drop(Box::from_raw(state));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_feedback_view(state: &mut Feedback, id: *const c_char, now: i64) {
    state
        .viewed
        .insert(CStr::from_ptr(id).to_bytes().to_vec(), now + VIEW_MS);
    state.view_next = Some(now);
}

#[no_mangle]
pub unsafe extern "C" fn bm_feedback_queue(
    state: &mut Feedback,
    action: *const c_char,
    x: i32,
    y: i32,
    start_x: i32,
    start_y: i32,
    control: bool,
) -> bool {
    let action = match CStr::from_ptr(action).to_bytes() {
        b"move" => Action::Move,
        b"click" => Action::Click,
        b"scroll-up" => Action::Up,
        b"scroll-down" => Action::Down,
        b"press" => Action::Press,
        b"drag" if !control || bm_feedback_held(state) => Action::Drag,
        b"release" => Action::Release,
        _ => return false,
    };
    state.pointer.enqueue(
        Target {
            point: Point { x, y },
            action,
        },
        Point {
            x: start_x,
            y: start_y,
        },
        control,
    );
    true
}

#[no_mangle]
pub extern "C" fn bm_feedback_busy(state: &Feedback) -> bool {
    state.pointer.control && state.pointer.pending()
}

#[no_mangle]
pub extern "C" fn bm_feedback_held(state: &Feedback) -> bool {
    state.pointer.control && state.pointer.pressed
}

#[no_mangle]
pub extern "C" fn bm_feedback_due(state: &Feedback, now: i64) -> i64 {
    let p = &state.pointer;
    [
        state.view_next,
        p.pending().then_some(p.next),
        (p.hide > 0).then_some(p.hide),
        (p.pulse > 0).then_some(p.pulse),
        (p.reticle > 0).then_some(p.reticle),
    ]
    .into_iter()
    .flatten()
    .min()
    .map_or(-1, |deadline| (deadline - now).max(0))
}

#[no_mangle]
pub extern "C" fn bm_feedback_tick(state: &mut Feedback, now: i64, speed: i32) -> Step {
    let mut step = state.pointer.tick(now, speed);
    if state.view_next.is_some_and(|t| t <= now) {
        step.redraw = true;
        state.viewed.retain(|_, end| *end > now);
        state.view_next = state
            .viewed
            .values()
            .map(|end| {
                if speed <= 0 {
                    *end
                } else if end - now > FADE_MS {
                    end - FADE_MS
                } else {
                    (*end).min(now + 32)
                }
            })
            .min();
    }
    step
}

#[no_mangle]
pub extern "C" fn bm_feedback_cancel(state: &mut Feedback) -> Step {
    let p = std::mem::take(&mut state.pointer);
    let mut step = Step::at(p.position.unwrap_or_default());
    step.release = p.control && p.pressed;
    step.done = p.control && p.pending();
    step.redraw = p.position.is_some();
    step
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(state: &mut Feedback, action: Action, x: i32, control: bool) {
        state.pointer.enqueue(
            Target {
                action,
                point: Point { x, y: 5 },
            },
            Point { x: 10, y: 5 },
            control,
        );
    }

    #[test]
    fn held_button_allows_capture_and_survives_feedback_until_cancelled() {
        let mut state = Feedback::default();
        for (action, x, button) in [(Action::Press, 10, 0), (Action::Drag, 17, 32)] {
            queue(&mut state, action, x, true);
            assert!(bm_feedback_busy(&state));
            let step = bm_feedback_tick(&mut state, 1, 0);
            assert_eq!(
                (step.x, step.button, step.done, step.release),
                (x, button, true, false)
            );
            assert!(bm_feedback_held(&state));
            assert!(!bm_feedback_busy(&state));
        }
        queue(&mut state, Action::Move, 30, false);
        bm_feedback_tick(&mut state, 10000, 0);
        assert_eq!(bm_feedback_due(&state, 10000), -1);
        let stop = bm_feedback_cancel(&mut state);
        assert_eq!((stop.x, stop.release, stop.done), (17, true, false));
        assert!(!bm_feedback_held(&state));
        assert!(!bm_feedback_cancel(&mut state).release);
    }

    #[test]
    fn controlled_drag_traverses_cells_and_releases_once() {
        let mut state = Feedback::default();
        queue(&mut state, Action::Press, 20, true);
        queue(&mut state, Action::Release, 60, true);
        let mut now = 1;
        let mut events = Vec::new();
        while state.pointer.control && now < 3000 {
            now += bm_feedback_due(&state, now);
            let s = bm_feedback_tick(&mut state, now, 100);
            if s.button >= 0 {
                events.push((s.button, s.x, s.release, s.done));
            }
        }
        assert_eq!(events[0], (0, 20, false, false));
        assert_eq!(*events.last().unwrap(), (32, 60, true, true));
        assert!(events.len() > 8);
        for e in events[1..events.len() - 1].windows(2) {
            assert_eq!(e[0], (32, e[0].1, false, false));
            assert!(e[0].1 < e[1].1);
        }
        assert!(!bm_feedback_cancel(&mut state).release);
    }

    #[test]
    fn direct_feedback_does_not_send_input_or_finish_a_console_request() {
        let mut state = Feedback::default();
        queue(&mut state, Action::Press, 10, false);
        queue(&mut state, Action::Drag, 20, false);
        queue(&mut state, Action::Release, 35, false);
        let mut now = 1;
        let mut held = Vec::new();
        while state.pointer.pending() && now < 3000 {
            now += bm_feedback_due(&state, now);
            let step = bm_feedback_tick(&mut state, now, 100);
            assert_eq!(step.button, -1);
            assert!(!step.release && !step.done && !bm_feedback_busy(&state));
            if state.pointer.pressed {
                held.push(step.x);
            }
        }
        assert!(held.contains(&10) && held.contains(&20));
        assert!(!state.pointer.pressed);
        assert_eq!(state.pointer.position.unwrap().x, 35);
    }

    #[test]
    fn interrupted_grab_is_released_before_user_input() {
        let mut state = Feedback::default();
        queue(&mut state, Action::Press, 10, true);
        queue(&mut state, Action::Release, 50, true);
        assert_eq!(bm_feedback_tick(&mut state, 10, 100).button, 0);
        let stop = bm_feedback_cancel(&mut state);
        assert!(stop.release && stop.done && stop.redraw);
        assert_eq!(stop.x, 10);
        assert_eq!(bm_feedback_due(&state, 10), -1);
    }

    #[test]
    fn slide_off_delivers_the_click_immediately_but_keeps_visible_feedback() {
        let mut state = Feedback::default();
        queue(&mut state, Action::Click, 41, true);
        let click = bm_feedback_tick(&mut state, 33, 0);
        assert_eq!(
            (click.button, click.x, click.release, click.done),
            (0, 41, true, true)
        );
        assert_eq!(bm_feedback_due(&state, 33), CLICK_MS);
        assert!(bm_feedback_tick(&mut state, 33 + CLICK_MS, 0).redraw);
        assert_eq!(state.pointer.pulse, 0);
        assert!(bm_feedback_tick(&mut state, 33 + POINTER_MS, 0).redraw);
        assert_eq!(bm_feedback_due(&state, 33 + POINTER_MS), -1);
    }

    #[test]
    fn viewing_extends_from_each_capture_then_stops_all_wakeups() {
        let mut state = Feedback::default();
        for t in [100, 4100] {
            unsafe {
                bm_feedback_view(&mut state, c"target".as_ptr(), t);
            }
            assert!(bm_feedback_tick(&mut state, t, 100).redraw);
            assert_eq!(bm_feedback_due(&state, t), VIEW_MS - FADE_MS);
        }
        assert!(!bm_feedback_tick(&mut state, 5200, 100).redraw);
        assert_eq!(state.viewed.len(), 1);
        assert!(bm_feedback_tick(&mut state, 8600, 100).redraw);
        assert_eq!(bm_feedback_due(&state, 8600), 32);
        assert!(bm_feedback_tick(&mut state, 9100, 100).redraw);
        assert!(state.viewed.is_empty());
        assert_eq!(bm_feedback_due(&state, 9100), -1);
    }
}
