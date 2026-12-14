//! A newer vault can match text from an older segment. Keep the original
//! event boundaries and sequence numbers even when a match spans pages.
use super::Channel;
use crate::{
    acp::{
        client::AcpError,
        event_log::{EventDir, EventRecord, Segment},
    },
    vault::mask::SecretMasker,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Default)]
struct Block {
    data: Vec<u8>,
    sizes: Vec<usize>,
    start: usize,
    end: usize,
    reset: bool,
}

impl Block {
    fn append(&mut self, input: &[u8]) {
        self.data.extend_from_slice(input);
        self.sizes.push(input.len());
        self.end = self.data.len();
    }

    fn needs(&self, mask: &SecretMasker) -> (bool, bool) {
        mask.context(&self.data, self.start, self.end)
    }

    fn prepend(&mut self, before: &[u8]) {
        self.start += before.len();
        self.end += before.len();
        self.data.splice(..0, before.iter().copied());
    }
}

type Blocks = BTreeMap<Channel, Vec<Block>>;

fn channel(record: &EventRecord) -> Option<Channel> {
    if record.dir == EventDir::A2c {
        Channel::parse(&record.msg)
    } else {
        None
    }
}

/// Scan earlier ranges in increasing steps. Only the suffix of an adjacent
/// stream can influence the first block in the requested page.
fn preceding(
    reader: &mut Segment<'_>,
    mask: &SecretMasker,
    blocks: &mut Blocks,
    first: u64,
) -> Result<(), AcpError> {
    let mut want: BTreeSet<_> = blocks
        .iter()
        .filter(|(_, v)| !v[0].reset && v[0].needs(mask).0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut until = first;
    let mut width = 64_u64;
    let limit = mask.context_limit();
    while until > 1 && !want.is_empty() {
        let after = until.saturating_sub(width + 1);
        let mut prefixes: BTreeMap<Channel, (Vec<u8>, bool)> = BTreeMap::new();
        let mut at_start = false;
        reader.stream(after, |mut record| {
            if record.seq >= until {
                return false;
            }
            if record.session_marker().is_some() {
                at_start = true;
            }
            let Some(key) = channel(&record).filter(|k| want.contains(k)) else {
                return true;
            };
            let reset = key.resets(&record.msg);
            let (bytes, closed) = prefixes.entry(key.clone()).or_default();
            if reset {
                bytes.clear();
                *closed = true;
            }
            key.visit(&mut record.msg, |input| {
                let input = &input[input.len().saturating_sub(limit)..];
                let discard = (bytes.len() + input.len()).saturating_sub(limit);
                bytes.drain(..discard);
                bytes.extend_from_slice(input);
                None
            });
            true
        })?;
        for (key, (bytes, closed)) in prefixes {
            let block = &mut blocks.get_mut(&key).unwrap()[0];
            let n = bytes.len().min(limit.saturating_sub(block.start));
            block.prepend(&bytes[bytes.len() - n..]);
            if closed || !block.needs(mask).0 {
                want.remove(&key);
            }
        }
        if at_start {
            break;
        }
        until = after + 1;
        width = width.saturating_mul(2).min(u64::MAX - 1);
    }
    Ok(())
}

fn following(
    reader: &mut Segment<'_>,
    mask: &SecretMasker,
    blocks: &mut Blocks,
    last: u64,
) -> Result<(), AcpError> {
    let mut want: BTreeSet<_> = blocks
        .iter()
        .filter(|(_, v)| v.last().unwrap().needs(mask).1)
        .map(|(k, _)| k.clone())
        .collect();
    if want.is_empty() {
        return Ok(());
    }
    reader.stream(last, |mut record| {
        let Some(key) = channel(&record).filter(|k| want.contains(k)) else {
            return true;
        };
        let block = blocks.get_mut(&key).unwrap().last_mut().unwrap();
        if key.resets(&record.msg) {
            want.remove(&key);
        } else {
            key.visit(&mut record.msg, |input| {
                let available = mask.context_limit() - (block.data.len() - block.end);
                block
                    .data
                    .extend_from_slice(&input[..input.len().min(available)]);
                None
            });
            if !block.needs(mask).1 {
                want.remove(&key);
            }
        }
        !want.is_empty()
    })
}

pub(crate) fn project(
    reader: &mut Segment<'_>,
    mask: &SecretMasker,
    events: &mut [EventRecord],
    more: bool,
) -> Result<(), AcpError> {
    if mask.is_empty() || events.is_empty() {
        return Ok(());
    }
    let mut blocks = Blocks::new();
    for record in events.iter_mut() {
        let Some(key) = channel(record) else {
            continue;
        };
        let stream = blocks.entry(key.clone()).or_default();
        let reset = key.resets(&record.msg);
        if stream.is_empty() || reset {
            stream.push(Block {
                reset,
                ..Default::default()
            });
        }
        let block = stream.last_mut().unwrap();
        key.visit(&mut record.msg, |input| {
            block.append(input);
            None
        });
    }
    if blocks.is_empty() {
        return Ok(());
    }
    preceding(reader, mask, &mut blocks, events[0].seq)?;
    if more {
        following(reader, mask, &mut blocks, events.last().unwrap().seq)?;
    }
    let mut parts = blocks
        .into_iter()
        .map(|(key, runs)| {
            let pieces = runs
                .into_iter()
                .flat_map(|block| mask.masked_parts(&block.data, block.start, &block.sizes))
                .collect::<VecDeque<_>>();
            (key, pieces)
        })
        .collect::<BTreeMap<_, _>>();
    for record in events {
        if let Some(key) = channel(record) {
            let pieces = parts.get_mut(&key).unwrap();
            key.visit(&mut record.msg, |_| pieces.pop_front());
        }
    }
    Ok(())
}
