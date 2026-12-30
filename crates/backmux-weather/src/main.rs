//! Export a self-contained scene-lab input to stdout.
use std::io::{self, Write};

fn main() -> io::Result<()> {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "thunderstorm".into());
    let report = backmux_weather::preset(&name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unknown weather preset {name}"),
        )
    })?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer(&mut out, &backmux_weather::package(&report))?;
    out.flush()
}
