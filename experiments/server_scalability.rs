use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

use ferrum_kv::{server, storage::Db};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const CLIENT_COUNTS: [usize; 4] = [1, 4, 8, 16];
const GET_OPERATIONS: usize = 1_600;
const INCR_OPERATIONS: usize = 160;
const REPETITIONS: usize = 3;

#[derive(Clone, Copy)]
struct Workload {
    name: &'static str,
    command: &'static str,
    total_operations: usize,
    expected_prefix: &'static str,
}

#[derive(Clone, Copy)]
struct Sample {
    throughput: f64,
    p50_micros: f64,
    p95_micros: f64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let output_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "experiments/results/server-scalability.csv".to_string());
    let wal_path = temporary_wal_path();
    let (db, recovered_tail) = Db::open(&wal_path)?;
    if recovered_tail {
        eprintln!("Se descartó una cola incompleta del WAL temporal.");
    }
    db.set("probe", "ready")?;
    db.set("counter", "0")?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server_task = tokio::spawn(server::run_with_db(listener, db, async move {
        let _ = stopped.await;
    }));

    let workloads = [
        Workload {
            name: "GET_TCP",
            command: "GET probe",
            total_operations: GET_OPERATIONS,
            expected_prefix: "+ready",
        },
        Workload {
            name: "INCR_TCP_WAL",
            command: "INCR counter",
            total_operations: INCR_OPERATIONS,
            expected_prefix: ":",
        },
    ];
    let mut rows = String::from(
        "workload,clients,operations,median_total_ms,operations_per_second,p50_micros,p95_micros\n",
    );

    for workload in workloads {
        for clients in CLIENT_COUNTS {
            // Calienta el runtime y la conexión; esta medición se descarta.
            let _ = run_case(address, clients, workload).await?;
            let samples = run_samples(address, clients, workload).await?;
            let summary = median_sample(&samples);
            let total_ms = workload.total_operations as f64 / summary.throughput * 1_000.0;
            rows.push_str(&format!(
                "{},{},{},{total_ms:.3},{:.0},{:.2},{:.2}\n",
                workload.name,
                clients,
                workload.total_operations,
                summary.throughput,
                summary.p50_micros,
                summary.p95_micros,
            ));
            println!(
                "{} clientes={clients}: {:.0} ops/s, p50 {:.2} µs, p95 {:.2} µs",
                workload.name, summary.throughput, summary.p50_micros, summary.p95_micros
            );
        }
    }

    stop.send(())
        .map_err(|_| io::Error::other("el servidor ya terminó"))?;
    server_task.await.map_err(io::Error::other)?;

    let output_path = PathBuf::from(output_path);
    if let Some(parent) = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&output_path, rows)?;
    let _ = std::fs::remove_file(wal_path);
    println!("CSV guardado en {}", output_path.display());
    Ok(())
}

async fn run_samples(
    address: std::net::SocketAddr,
    clients: usize,
    workload: Workload,
) -> io::Result<Vec<Sample>> {
    let mut samples = Vec::with_capacity(REPETITIONS);
    for _ in 0..REPETITIONS {
        samples.push(run_case(address, clients, workload).await?);
    }
    Ok(samples)
}

async fn run_case(
    address: std::net::SocketAddr,
    clients: usize,
    workload: Workload,
) -> io::Result<Sample> {
    let operations_per_client = workload.total_operations / clients;
    let started = Instant::now();
    let mut tasks = Vec::with_capacity(clients);

    for _ in 0..clients {
        tasks.push(tokio::spawn(run_client(
            address,
            workload.command,
            workload.expected_prefix,
            operations_per_client,
        )));
    }

    let mut latencies = Vec::with_capacity(workload.total_operations);
    for task in tasks {
        latencies.extend(task.await.map_err(io::Error::other)??);
    }
    let elapsed = started.elapsed();
    latencies.sort_by(f64::total_cmp);

    Ok(Sample {
        throughput: workload.total_operations as f64 / elapsed.as_secs_f64(),
        p50_micros: percentile(&latencies, 0.50),
        p95_micros: percentile(&latencies, 0.95),
    })
}

async fn run_client(
    address: std::net::SocketAddr,
    command: &'static str,
    expected_prefix: &'static str,
    operations: usize,
) -> io::Result<Vec<f64>> {
    let stream = TcpStream::connect(address).await?;
    let mut client = BufReader::new(stream);
    let mut latencies = Vec::with_capacity(operations);

    for _ in 0..operations {
        let started = Instant::now();
        client
            .get_mut()
            .write_all(format!("{command}\r\n").as_bytes())
            .await?;
        let mut response = String::new();
        if client.read_line(&mut response).await? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "el servidor cerró la conexión antes de responder",
            ));
        }
        let response = response.trim_end_matches(['\r', '\n']);
        if !response.starts_with(expected_prefix) {
            return Err(io::Error::other(format!(
                "respuesta inesperada para {command}: {response}"
            )));
        }
        latencies.push(started.elapsed().as_secs_f64() * 1_000_000.0);
    }
    Ok(latencies)
}

fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    let index = ((sorted.len() as f64 * quantile).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len().saturating_sub(1));
    sorted[index]
}

fn median_sample(samples: &[Sample]) -> Sample {
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    Sample {
        throughput: median(samples.iter().map(|sample| sample.throughput).collect()),
        p50_micros: median(samples.iter().map(|sample| sample.p50_micros).collect()),
        p95_micros: median(samples.iter().map(|sample| sample.p95_micros).collect()),
    }
}

fn temporary_wal_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "ferrum_server_scalability_{}.wal",
        std::process::id()
    ))
}
