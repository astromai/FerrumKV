use ferrum_kv::storage::wal::{Op, RecordError, Wal, WalError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Ruta temporal única; el archivo se borra en `drop`.
struct TempPath {
    path: PathBuf,
}

impl TempPath {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let file = format!("ferrum_wal_{name}_{}_{n}.log", std::process::id());
        let path = std::env::temp_dir().join(file);
        let _ = std::fs::remove_file(&path);
        Self { path }
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn set(key: &str, value: &str) -> Op {
    Op::Set {
        key: key.to_string(),
        value: value.to_string(),
    }
}

fn del(key: &str) -> Op {
    Op::Del {
        key: key.to_string(),
    }
}

fn incr(key: &str) -> Op {
    Op::Incr {
        key: key.to_string(),
    }
}

fn corrupt_kind(contents: &[u8]) -> (usize, RecordError) {
    let tmp = TempPath::new("corrupto");
    std::fs::write(&tmp.path, contents).unwrap();
    let wal = Wal::open(&tmp.path).unwrap();
    match wal.read_all() {
        Err(WalError::Corrupt { line, kind }) => (line, kind),
        other => panic!(
            "se esperaba WalError::Corrupt para {:?}, se obtuvo {other:?}",
            String::from_utf8_lossy(contents)
        ),
    }
}

#[test]
fn open_crea_archivo_nuevo_vacio() {
    let tmp = TempPath::new("nuevo");
    assert!(!tmp.path.exists());

    let wal = Wal::open(&tmp.path).unwrap();

    assert!(tmp.path.exists());
    assert_eq!(wal.path(), tmp.path.as_path());
    assert_eq!(wal.read_all().unwrap(), Vec::new());
}

#[test]
fn append_varias_operaciones_y_leer_en_orden() {
    let tmp = TempPath::new("orden");
    let mut wal = Wal::open(&tmp.path).unwrap();
    let ops = [set("a", "1"), incr("a"), set("b", "x"), del("a"), incr("c")];

    for op in &ops {
        wal.append(op).unwrap();
    }

    assert_eq!(wal.read_all().unwrap(), ops);
}

#[test]
fn reabrir_recupera_en_orden_y_sigue_anexando() {
    let tmp = TempPath::new("reabrir");
    {
        let mut wal = Wal::open(&tmp.path).unwrap();
        wal.append(&set("a", "1")).unwrap();
        wal.append(&incr("a")).unwrap();
    }

    let mut wal = Wal::open(&tmp.path).unwrap();
    assert_eq!(wal.read_all().unwrap(), [set("a", "1"), incr("a")]);
    wal.append(&del("a")).unwrap();
    drop(wal);

    let wal = Wal::open(&tmp.path).unwrap();
    assert_eq!(
        wal.read_all().unwrap(),
        [set("a", "1"), incr("a"), del("a")]
    );
}

#[test]
fn valores_con_espacios_se_conservan_exactos() {
    let tmp = TempPath::new("espacios");
    let mut wal = Wal::open(&tmp.path).unwrap();
    let values = [
        "hola mundo",
        "  dos  espacios  ",
        "con\ttab",
        "ñandú 🦀",
        " ",
        "",
    ];
    let ops: Vec<Op> = values
        .iter()
        .enumerate()
        .map(|(i, value)| set(&format!("k{i}"), value))
        .collect();

    for op in &ops {
        wal.append(op).unwrap();
    }

    assert_eq!(wal.read_all().unwrap(), ops);
}

#[test]
fn formato_en_disco_es_exacto() {
    let tmp = TempPath::new("formato");
    let mut wal = Wal::open(&tmp.path).unwrap();
    wal.append(&set("saludo", "hola mundo")).unwrap();
    wal.append(&incr("visitas")).unwrap();
    wal.append(&del("saludo")).unwrap();
    wal.append(&set("vacio", "")).unwrap();

    let contents = std::fs::read_to_string(&tmp.path).unwrap();
    assert_eq!(
        contents,
        "SET saludo hola mundo\nINCR visitas\nDEL saludo\nSET vacio \n"
    );
}

#[test]
fn persistencia_y_lectura_conservan_operaciones() {
    let tmp = TempPath::new("inversos");
    let mut wal = Wal::open(&tmp.path).unwrap();
    let ops = [set("k", "hola  mundo "), set("k", ""), del("k"), incr("k")];
    for op in &ops {
        wal.append(op).unwrap();
    }
    assert_eq!(wal.read_all().unwrap(), ops);
}

#[test]
fn recuperacion_descarta_solo_el_registro_final_incompleto() {
    let tmp = TempPath::new("recuperar_cola");
    std::fs::write(&tmp.path, b"SET a 1\nSET b incompleto").unwrap();

    let (mut wal, discarded_tail) = Wal::open_recovering(&tmp.path).unwrap();
    assert!(discarded_tail);
    assert_eq!(wal.read_all().unwrap(), [set("a", "1")]);

    wal.append(&set("b", "2")).unwrap();
    assert_eq!(wal.read_all().unwrap(), [set("a", "1"), set("b", "2")]);
}

#[test]
fn recuperacion_no_oculta_registros_completos_corruptos() {
    let tmp = TempPath::new("corrupto_completo");
    std::fs::write(&tmp.path, b"SET a 1\nBROKEN\n").unwrap();

    let (wal, discarded_tail) = Wal::open_recovering(&tmp.path).unwrap();
    assert!(!discarded_tail);
    assert!(matches!(
        wal.read_all(),
        Err(WalError::Corrupt { line: 2, .. })
    ));
}

#[test]
fn corrupto_operacion_desconocida() {
    assert_eq!(
        corrupt_kind(b"SET a 1\nPUT a 2\n"),
        (2, RecordError::UnknownOp("PUT".to_string()))
    );
    assert_eq!(
        corrupt_kind(b"set a 1\n"),
        (1, RecordError::UnknownOp("set".to_string()))
    );
}

#[test]
fn corrupto_ultima_linea_truncada() {
    assert_eq!(
        corrupt_kind(b"SET a 1\nSET b 2"),
        (2, RecordError::Truncated)
    );
}

#[test]
fn corrupto_argumentos_faltantes_o_sobrantes() {
    let cases: [(&[u8], RecordError); 7] = [
        (b"SET\n", RecordError::MissingArgument),
        (b"SET k\n", RecordError::MissingArgument),
        (b"DEL\n", RecordError::MissingArgument),
        (b"INCR\n", RecordError::MissingArgument),
        (b"DEL a b\n", RecordError::InvalidKey),
        (b"INCR \n", RecordError::InvalidKey),
        (b"SET  v\n", RecordError::InvalidKey),
    ];
    for (contents, expected) in cases {
        assert_eq!(corrupt_kind(contents), (1, expected));
    }
}

#[test]
fn corrupto_linea_vacia() {
    assert_eq!(
        corrupt_kind(b"SET a 1\n\nDEL a\n"),
        (2, RecordError::EmptyLine)
    );
}

#[test]
fn corrupto_fin_de_linea_crlf() {
    assert_eq!(corrupt_kind(b"SET a 1\r\n"), (1, RecordError::InvalidValue));
    assert_eq!(corrupt_kind(b"DEL a\r\n"), (1, RecordError::InvalidKey));
}

#[test]
fn corrupto_utf8_invalido() {
    assert_eq!(
        corrupt_kind(b"SET a 1\nSET b \xff\xfe\n"),
        (2, RecordError::InvalidUtf8)
    );
}

#[test]
fn append_rechaza_operaciones_no_representables_sin_tocar_el_archivo() {
    let tmp = TempPath::new("rechazo");
    let mut wal = Wal::open(&tmp.path).unwrap();
    wal.append(&set("a", "1")).unwrap();

    let invalid = [
        (set("", "v"), RecordError::InvalidKey),
        (set("con espacio", "v"), RecordError::InvalidKey),
        (del("a\tb"), RecordError::InvalidKey),
        (incr("a\nb"), RecordError::InvalidKey),
        (set("k", "linea1\nlinea2"), RecordError::InvalidValue),
        (set("k", "v\r"), RecordError::InvalidValue),
    ];
    for (op, expected) in invalid {
        match wal.append(&op) {
            Err(WalError::InvalidOp(kind)) => assert_eq!(kind, expected, "op: {op:?}"),
            other => panic!("se esperaba WalError::InvalidOp para {op:?}, se obtuvo {other:?}"),
        }
    }

    assert_eq!(std::fs::read_to_string(&tmp.path).unwrap(), "SET a 1\n");
}

#[test]
fn mensaje_de_error_incluye_la_linea() {
    let err = WalError::Corrupt {
        line: 3,
        kind: RecordError::Truncated,
    };
    assert_eq!(
        err.to_string(),
        "WAL corrupto en la línea 3: última línea incompleta (falta '\\n')"
    );
}
