use std::cell::RefCell;
use std::fs;

use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};

use super::*;

const PSO: &str = "0123456789abcdef0123456789abcdef";
const A: WindowsIdentity = WindowsIdentity {
    adapter: [0xA1; 32],
    driver: 10,
    pix: false,
};
const BLOB_A: &[u8] = b"driver blob made by A";
const BLOB_B: &[u8] = b"driver blob made by B";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("larp-pso-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Call<T> {
    Accepted(T),
    Rejected(T),
    Compiled,
}

#[derive(Default)]
struct Driver(RefCell<Vec<Call<Vec<u8>>>>);

impl Driver {
    fn request(&self, store: &Store, own: &[u8], warmup: bool) -> bool {
        let (result, skipped) = unless_on_disk(warmup, || {
            pipeline_in(
                Some(store),
                PSO,
                "graphics",
                |cached| {
                    let mut calls = self.0.borrow_mut();
                    match cached {
                        Some(cached) if cached == own => {
                            calls.push(Call::Accepted(cached.to_vec()))
                        }
                        Some(cached) => {
                            calls.push(Call::Rejected(cached.to_vec()));
                            return Err(E_INVALIDARG.into());
                        }
                        None => calls.push(Call::Compiled),
                    }
                    Ok(Arc::<[u8]>::from(own))
                },
                |pso| Ok(pso.clone()),
            )
        });
        if skipped {
            assert_eq!(result.unwrap_err().code(), E_ABORT);
        } else {
            assert_eq!(&*result.unwrap(), own);
        }
        skipped
    }

    fn assert_calls(&self, expected: &[Call<&[u8]>]) {
        let calls = self.0.take();
        let actual: Vec<_> = calls
            .iter()
            .map(|call| match call {
                Call::Accepted(blob) => Call::Accepted(blob.as_slice()),
                Call::Rejected(blob) => Call::Rejected(blob.as_slice()),
                Call::Compiled => Call::Compiled,
            })
            .collect();
        assert_eq!(actual, expected);
    }
}

fn disk(root: &Path, identity: WindowsIdentity) -> Store {
    Store::new(root, Scope::NativeWindows(Some(identity)))
}

fn entry(store: &Store) -> PathBuf {
    path_of(store.entries.as_deref().unwrap(), PSO)
}

fn await_persistence(store: &Store, blob: &[u8]) {
    let path = entry(store);
    let bytes = [header(blob).as_slice(), blob].concat();
    let began = Instant::now();
    loop {
        if fs::read(&path).is_ok_and(|actual| actual == bytes) {
            break;
        }
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "entry did not reach disk: {path:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn a_b_a(identity_b: WindowsIdentity) {
    let scratch = Scratch::new();
    let driver = Driver::default();

    let a = disk(&scratch.0, A);
    assert!(
        !driver.request(&a, BLOB_A, true),
        "A's initial warmup must miss"
    );
    driver.assert_calls(&[Call::Compiled]);
    await_persistence(&a, BLOB_A);
    drop(a);

    let b = disk(&scratch.0, identity_b);
    assert!(
        !b.on_disk(PSO),
        "A's on-disk blob must not be a warmup hit for B"
    );
    assert!(!driver.request(&b, BLOB_B, true));
    driver.assert_calls(&[Call::Compiled]);
    await_persistence(&b, BLOB_B);
    drop(b);

    // Reopen with empty in-memory queues. Both entries must survive on disk.
    let a = disk(&scratch.0, A);
    let b = disk(&scratch.0, identity_b);
    for (store, blob) in [(&a, BLOB_A), (&b, BLOB_B)] {
        assert!(
            driver.request(store, blob, true),
            "warmup must find this configuration's file"
        );
        driver.assert_calls(&[]);
        assert!(!driver.request(store, blob, false));
        driver.assert_calls(&[Call::Accepted(blob)]);
    }
}

#[test]
fn adapter_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity {
        adapter: [0xB2; 32],
        ..A
    });
}

#[test]
fn driver_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity { driver: 20, ..A });
}

#[test]
fn pix_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity { pix: true, ..A });
}

