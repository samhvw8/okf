//! `okf guide [topic]`: the operating guide for OKF work, embedded from skills/okf/guide.md.
//! With no topic it prints the whole guide; with one it prints the part under that heading.

use crate::spec::{section_of, topics_of};
use anyhow::{Result, bail};

const GUIDE: &str = include_str!("../skills/okf/guide.md");

pub fn run(topic: Option<&str>, out: &mut Vec<u8>) -> Result<()> {
    match topic {
        None => out.extend_from_slice(GUIDE.as_bytes()),
        Some(t) => match section_of(GUIDE, t) {
            Some(part) => out.extend_from_slice(part.as_bytes()),
            None => bail!("okf guide: no topic \"{t}\". Topics: {}", topics_of(GUIDE).join(", ")),
        },
    }
    Ok(())
}
