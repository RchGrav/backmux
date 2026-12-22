//! Borrow the broker's accepted input only while parsing a terminal report.
//! No keyboard or paste bytes are queued on the recording channel.
use th::pinot::mouse::{MouseButton, MouseEvent, MouseKind};

fn event(cb: u8, x: u16, y: u16, release: bool) -> Option<MouseEvent> {
    let low = cb & 3;
    let kind = if cb & 64 != 0 {
        MouseKind::from_u8(3 + low)?
    } else if cb & 32 != 0 {
        MouseKind::Move
    } else if release {
        MouseKind::Release
    } else {
        MouseKind::Press
    };
    Some(MouseEvent {
        kind,
        button: MouseButton::from_u8(low)?,
        mods: (cb >> 2) & 7,
        subcell_q4: 0,
        col: x.checked_sub(1)?,
        row: y.checked_sub(1)?,
    })
}

fn one(src: &[u8]) -> Option<(MouseEvent, &[u8])> {
    if let Some(rest) = src.strip_prefix(b"\x1b[M") {
        let (&[c, x, y], tail) = rest.split_first_chunk::<3>()?;
        let cb = c.checked_sub(32)?;
        return Some((
            event(
                cb,
                u16::from(x.checked_sub(32)?),
                u16::from(y.checked_sub(32)?),
                cb & 3 == 3,
            )?,
            tail,
        ));
    }
    let mut rest = src.strip_prefix(b"\x1b[<")?;
    let mut fields = [0u16; 3];
    for (i, v) in fields.iter_mut().enumerate() {
        if i > 0 {
            rest = rest.strip_prefix(b";")?;
        }
        if !rest.first()?.is_ascii_digit() {
            return None;
        }
        while let Some((d @ b'0'..=b'9', tail)) = rest.split_first() {
            *v = v.checked_mul(10)?.checked_add(u16::from(d - b'0'))?;
            rest = tail;
        }
    }
    let (&term @ (b'M' | b'm'), tail) = rest.split_first()? else {
        return None;
    };
    Some((
        event(
            fields[0].try_into().ok()?,
            fields[1],
            fields[2],
            term == b'm',
        )?,
        tail,
    ))
}

pub(super) fn reports(mut src: &[u8]) -> Vec<MouseEvent> {
    let mut events = Vec::new();
    while !src.is_empty() {
        // Accept only report batches. Embedded escapes inside text, including
        // a bracketed paste, must never become recorded pointer events.
        let Some((ev, rest)) = one(src) else {
            return Vec::new();
        };
        events.push(ev);
        src = rest;
    }
    events
}

#[test]
fn only_complete_pointer_batches_are_observable() {
    let batch = reports(b"\x1b[<0;6;4M\x1b[<0;6;4m\x1b[<35;20;9M");
    assert_eq!(batch.len(), 3);
    assert_eq!(
        (batch[0].col, batch[0].row, batch[0].kind),
        (5, 3, MouseKind::Press)
    );
    assert_eq!(batch[1].kind, MouseKind::Release);
    assert_eq!(
        (batch[2].col, batch[2].row, batch[2].kind),
        (19, 8, MouseKind::Move)
    );
    assert!(reports(b"\x1b[200~\x1b[<0;6;4M\x1b[201~").is_empty());
    assert!(reports(b"\x1b[<0;6;4Mtext").is_empty());
    assert!(reports(b"\x1b[<0;0;2M").is_empty());
    assert!(reports(b"\x1b[<1;99999999;3M").is_empty());
}