#[test]
fn legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let legacy_blobs = [
        ("blobs", b"legacy default blob".as_slice()),
        ("blobs-pix", b"legacy PIX blob".as_slice()),
    ];
    for (folder, blob) in legacy_blobs {
        write(&scratch.0.join(folder), PSO, blob, false);
    }

    let memory = Store::new(&scratch.0, Scope::NativeWindows(None));
    assert!(memory.entries.is_none());
    assert!(!driver.request(&memory, BLOB_A, true));
    driver.assert_calls(&[Call::Compiled]);
    assert!(driver.request(&memory, BLOB_A, true));
    assert!(!driver.request(&memory, BLOB_A, false));
    driver.assert_calls(&[Call::Accepted(BLOB_A)]);
    drop(memory);

    let next_process = Store::new(&scratch.0, Scope::NativeWindows(None));
    assert!(!next_process.on_disk(PSO));
    assert_eq!(
        fs::read_dir(&scratch.0).unwrap().count(),
        legacy_blobs.len()
    );
    assert!(!driver.request(&next_process, BLOB_B, false));
    driver.assert_calls(&[Call::Compiled]);

    for pix in [false, true] {
        let store = disk(&scratch.0, WindowsIdentity { pix, ..A });
        assert!(!driver.request(&store, BLOB_A, true));
        driver.assert_calls(&[Call::Compiled]);
        await_persistence(&store, BLOB_A);
    }
    for (folder, blob) in legacy_blobs {
        assert_eq!(
            fs::read(path_of(&scratch.0.join(folder), PSO)).unwrap(),
            [header(blob).as_slice(), blob].concat()
        );
    }
}

#[test]
fn corrupt_or_refused_blob_is_repaired_once_and_other_scope_stays_warm() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let identity_b = WindowsIdentity { driver: 20, ..A };
    for (identity, blob) in [(A, BLOB_A), (identity_b, BLOB_B)] {
        let store = disk(&scratch.0, identity);
        driver.request(&store, blob, false);
        driver.assert_calls(&[Call::Compiled]);
        await_persistence(&store, blob);
    }

    let a = disk(&scratch.0, A);
    let path = entry(&a);
    let mut broken = fs::read(&path).unwrap();
    broken[HEADER] ^= 1;
    fs::write(&path, broken).unwrap();
    assert!(
        a.on_disk(PSO),
        "prewarm stat still sees a file of the expected size"
    );
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Compiled]); // The failed checksum stopped the driver call.
    await_persistence(&a, BLOB_A);
    drop(a);

    let a = disk(&scratch.0, A);
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Accepted(BLOB_A)]);

    let incompatible = b"intact blob the test driver will reject";
    write(a.entries.as_deref().unwrap(), PSO, incompatible, true);
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Rejected(incompatible), Call::Compiled]);
    await_persistence(&a, BLOB_A);
    drop(a);

    let a = disk(&scratch.0, A);
    let b = disk(&scratch.0, identity_b);
    driver.request(&a, BLOB_A, false);
    driver.request(&b, BLOB_B, false);
    driver.assert_calls(&[Call::Accepted(BLOB_A), Call::Accepted(BLOB_B)]);
}

#[test]
fn wine_preserves_existing_blob_paths_and_reads() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let build = "0123456789abcdef";
    for (pix, vkd3d, folder) in [
        (false, None, "blobs"),
        (false, Some(build), "blobs-0123456789abcdef"),
        (true, Some(build), "blobs-pix"),
    ] {
        let legacy = scratch.0.join(folder);
        write(&legacy, PSO, BLOB_A, false);
        let store = Store::new(&scratch.0, Scope::Wine { pix, vkd3d });
        assert_eq!(store.entries.as_deref(), Some(legacy.as_path()));
        assert!(driver.request(&store, BLOB_A, true));
        driver.assert_calls(&[]);
        driver.request(&store, BLOB_A, false);
        driver.assert_calls(&[Call::Accepted(BLOB_A)]);
    }
}

#[test]
fn name_with_suffix_matches_concatenated_state() {
    let root = b"serialized-root-signature";
    let vs = b"vs-dxil-payload";
    let ps = b"ps-dxil-payload";
    let state = "graphics-state-description";
    assert_eq!(
        name("graphics", root, &[vs, ps], state),
        name_with_suffix("graphics", root, &[vs, ps], state, "")
    );
    assert_eq!(
        name("graphics", root, &[vs, ps], &format!("{state} quad mask")),
        name_with_suffix("graphics", root, &[vs, ps], state, " quad mask")
    );
}

