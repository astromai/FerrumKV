use std::error::Error;
use std::io;

use ferrum_kv::{server, storage::Db, DEFAULT_PORT};
use tokio::net::TcpListener;

const DEFAULT_WAL_PATH: &str = "ferrumkv.wal";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let port = match args.next() {
        Some(value) => value.parse::<u16>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("puerto inválido: {value}; debe ser un número entre 0 y 65535"),
            )
        })?,
        None => DEFAULT_PORT,
    };
    let wal_path = args.next().unwrap_or_else(|| DEFAULT_WAL_PATH.to_string());
    if args.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "uso: ferrum_kv [puerto] [ruta_wal]",
        )
        .into());
    }

    let (db, discarded_tail) = Db::open(&wal_path)?;
    if discarded_tail {
        eprintln!("Se descartó el último registro incompleto del WAL: {wal_path}");
    }

    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    println!(
        "Servidor escuchando en 127.0.0.1:{}",
        listener.local_addr()?.port()
    );
    println!("WAL: {wal_path}");

    server::run_with_db(listener, db, async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            eprintln!("No se pudo recibir Ctrl+C: {error}");
        }
    })
    .await;
    Ok(())
}
