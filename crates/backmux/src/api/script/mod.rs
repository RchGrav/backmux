//! The interpreter has no application handles. Only the parent resolves
//! method names, validates arguments and dispatches application operations.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    process::Command,
    sync::OnceLock,
};

pub const WORKER: &str = "backmux-script-worker-v1";
pub const MAX_CALLS: usize = 64;
const MAX_FRAME: usize = 4 * 1024 * 1024;
type Worker = fn() -> io::Result<Command>;
static START: OnceLock<Worker> = OnceLock::new();

pub fn install_worker(start: Worker) -> Result<(), Worker> {
    START.set(start)
}

#[derive(Serialize, Deserialize)]
pub enum Frame {
    Start {
        source: String,
        inputs: Value,
        methods: Vec<String>,
    },
    Call {
        method: String,
        args: Value,
    },
    Return(Value),
    Done {
        value: Value,
        stdout: String,
    },
    Failed(String),
}

impl Frame {
    pub fn send(&self, mut out: impl Write) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The script message exceeds 4 MiB.",
            ));
        }
        out.write_all(&(bytes.len() as u32).to_be_bytes())?;
        out.write_all(&bytes)?;
        out.flush()
    }

    pub fn read(mut input: impl Read) -> io::Result<Self> {
        let mut size = [0; 4];
        input.read_exact(&mut size)?;
        let len = u32::from_be_bytes(size) as usize;
        if len > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The script message exceeds 4 MiB.",
            ));
        }
        let mut bytes = vec![0; len];
        input.read_exact(&mut bytes)?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}
