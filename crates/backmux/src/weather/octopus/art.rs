//! Original 8×8 Braille frames. Each string is two rows of four cells.
//! Rotate on the dot grid so even a one-dot translation stays aligned.
use super::super::scene::DOT;

pub(super) const TURN: [&str; 24] = [
    "⠀⢾⡷⠀⡔⠝⠫⢢",
    "⠀⢾⡷⠀⢔⠝⠍⡢",
    "⠀⠰⣿⠆⢔⠝⠑⡄",
    "⢀⢠⣶⡄⠕⡩⢪⠀",
    "⠐⢄⣴⣦⠔⡩⠓⠄",
    "⠠⣃⣴⣦⢜⠌⠓⠄",
    "⠩⣢⣠⣄⣐⠝⠙⠋",
    "⠪⣢⣠⣄⢌⠜⠙⠋",
    "⠪⣢⢀⡀⠤⠊⠻⠟",
    "⢌⢪⣂⠀⠒⠑⠿⠃",
    "⢌⢢⡠⠂⠠⠋⣿⠆",
    "⠪⢒⡔⠤⠠⠋⣿⠆",
    "⠣⣢⣔⠜⠀⢾⡷⠀",
    "⠪⣐⣔⠕⠀⢾⡷⠀",
    "⠘⢄⣔⠕⠰⣿⠆⠀",
    "⠀⡣⣊⢔⠘⠿⠃⠁",
    "⠐⢤⣊⠔⠻⠟⠑⠄",
    "⠐⢤⡐⡕⠻⠟⢩⠂",
    "⣠⣄⣔⠍⠙⠋⠫⣂",
    "⣠⣄⡔⡑⠙⠋⠫⡢",
    "⣴⣦⡠⠒⠈⠁⠫⡢",
    "⢠⣶⢄⠤⠀⠩⡣⡑",
    "⠰⣿⣠⠂⠠⠊⠣⡑",
    "⠰⣿⣠⠂⠒⠜⠥⡢",
];
pub(super) const RAISE: [&str; 6] = [
    "⠀⣴⣦⠀⡔⠜⠣⢢",
    "⠀⣴⣦⠀⢎⠜⠣⡱",
    "⡀⣴⣦⢀⢈⠜⠣⡁",
    "⡆⣴⣦⢰⢈⠜⠣⡁",
    "⡎⣴⣦⢱⢈⠜⠣⡁",
    "⡇⣴⣦⢸⢈⠜⠣⡁",
];
pub(super) const LEFT: [&str; 6] = [
    "⠀⣴⣦⠀⡔⠜⠣⢢",
    "⡀⣴⣦⠀⠈⠜⠣⢢",
    "⡆⣴⣦⠀⠈⠜⠣⢢",
    "⡖⣴⣦⠀⠈⠜⠣⢢",
    "⡆⣴⣦⠀⠈⠜⠣⢢",
    "⡀⣴⣦⠀⠈⠜⠣⢢",
];
pub(super) const RIGHT: [&str; 6] = [
    "⠀⣴⣦⠀⡔⠜⠣⢢",
    "⠀⣴⣦⢀⡔⠜⠣⠁",
    "⠀⣴⣦⢰⡔⠜⠣⠁",
    "⠀⣴⣦⢲⡔⠜⠣⠁",
    "⠀⣴⣦⢰⡔⠜⠣⠁",
    "⠀⣴⣦⢀⡔⠜⠣⠁",
];
pub(super) const SWIM: [&str; 6] = [
    "⠀⣴⣦⠀⡔⠜⠣⢢",
    "⠀⢾⡷⠀⢰⠝⠫⡆",
    "⠀⢾⡷⠀⠀⡏⢹⠀",
    "⠀⢾⡷⠀⢠⠫⠝⡄",
    "⠀⢾⡷⠀⡔⠝⠫⢢",
    "⠀⣴⣦⠀⢆⠜⠣⡰",
];
pub(super) const DIVE: [&str; 6] = [
    "⠣⢢⡔⠜⠀⠻⠟⠀",
    "⠸⣢⣔⠇⠀⢾⡷⠀",
    "⠀⣇⣸⠀⠀⢾⡷⠀",
    "⠘⣔⣢⠃⠀⢾⡷⠀",
    "⠣⣢⣔⠜⠀⢾⡷⠀",
    "⠎⢢⡔⠱⠀⠻⠟⠀",
];
pub(super) const FEEL: [&str; 6] = [
    "⠀⢾⡷⠀⢔⠝⠫⡢",
    "⠀⢾⡷⠀⢔⠹⡫⡢",
    "⠀⢾⡷⠀⠔⡙⡫⡔",
    "⠀⢾⡷⠀⢆⠙⠋⡰",
    "⠀⢾⡷⠀⢢⢝⢋⠢",
    "⠀⢾⡷⠀⢔⢝⠏⡢",
];
pub(super) const CAPTURE: [&str; 8] = [
    "⠀⢾⡷⠀⡢⠙⠫⠢",
    "⠀⢾⡷⠀⢐⠝⠋⢆",
    "⠀⢾⡷⠀⠐⡫⠉⢆",
    "⠀⢾⡷⠀⡆⢙⠍⢰",
    "⠀⢾⡷⠀⢆⢙⠍⡰",
    "⠀⢾⡷⠀⠢⣙⣍⠔",
    "⠀⢾⡷⠀⠐⢝⡫⠂",
    "⠀⢾⡷⠀⠀⠪⠕⠀",
];
pub(super) const BURP: [&str; 1] = ["⠀⣴⣦⠀⢈⠜⠣⡁"];

pub(super) fn dots(frame: &str, turns: usize, mut plot: impl FnMut(i32, i32)) {
    for (i, cell) in frame.chars().enumerate() {
        for (b, mask) in DOT.iter().enumerate() {
            if cell as u8 & mask == 0 {
                continue;
            }
            let mut x = (2 * (i % 4) + b % 2) as i32;
            let mut y = (4 * (i / 4) + b / 2) as i32;
            for _ in 0..turns % 4 {
                (x, y) = (7 - y, x);
            }
            plot(x, y);
        }
    }
}

#[test]
fn every_quarter_turn_matches_the_hand_drawn_frame() {
    let bitmap = |frame: &str, turns: usize| {
        let mut bits = 0_u64;
        dots(frame, turns, |x, y| bits |= 1 << (8 * y + x));
        bits
    };
    for (i, frame) in TURN.iter().enumerate() {
        assert_eq!(bitmap(frame, 1), bitmap(TURN[(i + 6) % 24], 0));
    }
    for (i, frame) in SWIM.iter().enumerate() {
        assert_eq!(bitmap(frame, 2), bitmap(DIVE[i], 0));
    }
}
