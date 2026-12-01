//! Write-Ahead Log: una operación por línea, terminada en `\n`.
//!
//! ```text
//! SET <clave> <valor>
//! DEL <clave>
//! INCR <clave>
//! ```
//!
//! La clave no tiene whitespace; el valor es el resto de la línea, sin `\n` ni `\r`.
//! Una última línea sin `\n` es [`RecordError::Truncated`].

use std::error::Error;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Set { key: String, value: String },
    Del { key: String },
    Incr { key: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    Truncated,
    InvalidUtf8,
    EmptyLine,
    UnknownOp(String),
    MissingArgument,
    InvalidKey,
    InvalidValue,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordError::Truncated => write!(f, "última línea incompleta (falta '\\n')"),
            RecordError::InvalidUtf8 => write!(f, "la línea no es UTF-8 válido"),
            RecordError::EmptyLine => write!(f, "línea vacía"),
            RecordError::UnknownOp(tag) => write!(f, "operación desconocida '{tag}'"),
            RecordError::MissingArgument => write!(f, "faltan argumentos"),
            RecordError::InvalidKey => write!(f, "clave vacía o con whitespace"),
            RecordError::InvalidValue => write!(f, "valor con '\\n' o '\\r'"),
        }
    }
}

impl Error for RecordError {}

#[derive(Debug)]
pub enum WalError {
    Io(io::Error),
    /// La operación no se puede representar; no se escribió nada.
    InvalidOp(RecordError),
    /// Registro inválido en `line` (desde 1).
    Corrupt {
        line: usize,
        kind: RecordError,
    },
}

impl fmt::Display for WalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WalError::Io(err) => write!(f, "error de E/S en el WAL: {err}"),
            WalError::InvalidOp(kind) => {
                write!(f, "operación no representable en el WAL: {kind}")
            }
            WalError::Corrupt { line, kind } => {
                write!(f, "WAL corrupto en la línea {line}: {kind}")
            }
        }
    }
}

impl Error for WalError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            WalError::Io(err) => Some(err),
            WalError::InvalidOp(kind) | WalError::Corrupt { kind, .. } => Some(kind),
        }
    }
}

impl From<io::Error> for WalError {
    fn from(err: io::Error) -> Self {
        WalError::Io(err)
    }
}

#[derive(Debug)]
pub struct Wal {
    file: File,
    path: PathBuf,
}

impl Wal {
    /// Abre el WAL en `path`, creándolo si no existe.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, WalError> {
        let path = path.as_ref().to_path_buf();
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self { file, path })
    }

    /// Opens a WAL for startup recovery, discarding only an unterminated final record.
    /// Complete but invalid records are still reported by `read_all`.
    pub fn open_recovering(path: impl AsRef<Path>) -> Result<(Self, bool), WalError> {
        let path = path.as_ref().to_path_buf();
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        let mut contents = Vec::new();
        file.read_to_end(&mut contents)?;

        let discarded_tail = !contents.is_empty() && !contents.ends_with(b"\n");
        if discarded_tail {
            let valid_len = contents
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |index| index + 1);
            file.set_len(valid_len as u64)?;
            file.sync_data()?;
        }
        drop(file);

        Ok((Self::open(path)?, discarded_tail))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Anexa `op` y hace `sync_data` antes de devolver `Ok`.
    pub fn append(&mut self, op: &Op) -> Result<(), WalError> {
        let line = encode(op).map_err(WalError::InvalidOp)?;
        self.file.write_all(line.as_bytes())?;
        self.file.sync_data()?;
        Ok(())
    }

    /// Devuelve las operaciones en orden; falla en el primer registro inválido.
    pub fn read_all(&self) -> Result<Vec<Op>, WalError> {
        let mut reader = BufReader::new(File::open(&self.path)?);
        let mut ops = Vec::new();
        let mut buf = Vec::new();
        let mut line = 0;
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 {
                return Ok(ops);
            }
            line += 1;
            let op = parse_record(&buf).map_err(|kind| WalError::Corrupt { line, kind })?;
            ops.push(op);
        }
    }
}

fn encode(op: &Op) -> Result<String, RecordError> {
    match op {
        Op::Set { key, value } => {
            validate_key(key)?;
            validate_value(value)?;
            Ok(format!("SET {key} {value}\n"))
        }
        Op::Del { key } => {
            validate_key(key)?;
            Ok(format!("DEL {key}\n"))
        }
        Op::Incr { key } => {
            validate_key(key)?;
            Ok(format!("INCR {key}\n"))
        }
    }
}

fn parse_record(bytes: &[u8]) -> Result<Op, RecordError> {
    let bytes = bytes.strip_suffix(b"\n").ok_or(RecordError::Truncated)?;
    let line = std::str::from_utf8(bytes).map_err(|_| RecordError::InvalidUtf8)?;
    decode(line)
}

fn decode(line: &str) -> Result<Op, RecordError> {
    if line.is_empty() {
        return Err(RecordError::EmptyLine);
    }
    let (tag, args) = match line.split_once(' ') {
        Some((tag, args)) => (tag, Some(args)),
        None => (line, None),
    };
    match tag {
        "SET" => {
            let (key, value) = args
                .and_then(|args| args.split_once(' '))
                .ok_or(RecordError::MissingArgument)?;
            validate_key(key)?;
            validate_value(value)?;
            Ok(Op::Set {
                key: key.to_string(),
                value: value.to_string(),
            })
        }
        "DEL" => Ok(Op::Del {
            key: parse_key(args)?,
        }),
        "INCR" => Ok(Op::Incr {
            key: parse_key(args)?,
        }),
        other => Err(RecordError::UnknownOp(other.to_string())),
    }
}

fn parse_key(args: Option<&str>) -> Result<String, RecordError> {
    let key = args.ok_or(RecordError::MissingArgument)?;
    validate_key(key)?;
    Ok(key.to_string())
}

fn validate_key(key: &str) -> Result<(), RecordError> {
    if key.is_empty() || key.contains(char::is_whitespace) {
        return Err(RecordError::InvalidKey);
    }
    Ok(())
}

fn validate_value(value: &str) -> Result<(), RecordError> {
    if value.contains(['\n', '\r']) {
        return Err(RecordError::InvalidValue);
    }
    Ok(())
}
