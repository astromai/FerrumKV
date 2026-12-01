"""Genera gráficas PNG a partir de los CSV de los experimentos."""

import csv
from pathlib import Path

import matplotlib.pyplot as plt


ROOT = Path(__file__).parent
RESULTS = ROOT / "results"


def read_csv(path):
    with path.open(newline="", encoding="utf-8") as file:
        return list(csv.DictReader(file))


def plot_mutex():
    rows = read_csv(RESULTS / "mutex-scalability.csv")
    workers = sorted({int(row["trabajadores"]) for row in rows})
    colors = {"misma_clave": "#b42318", "claves_independientes": "#175cd3"}
    labels = {
        "misma_clave": "Todos actualizan la misma clave",
        "claves_independientes": "Cada hilo usa una clave distinta",
    }

    fig, axes = plt.subplots(1, 2, figsize=(12, 4.8), constrained_layout=True)
    for pattern in colors:
        selected = sorted(
            (row for row in rows if row["patron"] == pattern),
            key=lambda row: int(row["trabajadores"]),
        )
        rates = [int(row["operaciones_por_segundo"]) / 1_000_000 for row in selected]
        speedups = [float(row["aceleracion"]) for row in selected]
        axes[0].plot(workers, rates, marker="o", linewidth=2.5, color=colors[pattern], label=labels[pattern])
        axes[1].plot(workers, speedups, marker="o", linewidth=2.5, color=colors[pattern], label=labels[pattern])

    axes[0].set_title("Throughput de INCR en memoria")
    axes[0].set_ylabel("Millones de operaciones por segundo")
    axes[1].set_title("Aceleración respecto de 1 hilo")
    axes[1].set_ylabel("Aceleración (×)")
    for axis in axes:
        axis.set_xlabel("Número de hilos")
        axis.set_xticks(workers)
        axis.grid(True, alpha=0.25)
        axis.spines[["top", "right"]].set_visible(False)
    axes[1].axhline(1, color="#667085", linestyle="--", linewidth=1)
    axes[0].legend(frameon=False, loc="best")

    fig.suptitle("FerrumKV: el mutex global serializa las operaciones", fontsize=14, fontweight="bold")
    fig.text(
        0.5,
        -0.015,
        "80.000 incrementos por caso · mediana de 3 repeticiones tras calentamiento · Db en memoria (sin TCP ni WAL)",
        ha="center",
        fontsize=9,
        color="#475467",
    )
    fig.savefig(RESULTS / "mutex-scalability.png", dpi=180, bbox_inches="tight")
    plt.close(fig)


def plot_server():
    path = RESULTS / "server-scalability.csv"
    if not path.exists():
        return
    rows = read_csv(path)
    workloads = ["GET_TCP", "INCR_TCP_WAL"]
    fig, axes = plt.subplots(2, 2, figsize=(11, 8), constrained_layout=True)
    for row_index, workload in enumerate(workloads):
        selected = sorted(
            (row for row in rows if row["workload"] == workload),
            key=lambda row: int(row["clients"]),
        )
        clients = [int(row["clients"]) for row in selected]
        rates = [int(row["operations_per_second"]) for row in selected]
        p95 = [float(row["p95_micros"]) / 1_000 for row in selected]
        axes[row_index, 0].plot(clients, rates, marker="o", linewidth=2.5, color="#175cd3")
        axes[row_index, 1].plot(clients, p95, marker="o", linewidth=2.5, color="#b42318")
        axes[row_index, 0].set_title(f"{workload}: throughput")
        axes[row_index, 0].set_ylabel("Operaciones por segundo")
        axes[row_index, 1].set_title(f"{workload}: latencia p95")
        axes[row_index, 1].set_ylabel("Milisegundos")
        for axis in axes[row_index]:
            axis.set_xlabel("Clientes concurrentes")
            axis.set_xticks(clients)
            axis.grid(True, alpha=0.25)
            axis.spines[["top", "right"]].set_visible(False)
    fig.suptitle("FerrumKV: escalabilidad TCP y persistencia", fontsize=14, fontweight="bold")
    fig.savefig(RESULTS / "server-scalability.png", dpi=180, bbox_inches="tight")
    plt.close(fig)


if __name__ == "__main__":
    RESULTS.mkdir(parents=True, exist_ok=True)
    plot_mutex()
    plot_server()
    print(f"Gráficas guardadas en {RESULTS}")
