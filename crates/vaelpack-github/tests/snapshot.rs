//! Snapshot behavior without networking or credentials.
#[cfg(target_os = "linux")]
#[test]
fn snapshot_contains_hashed_bytes_even_when_source_changes() {
    use std::{fs, io::Read};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("asset");
    fs::write(&path, b"abc").unwrap();
    let mut snap = vaelpack_github::snapshot(&path, 3).unwrap();
    fs::write(&path, b"other").unwrap();
    let mut bytes = Vec::new();
    snap.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abc");
    assert_eq!(snap.metadata().size, 3);
    assert_eq!(
        snap.metadata().sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    snap.rewind().unwrap();
    bytes.clear();
    snap.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abc");
    assert!(matches!(
        vaelpack_github::snapshot(&path, 4),
        Err(vaelpack_github::Error::TooLarge)
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn snapshot_can_use_explicit_scratch_directory() {
    use std::{fs, io::Read};
    let dir = tempfile::tempdir().unwrap();
    let scratch = dir.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let source = dir.path().join("asset");
    fs::write(&source, b"abc").unwrap();
    let mut snapshot = vaelpack_github::snapshot_in(&source, 3, &scratch).unwrap();
    let mut data = Vec::new();
    snapshot.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"abc");
    assert!(vaelpack_github::snapshot_in(&source, 3, &scratch.join("missing")).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn child_inputs_are_read_only_independent_snapshot_handles() {
    use rustix::fs::{OFlags, fcntl_getfl};
    use std::{
        fs,
        io::{Read, Write},
        process::{Command, Stdio},
    };
    let dir = tempfile::tempdir().unwrap();
    let scratch = dir.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let source = dir.path().join("asset");
    fs::write(&source, b"original").unwrap();
    let mut snapshot = vaelpack_github::snapshot_in(&source, 8, &scratch).unwrap();
    fs::write(&source, b"changed").unwrap();

    let mut handle = snapshot.child_input().unwrap();
    assert_eq!(
        fcntl_getfl(&handle).unwrap() & OFlags::ACCMODE,
        OFlags::RDONLY
    );
    assert!(handle.write_all(b"overwrite").is_err());
    let mut fresh = snapshot.child_input().unwrap();
    let mut cloned = handle.try_clone().unwrap();
    let mut byte = [0; 1];
    handle.read_exact(&mut byte).unwrap();
    cloned.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'r']); // Clones share their file offset.
    fresh.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'o']);
    snapshot.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'o']);
    fresh.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'r']);
    snapshot.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'r']);
    drop((handle, cloned, fresh));

    for _ in 0..2 {
        let input = snapshot.child_input().unwrap();
        let result = Command::new("/bin/cat")
            .stdin(Stdio::from(input))
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"original");
    }
    let mut retained = snapshot.child_input().unwrap();
    drop(snapshot);
    let mut data = Vec::new();
    retained.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"original");
    drop(retained);
    assert_eq!(fs::read_dir(scratch).unwrap().count(), 0);
}
