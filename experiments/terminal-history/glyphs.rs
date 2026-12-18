//! A map contains the variable part only. IDs below 96 have permanent meanings.
const FIRST: usize = 96;
const LIMIT: usize = 256 - FIRST;
type Map = Vec<String>;

fn id(map: &Map, text: &str) -> u8 {
    u8::try_from(FIRST + map.iter().position(|g| g == text).unwrap()).unwrap()
}

// An unchanged table needs no record. Counts and UTF-8 lengths use one byte here.
fn delta(old: &Map, removed: &[u8], added: &[&str]) -> Vec<u8> {
    if removed.is_empty() && added.is_empty() {
        return vec![];
    }
    assert!(old.len() <= LIMIT && removed.len() <= old.len());
    assert!(removed.windows(2).all(|p| p[0] < p[1]));
    assert!(removed
        .iter()
        .all(|&n| (FIRST..FIRST + old.len()).contains(&usize::from(n))));
    assert!(old.len() - removed.len() + added.len() <= LIMIT);
    let mut bytes = vec![removed.len() as u8];
    bytes.extend_from_slice(removed);
    bytes.push(added.len() as u8);
    for text in added {
        bytes.push(u8::try_from(text.len()).unwrap());
        bytes.extend_from_slice(text.as_bytes());
    }
    bytes
}

fn rotate(old: &Map, bytes: &[u8], screens: &mut [Vec<u8>; 2]) -> Option<Map> {
    if bytes.is_empty() {
        return Some(old.clone());
    }
    let mut input = bytes.iter().copied();
    let mut removed = [false; 256];
    for _ in 0..input.next()? {
        let i = usize::from(input.next()?);
        if !(FIRST..FIRST + old.len()).contains(&i) || removed[i] {
            return None;
        }
        removed[i] = true;
    }
    let mut next = Map::new();
    let mut translation = [0; 256];
    for (i, text) in old.iter().enumerate() {
        if !removed[FIRST + i] {
            translation[FIRST + i] = (FIRST + next.len()) as u8;
            next.push(text.clone());
        }
    }
    for _ in 0..input.next()? {
        let len = input.next()? as usize;
        let text = input.by_ref().take(len).collect::<Vec<_>>();
        let text = String::from_utf8(text).ok()?;
        if text.len() != len || len == 0 || next.len() == LIMIT || next.contains(&text) {
            return None;
        }
        next.push(text);
    }
    if input.next().is_some() {
        return None;
    }
    if screens
        .iter()
        .flatten()
        .any(|&v| usize::from(v) >= FIRST && translation[usize::from(v)] == 0)
    {
        return None;
    }
    for v in screens.iter_mut().flatten() {
        if usize::from(*v) >= FIRST {
            *v = translation[usize::from(*v)];
        }
    }
    Some(next)
}

pub fn run() {
    let old: Map = ["│", "⠋", "─", "⠙", "┌", "┐"].map(String::from).into();
    let mut screens = [vec![1, 96, 98], vec![100, 101]];
    let original = screens.clone();
    assert!(rotate(&old, &delta(&old, &[100], &[]), &mut screens).is_none());
    assert_eq!(screens, original);
    let bytes = delta(&old, &[97, 99], &["◆", "●"]);
    let next = rotate(&old, &bytes, &mut screens).unwrap();
    assert_eq!(next, ["│", "─", "┌", "┐", "◆", "●"]);
    assert_eq!(screens, [vec![1, 96, 97], vec![98, 99]]);
    assert_eq!(screens[0][2] ^ id(&next, "─"), 0);
    assert_eq!(screens[1][1] ^ id(&next, "┐"), 0);
    assert_eq!(bytes.len(), 12);
    let stable = delta(&next, &[], &[]);
    assert!(stable.is_empty());
    assert_eq!(rotate(&next, &stable, &mut screens).unwrap(), next);
    let large: Map = (0..LIMIT as u32)
        .map(|i| char::from_u32(0x2800 + i).unwrap().to_string())
        .collect();
    assert_eq!(id(&large, large.last().unwrap()), 255);
    churn(&large);
    let mut held = [vec![96], vec![255]];
    let patch = delta(&large, &[97], &["◆"]);
    let compact = rotate(&large, &patch, &mut held).unwrap();
    assert_eq!(held[1], [254]);
    assert_eq!(id(&compact, "◆"), 255);
    assert!(rotate(&compact, &[0, 1, 3, 0xe2, 0x97, 0x8f], &mut held).is_none());
    println!("6 glyphs, 2 replacements, {} bytes. 160 glyphs, 1 replacement, {} bytes. Stable map, 0 bytes.",bytes.len(),patch.len());
}

// Rotate one occupied slot out of a full table at each boundary. The first
// 128 entries persist while later entries move toward the first free slot.
fn churn(initial: &Map) {
    let initial_screens = [vec![96, 223], vec![224, 255]];
    let mut old = initial.clone();
    let mut screens = initial_screens.clone();
    let mut updates = vec![];
    let mut complete = vec![];
    let mut checkpoints = vec![];
    for i in 0..256 {
        let add = char::from_u32(0x4e00 + i).unwrap().to_string();
        let patch = delta(&old, &[225], &[&add]);
        let previous = screens.clone();
        let next = rotate(&old, &patch, &mut screens).unwrap();
        assert_eq!(&next[..128], &initial[..128]);
        assert_eq!(screens[0], previous[0]);
        for (&a, &b) in previous.iter().flatten().zip(screens.iter().flatten()) {
            assert_eq!(old[usize::from(a) - FIRST], next[usize::from(b) - FIRST]);
        }
        let incoming = id(&next, &add);
        let change = screens[1][1] ^ incoming;
        screens[1][1] ^= change;
        assert_eq!(screens[1][1], 255);
        let all: Vec<_> = next.iter().map(String::as_str).collect();
        let full = delta(&vec![], &[], &all);
        assert_eq!(rotate(&vec![], &full, &mut [vec![], vec![]]).unwrap(), next);
        updates.extend_from_slice(&patch);
        complete.extend(full);
        checkpoints.push((patch, change));
        old = next;
    }
    // Arbitrary seeks start from the same independent keyframe. Only map
    // patches and the one genuine cell XOR are available during reconstruction.
    for stop in [256, 255, 128, 1, 0, 32] {
        let mut map = initial.clone();
        let mut restored = initial_screens.clone();
        for (patch, xor) in &checkpoints[..stop] {
            map = rotate(&map, patch, &mut restored).unwrap();
            restored[1][1] ^= xor;
        }
        assert_eq!(restored, initial_screens);
        let mut expected = initial.clone();
        for i in 0..stop {
            expected.remove(225 - FIRST);
            expected.push(char::from_u32(0x4e00 + i as u32).unwrap().to_string());
        }
        assert_eq!(map, expected);
    }
    super::sizes("256 complete glyph tables", complete);
    super::sizes("256 longest-up updates", updates);
}
