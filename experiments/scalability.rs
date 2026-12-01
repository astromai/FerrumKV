use std::hint::black_box;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use ferrum_kv::storage::Db;

const WORKERS: [usize; 5] = [1, 2, 4, 8, 16];
const OPERATIONS: usize = 80_000;
const REPETITIONS: usize = 3;

#[derive(Clone, Copy)]
enum KeyPattern {
    Shared,
    Independent,
}

impl KeyPattern {
    fn label(self) -> &'static str {
        match self {
            Self::Shared => "misma_clave",
            Self::Independent => "claves_independientes",
        }
    }
}

fn run_case(workers: usize, pattern: KeyPattern) -> Duration {
    let db = Db::new();
    let barrier = Arc::new(Barrier::new(workers + 1));
    let operations_per_worker = OPERATIONS / workers;
    let mut tasks = Vec::with_capacity(workers);

    for worker in 0..workers {
        let db = db.clone();
        let barrier = Arc::clone(&barrier);
        let key = match pattern {
            KeyPattern::Shared => "contador-compartido".to_string(),
            KeyPattern::Independent => format!("contador-{worker}"),
        };
        tasks.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..operations_per_worker {
                black_box(db.incr(&key).expect("incremento válido"));
            }
        }));
    }

    let started = Instant::now();
    barrier.wait();
    for task in tasks {
        task.join().expect("worker terminó correctamente");
    }
    let elapsed = started.elapsed();

    let result = match pattern {
        KeyPattern::Shared => db
            .get("contador-compartido")
            .unwrap()
            .unwrap()
            .parse::<usize>()
            .unwrap(),
        KeyPattern::Independent => (0..workers)
            .map(|worker| {
                db.get(&format!("contador-{worker}"))
                    .unwrap()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .sum(),
    };
    assert_eq!(result, OPERATIONS);
    elapsed
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn main() {
    println!("patron,trabajadores,operaciones,mediana_ms,operaciones_por_segundo,aceleracion");
    let mut csv = String::from(
        "patron,trabajadores,operaciones,mediana_ms,operaciones_por_segundo,aceleracion\n",
    );
    for pattern in [KeyPattern::Shared, KeyPattern::Independent] {
        let mut baseline = None;
        for workers in WORKERS {
            // Calienta el código fuera de las mediciones reportadas.
            black_box(run_case(workers, pattern));
            let elapsed = median(
                (0..REPETITIONS)
                    .map(|_| run_case(workers, pattern))
                    .collect(),
            );
            let operations_per_second = OPERATIONS as f64 / elapsed.as_secs_f64();
            let first_rate = *baseline.get_or_insert(operations_per_second);
            let speedup = operations_per_second / first_rate;
            let median_ms = elapsed.as_secs_f64() * 1_000.0;
            let speedup_label = format!("{speedup:.2}x");
            println!(
                "{},{workers},{OPERATIONS},{median_ms:.2},{operations_per_second:.0},{speedup_label}",
                pattern.label(),
            );
            csv.push_str(&format!(
                "{},{workers},{OPERATIONS},{median_ms:.2},{operations_per_second:.0},{speedup:.2}\n",
                pattern.label(),
            ));
        }
    }
    let output_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "experiments/results/mutex-scalability.csv".to_string());
    let output_path = std::path::Path::new(&output_path);
    if let Some(parent) = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).expect("crear carpeta de resultados");
    }
    std::fs::write(output_path, csv).expect("guardar CSV del experimento");
    println!("CSV guardado en {}", output_path.display());
}