#[test]
fn sharded_store_persists_many_entries_in_parallel_and_reopens_warm() {
    let scratch = Scratch::new();
    let store = disk(&scratch.0, A);
    let keys: Vec<String> = (0u32..64)
        .map(|i| name("graphics", b"root", &[&i.to_le_bytes()], "state"))
        .collect();
    for (i, key) in keys.iter().enumerate() {
        let payload = format!("compiled-blob-payload-{i:04}").into_bytes();
        assert!(!store.on_disk(key));
        let (res, skipped) = unless_on_disk(true, || {
            pipeline_in(
                Some(&store),
                key,
                "graphics",
                |cached| {
                    assert!(cached.is_none());
                    Ok(Arc::<[u8]>::from(payload.as_slice()))
                },
                |pso| Ok(pso.clone()),
            )
        });
        assert!(!skipped);
        assert_eq!(&*res.unwrap(), payload.as_slice());
        assert!(store.on_disk(key));
    }
    flush_queue(Duration::from_secs(5));
    assert_eq!(COUNTS.queue.load(Relaxed), 0);
    drop(store);

    let reopened = disk(&scratch.0, A);
    for (i, key) in keys.iter().enumerate() {
        let expected = format!("compiled-blob-payload-{i:04}").into_bytes();
        assert!(reopened.on_disk(key), "reopened shard index must see {key}");
        let (res, skipped) = unless_on_disk(true, || {
            pipeline_in(
                Some(&reopened),
                key,
                "graphics",
                |_| -> windows::core::Result<Arc<[u8]>> {
                    panic!("warm graphics pipeline should be skipped")
                },
                |pso| Ok(pso.clone()),
            )
        });
        assert!(skipped);
        assert_eq!(res.unwrap_err().code(), E_ABORT);

        let loaded = pipeline_in(
            Some(&reopened),
            key,
            "graphics",
            |cached| {
                let bytes = cached.expect("disk blob must be passed to driver");
                assert_eq!(bytes, expected.as_slice());
                Ok(Arc::<[u8]>::from(bytes))
            },
            |pso| Ok(pso.clone()),
        )
        .unwrap();
        assert_eq!(&*loaded, expected.as_slice());
    }
}

#[test]
fn concurrent_compile_cache_hits_and_pending_invariants() {
    let scratch = Scratch::new();
    let store = Arc::new(disk(&scratch.0, A));
    let keys: Arc<Vec<(String, Vec<u8>)>> = Arc::new(
        (0u32..48)
            .map(|i| {
                let key = name("graphics", b"stress-root", &[&i.to_le_bytes()], "stress-state");
                let payload = format!("stress-blob-payload-{i:04}-{}", "x".repeat(256)).into_bytes();
                (key, payload)
            })
            .collect(),
    );

    // 8 threads concurrently compiling, hitting cache, and probing `on_disk` on overlapping keys.
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|tid| {
            let store = Arc::clone(&store);
            let keys = Arc::clone(&keys);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                for round in 0..4 {
                    for offset in 0..keys.len() {
                        let idx = (offset + tid * 7 + round * 13) % keys.len();
                        let (key, expected) = &keys[idx];
                        let out = pipeline_in(
                            Some(&store),
                            key,
                            "graphics",
                            |cached| {
                                if let Some(bytes) = cached {
                                    assert_eq!(bytes, expected.as_slice());
                                }
                                Ok(Arc::<[u8]>::from(expected.as_slice()))
                            },
                            |pso| Ok(pso.clone()),
                        )
                        .unwrap();
                        assert_eq!(&*out, expected.as_slice());
                        // Immediately after `pipeline_in`, the key must never observe an absent gap
                        // across the pending -> shard-index -> on-disk handoff.
                        assert!(store.on_disk(key), "key {key} vanished after publish");
                        match read(&store, key) {
                            Found::Blob(b) => assert_eq!(&*b, expected.as_slice()),
                            Found::Absent => panic!("read observed Absent for published key {key}"),
                            Found::Damaged => panic!("read observed Damaged for published key {key}"),
                        }
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    // Drain writer pool and confirm `Pending::len` matches `map.len() == 0`.
    flush_queue(Duration::from_secs(10));
    assert_eq!(store.pending.len_snapshot(), (0, 0));

    // Overwrite an existing on-disk entry (`replace = true`) and verify atomic replacement.
    let (replace_key, _) = &keys[0];
    let replacement = b"replaced-blob-payload-after-stress";
    keep(&store, replace_key, Arc::<[u8]>::from(replacement.as_slice()), true);
    flush_queue(Duration::from_secs(5));
    assert_eq!(store.pending.len_snapshot(), (0, 0));

    // Confirm no `.tmp` files remain and every entry survives a cold reopen.
    let entries_dir = store.entries.as_ref().unwrap();
    for shard in fs::read_dir(entries_dir).unwrap().flatten() {
        for file in fs::read_dir(shard.path()).unwrap().flatten() {
            let fname = file.file_name();
            assert!(
                !fname.to_string_lossy().ends_with(".tmp"),
                "stray temp file left behind: {fname:?}"
            );
        }
    }

    let reopened = disk(&scratch.0, A);
    for (idx, (key, orig)) in keys.iter().enumerate() {
        let expected = if idx == 0 { replacement.as_slice() } else { orig.as_slice() };
        assert!(reopened.on_disk(key));
        match read(&reopened, key) {
            Found::Blob(b) => assert_eq!(&*b, expected),
            Found::Absent => panic!("missing key after reopen: {key}"),
            Found::Damaged => panic!("damaged key after reopen: {key}"),
        }
    }
}
