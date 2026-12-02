use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::network::Connection;
use crate::protocol::{Command, ParseError};
use crate::storage::Db;
use crate::MAX_CONNECTIONS;

/// Starts an in-memory server. Persistent applications should use `run_with_db`.
pub async fn run(listener: TcpListener, shutdown: impl Future) {
    run_with_db(listener, Db::new(), shutdown).await;
}

/// Runs the server with a database that has already completed startup recovery.
pub async fn run_with_db(listener: TcpListener, db: Db, shutdown: impl Future) {
    let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut clients = JoinSet::new();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                report_client_result(result);
            }
            permit = limit.clone().acquire_owned() => {
                let Ok(permit) = permit else { break };
                let accepted = tokio::select! {
                    _ = &mut shutdown => {
                        drop(permit);
                        break;
                    }
                    Some(result) = clients.join_next(), if !clients.is_empty() => {
                        report_client_result(result);
                        drop(permit);
                        continue;
                    }
                    accepted = listener.accept() => accepted,
                };

                let (socket, addr) = match accepted {
                    Ok(pair) => pair,
                    Err(error) => {
                        eprintln!("Error al aceptar conexión: {error}");
                        drop(permit);
                        continue;
                    }
                };

                let db = db.clone();
                let shutdown = shutdown_rx.clone();
                clients.spawn(async move {
                    println!("[+] Cliente conectado: {addr}");
                    if let Err(error) = handle_client(socket, addr, db, shutdown).await {
                        eprintln!("[!] Error con {addr}: {error}");
                    }
                    println!("[-] Cliente desconectado: {addr}");
                    drop(permit);
                });
            }
        }
    }

    shutdown_tx.send_replace(true);
    while let Some(result) = clients.join_next().await {
        report_client_result(result);
    }
    println!("Servidor detenido.");
}

fn report_client_result(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        eprintln!("Error en tarea de cliente: {error}");
    }
}

async fn handle_client(
    socket: TcpStream,
    _addr: SocketAddr,
    db: Db,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut conn = Connection::new(socket);

    loop {
        let line = tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return Ok(());
                }
                continue;
            }
            line = conn.read_line() => line?,
        };
        let Some(line) = line else { return Ok(()) };

        let command = match Command::parse(line) {
            Ok(command) => command,
            Err(ParseError::EmptyCommand) => continue,
            Err(error) => {
                conn.write_line(&format!("-ERR {error}")).await?;
                continue;
            }
        };

        let response = match command {
            Command::Help => concat!(
                "+FerrumKV - Comandos disponibles\r\n",
                "  PING [mensaje]       Comprueba la conexión o responde el mensaje\r\n",
                "  DBSIZE               Cuenta las claves almacenadas\r\n",
                "  KEYS                 Lista las claves almacenadas\r\n",
                "  SET <clave> <valor>  Guarda un valor; puede contener espacios\r\n",
                "  GET <clave>          Consulta el valor de una clave\r\n",
                "  DEL <clave>          Elimina una clave\r\n",
                "  INCR <clave>         Incrementa un entero\r\n",
                "  QUIT                 Cierra esta conexión\r\n",
                "  HELP                 Muestra esta ayuda\r\n",
                "+END"
            )
            .to_string(),
            Command::Keys => {
                let db = db.clone();
                match run_blocking(move || db.keys()).await? {
                    Ok(keys) => {
                        let mut output =
                            format!("+FerrumKV - Claves disponibles ({})\r\n", keys.len());
                        if keys.is_empty() {
                            output.push_str("  (sin claves)\r\n");
                        } else {
                            for key in keys {
                                output.push_str("  ");
                                output.push_str(&key);
                                output.push_str("\r\n");
                            }
                        }
                        output.push_str("+END");
                        output
                    }
                    Err(error) => format!("-ERR {error}"),
                }
            }
            Command::Ping(None) => "+PONG".to_string(),
            Command::Ping(Some(message)) => message,
            Command::DbSize => {
                let db = db.clone();
                match run_blocking(move || db.len()).await? {
                    Ok(size) => format!(":{size}"),
                    Err(error) => format!("-ERR {error}"),
                }
            }
            Command::Quit => {
                conn.write_line("+OK").await?;
                return Ok(());
            }
            Command::Set { key, value } => {
                let db = db.clone();
                match run_blocking(move || db.set(&key, &value)).await? {
                    Ok(()) => "+OK".to_string(),
                    Err(error) => format!("-ERR {error}"),
                }
            }
            Command::Get(key) => {
                let db = db.clone();
                let value = run_blocking(move || db.get(&key)).await?;
                match value {
                    Ok(Some(value)) => format!("+{value}"),
                    Ok(None) => "$-1".to_string(),
                    Err(error) => format!("-ERR {error}"),
                }
            }
            Command::Del(key) => {
                let db = db.clone();
                match run_blocking(move || db.del(&key)).await? {
                    Ok(deleted) => format!(":{}", u8::from(deleted)),
                    Err(error) => format!("-ERR {error}"),
                }
            }
            Command::Incr(key) => {
                let db = db.clone();
                match run_blocking(move || db.incr(&key)).await? {
                    Ok(value) => format!(":{value}"),
                    Err(error) => format!("-ERR {error}"),
                }
            }
        };

        conn.write_line(&response).await?;
    }
}

async fn run_blocking<T, F>(operation: F) -> io::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(io::Error::other)
}
