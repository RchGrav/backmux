//! Stream the final screen when the process has no recording or output log.
//! The HSNAP3 layout is defined in src/screen/snapshot_format.c.
use std::io::{self, Read};

pub(super) fn rows(
    mut input: impl Read,
    mut visit: impl FnMut(usize, &str) -> bool,
) -> io::Result<()> {
    let mut header = [0; 41];
    input.read_exact(&mut header)?;
    let field = |i| u16::from_le_bytes([header[i], header[i + 1]]) as usize;
    let (rows, cols) = (field(8), field(10));
    if !(1..=1000).contains(&rows) || !(1..=1000).contains(&cols) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut title = vec![0; field(39)];
    input.read_exact(&mut title)?;
    for row in 0..rows {
        let mut text = String::new();
        for _ in 0..cols {
            let mut cell = [0; 16];
            input.read_exact(&mut cell)?;
            let ch = u32::from_le_bytes([cell[0], cell[1], cell[2], cell[3]]);
            if ch != 0 {
                text.push(char::from_u32(ch).unwrap_or(char::REPLACEMENT_CHARACTER));
            } else if cell[4] != 0 {
                text.push(' ');
            }
            if cell[15] > 30 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            for _ in 0..cell[15] {
                let mut mark = [0; 4];
                input.read_exact(&mut mark)?;
                text.push(
                    char::from_u32(u32::from_le_bytes(mark)).unwrap_or(char::REPLACEMENT_CHARACTER),
                );
            }
        }
        if !visit(row, text.trim_end()) {
            break;
        }
    }
    Ok(())
}

#[test]
fn ignores_snapshot_metadata_and_preserves_marks() {
    let mut data = vec![0; 41];
    data[..8].copy_from_slice(b"HSNAP3\0\0");
    data[8] = 1;
    data[10] = 2;
    data[39] = 4;
    data.extend(b"name");
    let mut cell = [0; 16];
    cell[0] = b'e';
    cell[4] = 1;
    cell[15] = 1;
    data.extend(cell);
    data.extend(0x301u32.to_le_bytes());
    cell[0] = b'Z';
    cell[15] = 0;
    data.extend(cell);
    let mut lines = vec![];
    rows(&data[..], |_, line| {
        lines.push(line.to_owned());
        true
    })
    .unwrap();
    assert_eq!(lines, ["e\u{301}Z"]);
}
