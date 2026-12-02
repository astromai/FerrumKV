# FerrumKV

FerrumKV es un servidor Key-Value de propósito educativo, escrito en Rust. Acepta varios clientes TCP, ejecuta comandos de texto línea por línea y conserva las modificaciones en un Write-Ahead Log (WAL) local.

## Arquitectura

```mermaid
flowchart TD
    Main["main: argumentos, WAL y listener"] --> Server["server: aceptación y tareas por conexión"]
    Server --> Connection["network::Connection: lectura y escritura TCP"]
    Server --> Protocol["protocol::Command: análisis del comando"]
    Server --> Db["storage::Db: estado compartido"]
    Db --> Wal["storage::Wal: persistencia y recuperación"]
```

`main` recupera el estado desde el WAL antes de aceptar clientes. `server` crea una tarea asíncrona por conexión; cada tarea procesa los comandos de ese cliente en orden y usa el parser común antes de acceder a la base.

## Requisitos y ejecución

- Rust 1.74 o superior
- Cargo

Iniciar en el puerto predeterminado (`6379`) y usar `ferrumkv.wal` en el directorio actual:

```bash
cargo run
```

Indicar un puerto y una ruta WAL opcional:

```bash
cargo run -- 7000 ./data/ferrumkv.wal
```

La carpeta indicada para el WAL debe existir. Al reiniciar, el servidor vuelve a aplicar los registros del archivo. Presiona `Ctrl+C` para detenerlo.

Conectarse desde otra terminal:

```bash
nc 127.0.0.1 6379
```

Cliente interactivo multiplataforma (Windows, macOS y Linux):

```powershell
cargo run --bin ferrum-client -- 127.0.0.1 7000
```

El cliente permite editar la línea con las teclas habituales del terminal. `CLEAR` o `CLS` limpia la pantalla localmente; `HELP` consulta la ayuda del servidor.

## Comandos

El protocolo es texto plano, con un comando por línea y terminadores LF o CRLF. Si el cliente cierra su lado de escritura, también se procesa la última línea aunque no tenga terminador. `HELP` y `KEYS` devuelven listas en varias líneas que terminan con `+END`. Las respuestas usan prefijos simples inspirados en Redis; FerrumKV no implementa RESP ni es compatible con el protocolo completo de Redis.

| Comando | Descripción | Respuesta habitual |
|---|---|---|
| `HELP` | Muestra los comandos disponibles | Lista de comandos |
| `PING` | Comprueba la conexión | `+PONG` |
| `PING mensaje` | Devuelve el mensaje | `mensaje` |
| `DBSIZE` | Cuenta las claves | `:N` |
| `KEYS` | Lista las claves en orden alfabético | Lista en varias líneas, termina con `+END` |
| `SET clave valor` | Crea o reemplaza una clave | `+OK` |
| `GET clave` | Lee una clave | `+valor` o `$-1` si no existe |
| `DEL clave` | Elimina una clave | `:1` si existía; `:0` si no |
| `INCR clave` | Incrementa un entero con signo de 64 bits; una clave nueva parte en 1 | `:nuevo_valor` |
| `QUIT` | Cierra la conexión | `+OK` |

Los argumentos inválidos, comandos desconocidos, errores de almacenamiento y valores no incrementables responden con `-ERR ...`. `SET` conserva los espacios internos del valor; las claves no pueden contener espacios. El tamaño máximo de una línea es 16 KiB.

## Validación y experimentos

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo run --release --example scalability
cargo run --release --example scalability -- experiments/results/mutex-scalability.csv
cargo run --release --example server_scalability
py -3 experiments/plot_results.py
```

`scalability` compara incrementos sobre una clave compartida y sobre claves independientes para observar el efecto del mutex global. `server_scalability` mide el servidor completo con clientes TCP concurrentes: lecturas `GET` y escrituras `INCR` que esperan la sincronización del WAL. Ambos experimentos guardan CSV en `experiments/results/`; el script de Python genera la gráfica del benchmark del mutex y, cuando existe el CSV TCP, también la de throughput y latencia.

El CSV y la gráfica de referencia del mutex ya están incluidos. Ejecuta el experimento TCP en el equipo donde corra el servidor; este runner puede denegar conexiones de loopback. 

## Estructura

```text
src/
  main.rs                # Configuración, recuperación e inicio
  server.rs              # Servidor TCP y tareas de clientes
  network/connection.rs  # Lectura limitada y escritura de líneas
  protocol/command.rs    # Parser tipado del protocolo
  storage/db.rs          # Estado compartido y operaciones
  storage/wal.rs         # Registro durable y lectura del WAL
tests/                   # Pruebas de integración
experiments/             # Experimentos y resultados reproducibles
  scalability.rs         # Contención del mutex
  server_scalability.rs  # Throughput y latencia TCP/WAL
  results/               # CSV y gráficas
```
