//! Servidor Key-Value inspirado en Redis.
//!
//! Módulos principales:
//! - `server`: acepta conexiones TCP y gestiona una tarea por conexión.
//! - `network`: lee y escribe líneas de protocolo sobre los sockets.
//! - `protocol`: convierte líneas en comandos tipados.
//! - `storage`: mantiene el estado compartido y registra cambios en el WAL.

pub mod network;
pub mod protocol;
pub mod server;
pub mod storage;

/// Puerto por defecto (el mismo que usa Redis).
pub const DEFAULT_PORT: u16 = 6379;

/// Máximo de clientes simultáneos aceptados por esta instancia.
pub const MAX_CONNECTIONS: usize = 1000;
