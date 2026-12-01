use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferrum_kv::storage::Db;

struct TempWal(PathBuf);

impl TempWal {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!(
            "ferrum_persistence_{}_{}.wal",
            std::process::id(),
            id
        )))
    }
}

impl Drop for TempWal {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn replays_set_incr_and_del_after_reopening() {
    let path = TempWal::new();
    {
        let (db, discarded_tail) = Db::open(&path.0).unwrap();
        assert!(!discarded_tail);
        db.set("saludo", "hola con espacios").unwrap();
        db.set("contador", "4").unwrap();
        assert_eq!(db.incr("contador").unwrap(), 5);
        db.set("temporal", "borrar").unwrap();
        assert!(db.del("temporal").unwrap());
    }

    let (db, discarded_tail) = Db::open(&path.0).unwrap();
    assert!(!discarded_tail);
    assert_eq!(
        db.get("saludo").unwrap().as_deref(),
        Some("hola con espacios")
    );
    assert_eq!(db.get("contador").unwrap().as_deref(), Some("5"));
    assert_eq!(db.get("temporal").unwrap(), None);
    assert_eq!(db.len().unwrap(), 2);
}

#[test]
fn replays_concurrent_increments_in_the_order_written() {
    let path = TempWal::new();
    let (db, _) = Db::open(&path.0).unwrap();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let db = db.clone();
            std::thread::spawn(move || {
                for _ in 0..5 {
                    db.incr("contador").unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    drop(db);

    let (recovered, _) = Db::open(&path.0).unwrap();
    assert_eq!(recovered.get("contador").unwrap().as_deref(), Some("20"));
}

#[test]
fn discards_an_incomplete_tail_but_keeps_prior_data() {
    let path = TempWal::new();
    std::fs::write(&path.0, b"SET a 1\nSET b partial").unwrap();

    let (db, discarded_tail) = Db::open(&path.0).unwrap();
    assert!(discarded_tail);
    assert_eq!(db.get("a").unwrap().as_deref(), Some("1"));
    assert_eq!(db.get("b").unwrap(), None);
    db.set("b", "2").unwrap();
    drop(db);

    let (recovered, _) = Db::open(&path.0).unwrap();
    assert_eq!(recovered.get("b").unwrap().as_deref(), Some("2"));
}

#[test]
fn complete_corruption_fails_startup_instead_of_being_ignored() {
    let path = TempWal::new();
    std::fs::write(&path.0, b"SET a 1\nUNKNOWN op\n").unwrap();

    let error = match Db::open(&path.0) {
        Ok(_) => panic!("se esperaba rechazar un WAL corrupto"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("WAL corrupto en la línea 2"));
}

#[test]
fn invalid_increment_does_not_add_a_wal_record() {
    let path = TempWal::new();
    let (db, _) = Db::open(&path.0).unwrap();
    db.set("contador", "texto").unwrap();
    let before = std::fs::metadata(&path.0).unwrap().len();

    assert_eq!(
        db.incr("contador").unwrap_err().to_string(),
        "value is not an integer or out of range"
    );
    assert_eq!(std::fs::metadata(&path.0).unwrap().len(), before);
    assert_eq!(db.get("contador").unwrap().as_deref(), Some("texto"));
}

#[tokio::test]
async fn server_uses_recovered_database_and_stops_idle_clients() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;

    async fn start(
        db: Db,
    ) -> (
        std::net::SocketAddr,
        oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(ferrum_kv::server::run_with_db(listener, db, async move {
            let _ = stopped.await;
        }));
        (address, stop, task)
    }

    async fn send(client: &mut BufReader<TcpStream>, command: &str) -> String {
        client
            .get_mut()
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        client.read_line(&mut response).await.unwrap();
        response.trim_end_matches(['\r', '\n']).to_string()
    }

    let path = TempWal::new();
    let (db, _) = Db::open(&path.0).unwrap();
    let (address, stop, server) = start(db).await;
    let mut client = BufReader::new(TcpStream::connect(address).await.unwrap());
    assert_eq!(send(&mut client, "SET greeting hola").await, "+OK");
    assert_eq!(send(&mut client, "INCR visits").await, ":1");
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap();

    let (db, _) = Db::open(&path.0).unwrap();
    let (address, stop, server) = start(db).await;
    let mut client = BufReader::new(TcpStream::connect(address).await.unwrap());
    assert_eq!(send(&mut client, "GET greeting").await, "+hola");
    assert_eq!(send(&mut client, "GET visits").await, "+1");
    stop.send(()).unwrap();
    server.await.unwrap();
}
