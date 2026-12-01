use ferrum_kv::storage::Db;

#[test]
fn set_get_del_and_size() {
    let db = Db::new();
    db.set("key", "one").unwrap();
    db.set("key", "two").unwrap();
    assert_eq!(db.len().unwrap(), 1);
    assert_eq!(db.get("key").unwrap(), Some("two".to_string()));
    assert!(db.del("key").unwrap());
    assert!(!db.del("key").unwrap());
    assert!(db.is_empty().unwrap());
}

#[test]
fn incr_preserves_invalid_and_overflow_values() {
    let db = Db::new();
    assert_eq!(db.incr("key").unwrap(), 1);
    db.set("key", "texto").unwrap();
    assert!(db.incr("key").is_err());
    assert_eq!(db.get("key").unwrap().as_deref(), Some("texto"));
    db.set("key", &i64::MAX.to_string()).unwrap();
    assert!(db.incr("key").is_err());
    assert_eq!(db.get("key").unwrap(), Some(i64::MAX.to_string()));
}

#[test]
fn concurrent_increments_are_atomic() {
    let db = Db::new();
    let handles: Vec<_> = (0..24)
        .map(|_| {
            let db = db.clone();
            std::thread::spawn(move || {
                for _ in 0..40 {
                    db.incr("counter").unwrap();
                }
            })
        })
        .collect();

    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(db.get("counter").unwrap().as_deref(), Some("960"));
}
