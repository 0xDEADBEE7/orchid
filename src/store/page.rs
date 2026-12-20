use super::{Index, Store};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs::File, io, os::unix::fs::FileExt};

#[derive(Deserialize, Serialize)]
pub struct SessionRow {
    pub id: String,
    pub label: Option<String>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub status: crate::Status,
}

#[derive(Serialize)]
pub struct SessionPage {
    pub sessions: Vec<SessionRow>,
    pub cursor: Option<String>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid or expired cursor; restart list",
    )
}

fn offsets(index: &Index, cursor: Option<&str>) -> io::Result<(u64, u64)> {
    let len = index.activity.metadata()?.len();
    let Some(cursor) = cursor else {
        return Ok((len, len));
    };
    let (generation, offsets) = cursor.split_once(':').ok_or_else(invalid)?;
    let (end, pos) = offsets.split_once(':').ok_or_else(invalid)?;
    let end = end.parse().map_err(|_| invalid())?;
    let pos = pos.parse().map_err(|_| invalid())?;
    if generation != index.generation || end > len || pos > end || pos == 0 {
        return Err(invalid());
    }
    for offset in [end, pos] {
        let mut byte = [0];
        index.activity.read_exact_at(&mut byte, offset - 1)?;
        if byte != [b'\n'] {
            return Err(invalid());
        }
    }
    Ok((end, pos))
}

struct ReverseLines<'a> {
    file: &'a File,
    start: u64,
    buffer: Vec<u8>,
}

impl ReverseLines<'_> {
    fn previous(&mut self) -> io::Result<Option<(u64, String)>> {
        loop {
            let line = self.buffer.strip_suffix(b"\n").unwrap_or(&self.buffer);
            let boundary = line.iter().rposition(|&c| c == b'\n');
            if boundary.is_some() || self.start == 0 {
                if self.buffer.is_empty() {
                    return Ok(None);
                }
                let pos = boundary.map_or(0, |i| i + 1);
                let id = std::str::from_utf8(&line[pos..])
                    .map_err(io::Error::other)?
                    .to_owned();
                self.buffer.truncate(pos);
                return Ok(Some((self.start + pos as u64, id)));
            }
            let len = self.start.min(32768) as usize;
            self.start -= len as u64;
            let mut block = vec![0; len];
            self.file.read_exact_at(&mut block, self.start)?;
            block.append(&mut self.buffer);
            self.buffer = block;
        }
    }
}

impl Store {
    pub fn recent(&self, limit: usize, cursor: Option<&str>) -> io::Result<SessionPage> {
        let index = Index::acquire(self)?;
        let (end, resume) = offsets(&index, cursor)?;
        drop(index.lock);
        let mut lines = ReverseLines {
            file: &index.activity,
            start: end,
            buffer: Vec::new(),
        };
        let mut seen = HashSet::new();
        let mut sessions = Vec::new();
        let mut cursor = None;
        while let Some((pos, id)) = lines.previous()? {
            // Replay prior pages for deduplication without opening their metadata.
            if !seen.insert(id.clone()) || pos >= resume {
                continue;
            }
            if id.is_empty() || id.contains('/') || matches!(id.as_str(), "." | "..") {
                continue;
            }
            let bytes = match std::fs::read(self.path(&id).join("metadata.json")) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let summary: SessionRow = serde_json::from_slice(&bytes)?;
            if summary.id != id {
                continue;
            }
            sessions.push(summary);
            if sessions.len() == limit {
                if pos > 0 {
                    cursor = Some(format!("{}:{end}:{pos}", index.generation));
                }
                break;
            }
        }
        Ok(SessionPage { sessions, cursor })
    }
}
